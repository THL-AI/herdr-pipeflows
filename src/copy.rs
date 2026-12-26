//! The copy of the project where a job works: a git worktree of its own. The folder of the user is only read.

use crate::command::{Broken, Task};
use crate::folders::{self, git};
use crate::json::{self, fits, text, texts};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// Jobs of one project share its repo, and git lets only one fetch or add a worktree at a time.
static MAKING: Mutex<()> = Mutex::new(());

/// Makes the copy when there is none yet, and does each `setup` of the job that it has not had.
pub fn prepare(task: &Task) -> Result<(), Broken> {
    // The file is there only when git has finished the copy. One that was cut short is made anew.
    let file = folders::setups(&task.root);
    let mut had = json::read_or(&file, json!([])).map_err(Broken::Error)?;
    if !file.exists() || !task.work.exists() {
        make(task)?;
        had = json!([]);
        json::write(&file, &had).map_err(Broken::Error)?;
    }
    for setup in &task.setups {
        let had = had.as_array_mut().expect("we wrote a list");
        if had.contains(setup) {
            continue;
        }
        for pattern in texts(setup, "copy") {
            bring(task, pattern)?;
        }
        if json::has(setup, "run") {
            let mut command = task.command("bash", &task.work);
            command.args(["-c", "--", text(setup, "run")]);
            task.must("setup: the command", command)?;
        }
        had.push(setup.clone());
        json::write(&file, &json!(had)).map_err(Broken::Error)?;
    }
    Ok(())
}

/// Starts from the default branch as it is on the remote now. Without a remote: from what the user has committed.
fn make(task: &Task) -> Result<(), Broken> {
    let _alone = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    if task.work.exists() {
        fs::remove_dir_all(&task.work)?;
    }
    fs::create_dir_all(folders::home().join("work"))?;
    let run = |args: &[&str]| {
        let mut command = task.command("git", &task.repo);
        command.args(args).env("GIT_TERMINAL_PROMPT", "0");
        task.must(&format!("git {}", args[0]), command)
    };
    let mut base = "HEAD";
    if git(&task.repo, &["remote", "get-url", "origin"]).is_ok() {
        // A step of another job, or the user, may fetch at the same moment, and one of the two fails.
        let mut waits = [500, 1000, 2000, 4000].into_iter();
        while let Err(why) = run(&["fetch", "-q", "origin"]) {
            match (why, waits.next()) {
                (Broken::Error(_), Some(wait)) => std::thread::sleep(Duration::from_millis(wait)),
                (why, _) => return Err(why),
            }
        }
        base = "origin/HEAD";
        if git(&task.repo, &["rev-parse", "-q", "--verify", base]).is_err() {
            run(&["remote", "set-head", "origin", "--auto"])?;
        }
    }
    // Forced twice: git may remember a copy at this place that was cut short, and holds it locked.
    let work = task.work.to_string_lossy();
    run(&[
        "worktree", "add", "-q", "--force", "--force", "--detach", &work, base,
    ])
}

/// Copies files that git ignores from the folder of the user. What is in the copy already stays as it is.
fn bring(task: &Task, pattern: &str) -> Result<(), Broken> {
    let found = find(&task.repo, pattern);
    if found.is_empty() {
        let repo = task.repo.display();
        return Err(Broken::Error(format!(
            "setup: there is no {pattern} in {repo}"
        )));
    }
    for name in found {
        let (from, to) = (task.repo.join(&name), task.work.join(&name));
        // The slash says that it is a folder, which git cannot see where there is none yet.
        let slash = if from.is_dir() { "/" } else { "" };
        let shown = format!("{}{slash}", name.display());
        if git(&task.work, &["check-ignore", "--", &shown]).is_err() {
            return Err(Broken::Error(format!(
                "setup: git does not ignore {shown}, so a step could commit it"
            )));
        }
        if to.symlink_metadata().is_ok() {
            continue;
        }
        // First beside it: a copy that is cut short must not look like a whole one.
        let half = folders::tmp(&task.root).join("setup");
        if half.exists() {
            fs::remove_dir_all(&half)?;
        }
        fs::create_dir_all(&half)?;
        let mut command = task.command("cp", &task.repo);
        // Links in a folder stay links; times stay too, as builds go by them.
        command.arg("-RpH").arg(&from).arg(half.join("new"));
        task.must("setup: cp", command)?;
        fs::create_dir_all(to.parent().unwrap_or(&task.work))?;
        fs::rename(half.join("new"), &to)?;
        fs::remove_dir(&half)?;
    }
    Ok(())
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

/// Removes the copy of a job that is over, but not what would be lost with it. True: it is kept.
pub fn remove(id: &str, repo: &Path) -> bool {
    let work = folders::work(id);
    let _ = fs::remove_file(folders::setups(id));
    if !work.exists() {
        return false;
    }
    let nothing = |args: &[&str]| git(&work, args).is_ok_and(|out| out.is_empty());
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
    let is_free = nothing(&status) && nothing(&commits);
    !is_free || git(repo, &["worktree", "remove", &work.to_string_lossy()]).is_err()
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
