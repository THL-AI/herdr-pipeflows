//! The copy of the project where a job works: a git worktree of its own. The folder of the user is only read.

use crate::command::{Broken, LOOK, Task, bash, program};
use crate::folders;
use crate::git::Git;
use crate::json::{self, fits, texts};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};
use std::{fs, io};

/// Jobs of one project share its repo, and git lets only one fetch or add a worktree at a time. So each repo has a lock.
static MAKING: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Mutex::default);

/// How long one git command may take. A remote that does not answer must not hold a job up for as long as a step may work.
const GIT_MINUTES: f64 = 10.0;

/// The same for a question that git answers at once if nothing is wrong.
const ANSWER_MINUTES: f64 = 1.0;

/// The same for the number of changes, which is only nice to know.
const COUNT_MINUTES: f64 = 1.0 / 6.0;

/// How git runs for a job. No call may take longer than a step.
fn git(minutes: f64, step_minutes: f64, stop: &AtomicBool) -> Git<'_> {
    Git {
        seconds: minutes.min(step_minutes) * 60.0,
        stop,
    }
}

/// How git runs while the copy is made.
fn git_of(task: &Task) -> Git<'_> {
    git(GIT_MINUTES, task.minutes, &task.stop)
}

/// Makes the copy when there is none yet, and does each `setup` of the job that it has not had.
pub fn prepare(task: &Task) -> Result<(), Broken> {
    // The file is there only when git has finished the copy. One that was cut short is made anew.
    let file = folders::made(&task.root);
    let mut made = json::read_or(&file, json!({})).map_err(Broken::Error)?;
    if !file.exists() || !task.work.exists() {
        // A mark without its copy goes first: what is made now may be cut short too.
        gone(fs::remove_file(&file))?;
        make(task)?;
        let base = git_of(task).ask(&task.work, &["rev-parse", "HEAD"])?;
        made = json!({"base": base, "setups": []});
        json::write(&file, &made).map_err(Broken::Error)?;
    }
    for setup in &task.setups {
        let had = made["setups"].as_array_mut().expect("we wrote a list");
        if had.contains(setup) {
            continue;
        }
        let files = texts(setup, "copy");
        bring(&git_of(task), &files, &task.repo, &task.work, |from, to| {
            put(task, from, to)
        })?;
        if json::has(setup, "run") {
            let command = task.at(&task.work, bash(setup, &BTreeMap::new()));
            task.must("setup: the command", command, task.minutes)?;
        }
        had.push(setup.clone());
        json::write(&file, &made).map_err(Broken::Error)?;
    }
    Ok(())
}

/// It is fine when there was nothing to remove.
pub fn gone(removed: io::Result<()>) -> io::Result<()> {
    removed.or_else(|e| match e.kind() {
        io::ErrorKind::NotFound => Ok(()),
        _ => Err(e),
    })
}

/// The lock of the repo that a folder belongs to.
fn lock(git: &Git, folder: &Path) -> Result<Arc<Mutex<()>>, Broken> {
    // Two folders of the user may be worktrees of one repo.
    let repo = git.ask(folder, &["rev-parse", "--git-common-dir"])?;
    let repo = folder.join(repo).canonicalize()?;
    let mut all = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(all.entry(repo).or_default().clone())
}

/// Waits until no other job makes its copy. That may take many minutes, so the job can be stopped meanwhile.
fn alone<'a>(lock: &'a Mutex<()>, stop: &AtomicBool) -> Result<MutexGuard<'a, ()>, Broken> {
    loop {
        match lock.try_lock() {
            Ok(alone) => return Ok(alone),
            Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(TryLockError::WouldBlock) => pause(LOOK, stop)?,
        }
    }
}

/// Sleeps, but no longer than until the job is stopped.
fn pause(time: Duration, stop: &AtomicBool) -> Result<(), Broken> {
    let began = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Broken::Stopped);
        }
        if began.elapsed() >= time {
            return Ok(());
        }
        std::thread::sleep(LOOK);
    }
}

/// Moves or removes a worktree. For that git first reads what it knows of all of them, and gives up when another one goes or comes
/// meanwhile: two jobs may end at the same moment, and a step or the user may do such a thing too. Then it is tried again.
fn change(git: &Git, repo: &Path, args: &[&str]) -> Result<String, Broken> {
    let args = [&["worktree"], args].concat();
    let mut waits = [100, 300, 1000, 3000].into_iter();
    loop {
        match (git.ask(repo, &args), waits.next()) {
            // It names a file there then. We go by that, as the words are in the language of the user.
            (Err(Broken::Error(why)), Some(wait)) if why.contains("/worktrees/") => {
                pause(Duration::from_millis(wait), git.stop)?;
            }
            (done, _) => return done,
        }
    }
}

/// Deletes what is left of copies that were on their way out when the service was killed. What cannot be deleted stays.
fn clear_old(git: &Git, id: &str, repo: &Path) -> Result<(), Broken> {
    let old = folders::old(id);
    for left in fs::read_dir(&old).into_iter().flatten().flatten() {
        let left = left.path();
        let _ = fs::remove_dir_all(&left);
        // Git may still know it, or not any more.
        let left = left.to_string_lossy();
        if let Err(Broken::Stopped) = change(git, repo, &["remove", "-f", "-f", &left]) {
            return Err(Broken::Stopped);
        }
    }
    let _ = fs::remove_dir(&old); // only when it is empty
    Ok(())
}

/// Starts from the default branch as it is on the remote now. Without a remote: from what the user has committed.
fn make(task: &Task) -> Result<(), Broken> {
    let git = git_of(task);
    let lock = lock(&git, &task.repo)?;
    let _alone = alone(&lock, &task.stop)?;
    gone(fs::remove_dir_all(&task.work))?;
    clear_old(&git, &task.root, &task.repo)?; // what stays is told when the job ends
    fs::create_dir_all(folders::home().join("work"))?;
    let run = |args: &[&str]| {
        let mut command = task.at(&task.repo, program("git"));
        // In English, as we look for a word in what it says.
        command
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C");
        let minutes = task.minutes.min(GIT_MINUTES);
        task.must(&format!("git {}", args[0]), command, minutes)
    };
    // For what others do in the repo at the same moment: `is_passing` knows it by what git says.
    let run_again = |args: &[&str], is_passing: fn(&str) -> bool| {
        let mut waits = [500, 1000, 2000, 4000].into_iter();
        loop {
            match (run(args), waits.next()) {
                (Err(Broken::Error(why)), Some(wait)) if is_passing(&why) => {
                    pause(Duration::from_millis(wait), &task.stop)?;
                }
                (done, _) => return done,
            }
        }
    };
    let mut base = "HEAD";
    if git.agrees(&task.repo, &["remote", "get-url", "origin"])? {
        // A step of another job, or the user, may fetch at the same moment, and git then locks one of the two out.
        run_again(&["fetch", "-q", "origin"], |why| why.contains("lock"))?;
        base = "origin/HEAD";
        if !git.agrees(&task.repo, &["rev-parse", "-q", "--verify", base])? {
            run(&["remote", "set-head", "origin", "--auto"])?;
        }
    }
    // Forced twice: git may remember a copy at this place that was cut short, and holds it locked.
    let work = task.work.to_string_lossy();
    let add = [
        "worktree", "add", "-q", "--force", "--force", "--detach", &work, base,
    ];
    // When the last copy goes, git removes the folder `worktrees` too, maybe just when it is needed here. `put_away` does not
    // take our lock against that: it would wait there for a fetch. And a step or the user may remove one too.
    run_again(&add, |why| {
        why.contains("/worktrees/") && why.contains("No such file or directory")
    })
}

/// `copy` of a `setup`: brings files that git ignores from the folder of the user into a copy of the project.
/// What is in the copy already stays as it is. `put` copies one file or folder; `rehearse` has a simpler one.
pub fn bring<E: From<String> + From<Broken>>(
    git: &Git,
    patterns: &[&str],
    repo: &Path,
    copy: &Path,
    put: impl Fn(&Path, &Path) -> Result<(), E>,
) -> Result<(), E> {
    for pattern in patterns {
        let found = find(repo, pattern);
        if found.is_empty() {
            let repo = repo.display();
            return Err(format!("setup: there is no {pattern} in {repo}").into());
        }
        for name in found {
            let (from, to) = (repo.join(&name), copy.join(&name));
            // The slash says that it is a folder, which git cannot see where there is none yet.
            let slash = if from.is_dir() { "/" } else { "" };
            let shown = format!("{}{slash}", name.display());
            if !git.agrees(copy, &["check-ignore", "--", &shown])? {
                return Err(format!(
                    "setup: git does not ignore {shown}, so a step could commit it. Put it in .gitignore, or in .git/info/exclude"
                )
                .into());
            }
            if to.symlink_metadata().is_ok() {
                continue;
            }
            let above = to.parent().unwrap_or(copy);
            fs::create_dir_all(above).map_err(|e| format!("{}: {e}", above.display()))?;
            put(&from, &to)?;
        }
    }
    Ok(())
}

/// Copies for a job, which can be stopped. First beside it: a copy that is cut short must not look like a whole one.
fn put(task: &Task, from: &Path, to: &Path) -> Result<(), Broken> {
    let half = folders::tmp(&task.root).join(".pipeflows-setup");
    if half.exists() {
        fs::remove_dir_all(&half)?;
    }
    fs::create_dir_all(&half)?;
    let command = task.at(&task.repo, cp(from, &half.join("new")));
    task.must("setup: cp", command, task.minutes)?;
    fs::rename(half.join("new"), to)?;
    fs::remove_dir(&half)?;
    Ok(())
}

/// Links in a folder stay links; times stay too, as builds go by them.
fn cp(from: &Path, to: &Path) -> Command {
    let mut command = program("cp");
    command.args(["-RpH", "--"]).args([from, to]);
    command
}

/// Copies a file or a folder with all that is in it.
pub fn copy_all(from: &Path, to: &Path) -> Result<(), String> {
    let done = cp(from, to).output().map_err(|e| format!("cp: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&done.stderr).trim().into())
}

/// The paths below a folder that fit a pattern with `*` and `?`, which stand for characters of one name.
fn find(folder: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.split('/').filter(|p| !["", "."].contains(p)) {
        if !part.contains(['*', '?']) {
            found.iter_mut().for_each(|f| f.push(part));
            continue;
        }
        let part = regex_lite::escape(part)
            .replace(r"\*", ".*")
            .replace(r"\?", ".");
        let mut next = vec![];
        for above in found {
            for entry in fs::read_dir(folder.join(&above))
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = entry.file_name();
                if name != ".git" && fits(&name.to_string_lossy(), &format!("(?s){part}")) {
                    next.push(above.join(name));
                }
            }
        }
        next.sort();
        found = next;
    }
    found.retain(|f| folder.join(f).exists());
    found
}

/// How much was changed in the copy since it began, in the words of git and not in those of an agent. None: git cannot say it.
pub fn changed(id: &str, step_minutes: f64, stop: &AtomicBool) -> Option<String> {
    let made = json::read(&folders::made(id)).ok()?;
    let diff = ["diff", "--shortstat", json::text(&made, "base")];
    let git = git(COUNT_MINUTES, step_minutes, stop);
    let out = git.ask(&folders::work(id), &diff).ok()?;
    Some(out.trim().into())
}

/// Removes the copy of a job that is over, but not what would be lost with it. Returns what the user has to know of what stays.
/// None: it was stopped before it was done, and has to be called again.
pub fn remove(id: &str, repo: &Path, step_minutes: f64, stop: &AtomicBool) -> Option<Vec<String>> {
    let (mut stays, old) = (vec![], folders::old(id));
    let mut is_work_in_old = false;
    match put_away(id, repo, step_minutes, stop) {
        // Last, as a copy without this mark is taken for one that was cut short, and is made anew.
        Ok(None) => _ = fs::remove_file(folders::made(id)),
        Ok(Some(kept)) => {
            let why = if kept.is_late {
                ", as git did not answer in time"
            } else {
                ""
            };
            stays.push(format!("Its work is kept in {}{why}", kept.place.display()));
            is_work_in_old = kept.place.starts_with(&old);
        }
        Err(_) => return None,
    }
    let _ = fs::remove_dir(&old); // only when it is empty
    if old.exists() && !is_work_in_old {
        let old = old.display();
        stays.push(format!(
            "Leftovers that could not be deleted are in {old}. No work is in them"
        ));
    }
    Some(stays)
}

/// A copy that is still whole.
struct Kept {
    place: PathBuf,
    /// Only because git did not answer in time.
    is_late: bool,
}

/// Removes the copy, or as much of it as can be deleted, if nothing would be lost with it. The only error is `Stopped`.
fn put_away(
    id: &str,
    repo: &Path,
    step_minutes: f64,
    stop: &AtomicBool,
) -> Result<Option<Kept>, Broken> {
    let slow = git(GIT_MINUTES, step_minutes, stop);
    let git = git(ANSWER_MINUTES, step_minutes, stop);
    let work = folders::work(id);
    if !work.exists() {
        clear_old(&slow, id, repo)?; // the last service was ended while it did this
        return Ok(None);
    }
    let kept = |place: &Path, is_late| {
        let place = place.into();
        Ok(Some(Kept { place, is_late }))
    };
    match would_lose(&git, &work) {
        Ok(false) => {}
        Ok(true) => return kept(&work, false),
        Err(Broken::Stopped) => return Err(Broken::Stopped),
        Err(_) => return kept(&work, true),
    }
    // The service may be killed at any moment here, and the next one then goes on with this. So the copy
    // goes away at once, and only then in parts: at its place there is all of it or nothing.
    // Leftovers of an earlier copy may be there, and git would move this one into them.
    let old = folders::old(id);
    let free = (1..).map(|n| old.join(n.to_string())).find(|f| !f.exists());
    let to = free.expect("there is always one more number");
    if fs::create_dir_all(&old).is_err() {
        return kept(&work, false);
    }
    let (from_text, to_text) = (work.to_string_lossy(), to.to_string_lossy());
    match change(&git, repo, &["move", &from_text, &to_text]) {
        Ok(_) => {}
        Err(Broken::Stopped) => return Err(Broken::Stopped),
        Err(why) => {
            if !work.exists() {
                // It was stopped after it had moved the folder, and before it wrote down where that is.
                let _ = fs::rename(&to, &work);
            }
            let place = if work.exists() { &work } else { &to };
            return kept(place, matches!(why, Broken::Late(_)));
        }
    }
    // Once more, as something may have written there until now. While git only looks, the copy is whole and can go back.
    let is_late = match would_lose(&git, &to) {
        Ok(false) => None,
        Ok(true) => Some(false),
        Err(Broken::Stopped) => return Err(Broken::Stopped),
        Err(_) => Some(true),
    };
    if let Some(is_late) = is_late {
        let _ = change(&git, repo, &["move", &to_text, &from_text]);
        let place = if work.exists() { &work } else { &to };
        return kept(place, is_late);
    }
    // From here on files are missing in it, so it never goes back, however this ends. `--force`: git would look
    // again first, and when it is stopped then nobody knows whether the copy is still whole.
    match change(&slow, repo, &["remove", "--force", &to_text]) {
        Err(Broken::Stopped) => Err(Broken::Stopped),
        _ => Ok(None), // what could not be deleted are leftovers
    }
}

/// Whether there is work in a copy that is in no commit, or commits that are on no branch. Also when git cannot say it.
fn would_lose(git: &Git, copy: &Path) -> Result<bool, Broken> {
    // Said in full, as the settings of the user may hide such files.
    let status = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    let commits = [
        "rev-list",
        "-n1",
        "HEAD",
        "--not",
        "--branches",
        "--remotes",
    ];
    for args in [&status[..], &commits] {
        match git.ask(copy, args) {
            Ok(out) if out.is_empty() => {}
            Ok(_) | Err(Broken::Error(_)) => return Ok(true),
            Err(why) => return Err(why),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_finds_files_of_the_project() {
        let d = std::env::temp_dir().join(format!("pipeflows-find-{}", std::process::id()));
        for name in [".git", "app/one", "app/two", "app/.x"] {
            fs::create_dir_all(d.join(name)).unwrap();
        }
        for name in [".env", ".env.b", "axenv", "app/one/.env", "app/.x/.env"] {
            fs::write(d.join(name), "").unwrap();
        }
        let find = |pattern: &str| -> Vec<String> {
            let found = find(&d, pattern).into_iter();
            found.map(|f| f.display().to_string()).collect()
        };
        assert_eq!(find("./.env"), [".env"]);
        assert_eq!(find(".env*"), [".env", ".env.b"]);
        assert_eq!(find("?env"), [".env"]);
        assert_eq!(find("app/*/.env"), ["app/.x/.env", "app/one/.env"]);
        assert_eq!(find("*"), [".env", ".env.b", "app", "axenv"]);
        assert!(find("none").is_empty() && find("[.]env").is_empty());
        fs::remove_dir_all(&d).unwrap();
    }
}
