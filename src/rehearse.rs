//! `pipeflows rehearse`: tries the commands of a pipeline on a copy of the project, before the first real run.

use crate::command::{self, Started};
use crate::git::BY_HAND;
use crate::json::{self, has, list, name_fits, pairs, text, texts};
use crate::{copy, folders, pipeline};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, io};

pub const HOW: &str = r#"Tries the commands of a pipeline on a copy of the project, before the first real run. No agent runs, and nothing leaves this computer.

  pipeflows rehearse new FILE CASE
      a fresh copy for one case, such as "conflict"; prints its folder. The same name again starts that case over
  pipeflows rehearse step FOLDER STEP [NAME=TEXT]...
      runs a step as the engine would and says what comes next. The names are inputs, or what steps give. Results are kept
      for later calls, and going back drops those of the steps in between, as in a real run. For a step without a command
      it only keeps what you say it gave.
      In place of a step: `setup` copies its files, the real ones with all that is in them, and runs its command;
      `on:1` runs the first of `on`
  pipeflows rehearse push FOLDER BRANCH PATH TEXT
      somebody else pushes one commit that writes this file, to a branch of the remote
  pipeflows rehearse end FILE
      deletes all copies of this pipeline, and its answers

In the folder of a case:
  remote.git   what `origin` is there: the branches and tags as this computer last saw them. Move them to play other people
  repo         the user's own folder; the default branch is checked out
  work         the worktree of the job, where steps run
  ../answers/  for all cases: a script by you for each program that must not really run. answers/gh plays `gh`. What it has to
               remember, such as a comment that was posted, it keeps in the folder "$CASE", which is this one. gh, glab, bkt,
               curl, wget, ssh, scp and rsync fail until they have one. Give one to anything else that publishes, deploys,
               pays or writes outside the folder: that is not stopped by itself
  calls        what those programs were called with
  log          what the last command printed

git reaches only remotes on this disk, and gh is not signed in, even without a stand-in."#;

const FAKE: [&str; 8] = ["gh", "glab", "bkt", "curl", "wget", "ssh", "scp", "rsync"];
const SECRETS: [&str; 6] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GITLAB_TOKEN",
    "SSH_AUTH_SOCK",
];

/// Each program in `bin` of a case begins with this: it writes down how it was called.
const NOTE_CALL: &str = r#"#!/bin/bash
here=$(cd "$(dirname "$0")/.." && pwd); name=$(basename "$0")
{ printf '%s' "$name"; [ $# = 0 ] || printf ' %q' "$@"; echo; } >> "$here/calls"
"#;
const PLAY_ANSWER: &str = r#"answers=$(cd "$here/../answers" && pwd)
export CASE=$here
[ -e "$answers/$name" ] || { echo "rehearsal: there is no answers/$name to play: $name $*" >&2; exit 1; }
[ -x "$answers/$name" ] || exec bash "$answers/$name" "$@"
exec "$answers/$name" "$@"
"#;
/// A hook that is pulled here starts nothing.
const START_NOTHING: &str = r#"echo "rehearsal, nothing is started: $name $*"
"#;

/// Ends a process group, whose number is the first line it reads, when nobody holds the other end of its input any more.
const END_GROUP: &str = r#"trap '' INT TERM HUP
read -r group && { read -r _; kill -KILL -- "-$group"; }"#;

/// The folder of one case, and its case.json.
struct Case {
    folder: PathBuf,
    file: PathBuf,
    results: BTreeMap<String, String>,
    /// Name of a result -> id of the step that gave it. What was given by hand to another step has none.
    givers: BTreeMap<String, String>,
}

impl Case {
    fn open(folder: &Path) -> Result<Case, String> {
        let is_case = |f: &PathBuf| {
            let all = home().canonicalize().ok();
            all.is_some() && f.parent().and_then(Path::parent) == all.as_deref()
        };
        let folder = folder.canonicalize().ok().filter(is_case);
        let kept = folder.and_then(|f| Some((json::read(&f.join("case.json")).ok()?, f)));
        let Some((kept, folder)) = kept else {
            return Err("This is not the folder of a case. `new` makes one".into());
        };
        Ok(Case {
            folder,
            file: text(&kept, "file").into(),
            results: serde_json::from_value(kept["results"].clone()).unwrap_or_default(),
            givers: serde_json::from_value(kept["givers"].clone()).unwrap_or_default(),
        })
    }

    fn save(&self) -> Result<(), String> {
        let file = self.file.display().to_string();
        let kept = json!({"file": file, "results": self.results, "givers": self.givers});
        let file = self.folder.join("case.json");
        fs::write(&file, kept.to_string()).map_err(wrong(&file))
    }

    /// Makes the stand-ins, and gives a command their folder first on the PATH and no way out.
    fn shield(&self, command: &mut Command) -> Result<(), String> {
        let bin = self.folder.join("bin");
        let put = |name: &str, script: String| {
            let file = bin.join(name);
            fs::write(&file, script)
                .and_then(|()| fs::set_permissions(&file, fs::Permissions::from_mode(0o755)))
                .map_err(wrong(&file))
        };
        let mut names: BTreeSet<String> = FAKE.map(String::from).into();
        let answers = self.folder.with_file_name("answers");
        for entry in fs::read_dir(&answers).map_err(wrong(&answers))?.flatten() {
            names.insert(entry.file_name().to_string_lossy().into());
        }
        for name in names {
            put(&name, format!("{NOTE_CALL}{PLAY_ANSWER}"))?;
        }
        put("pipeflows", format!("{NOTE_CALL}{START_NOTHING}"))?;
        for secret in SECRETS {
            command.env_remove(secret);
        }
        command
            .env("PATH", shielded_path(&bin)?)
            .env("TMPDIR", self.folder.join("tmp"))
            .env("GH_CONFIG_DIR", self.folder.join("gh"))
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("PIPEFLOWS_JOB", "rehearsal");
        Ok(())
    }

    /// Runs a command shielded. The exit code, and all that was printed.
    fn run(&self, mut command: Command) -> Result<(i32, String), String> {
        self.shield(&mut command)?;
        attended(&mut command, &self.folder.join("log"))
            .map_err(|e| format!("cannot run the command: {e}"))
    }

    /// The branches and tags of the remote, and where they are.
    fn refs(&self) -> Result<BTreeMap<String, String>, String> {
        let format = "--format=%(refname) %(objectname:short)";
        let all = git(&self.folder.join("remote.git"), &["for-each-ref", format])?;
        let all = all.lines().filter_map(|l| l.split_once(' '));
        Ok(all.map(|(name, at)| (name.into(), at.into())).collect())
    }

    /// What the stand-ins were called with until now.
    fn calls(&self) -> Vec<String> {
        let all = fs::read(self.folder.join("calls")).unwrap_or_default();
        let all = String::from_utf8_lossy(&all);
        all.lines().map(String::from).collect()
    }
}

/// The PATH with the stand-ins first. Without them the real programs would run, so then nothing may.
fn shielded_path(bin: &Path) -> Result<OsString, String> {
    command::path(&[bin]).map_err(|_| {
        format!(
            "Nothing was run: the stand-ins cannot be on the PATH, as a folder has a colon in its name. \
             Look at the project, the data folder and your home folder: {}",
            bin.display()
        )
    })
}

/// Runs a command that ends with us, however we end.
fn attended(command: &mut Command, log: &Path) -> io::Result<(i32, String)> {
    // Only we hold `alive`, so it closes with us. The helper has its own group, or Ctrl-C would end it too.
    let (input, mut alive) = io::pipe()?;
    let mut helper = Command::new("bash")
        .args(["-c", END_GROUP])
        .stdin(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let mut started = Started::new(command, fs::File::create(log)?)?;
    writeln!(alive, "{}", started.group())?;
    let status = loop {
        match started.over()? {
            Some(status) => break status,
            None => std::thread::sleep(command::LOOK),
        }
    };
    helper.kill()?; // the group is gone, and its number may get another meaning
    helper.wait()?;
    let output = command::as_text(&fs::read(log)?);
    Ok((command::exit_code(status), output))
}

fn wrong(path: &Path) -> impl Fn(io::Error) -> String {
    move |e| format!("{}: {e}", path.display())
}

fn home() -> PathBuf {
    folders::home().join("rehearsals")
}

/// The folder with all cases of a pipeline.
fn cases(project: &str, file: &Path) -> PathBuf {
    home().join(format!("{project}-{}", pipeline::name(file)))
}

fn read(file: &Path) -> Result<Value, String> {
    pipeline::read(file).map_err(|bad| format!("Not valid yet:\n- {}", bad.join("\n- ")))
}

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    Ok(BY_HAND.ask(folder, args)?)
}

/// The default branch of the remote. A real job asks the remote when `origin/HEAD` leads to nothing, but that writes into the repo.
fn default_branch(own: &Path) -> Result<String, String> {
    const HEAD: &str = "refs/remotes/origin/HEAD";
    let known = git(own, &["rev-parse", "-q", "--verify", HEAD])
        .and_then(|_| git(own, &["symbolic-ref", "-q", HEAD]));
    match known
        .as_deref()
        .map(|b| b.strip_prefix("refs/remotes/origin/"))
    {
        Ok(Some(branch)) => Ok(branch.into()),
        _ => Err(format!(
            "The default branch of the remote is not known in {}: run `git remote set-head origin --auto` there and try again",
            own.display()
        )),
    }
}

/// `new`: the copy. The folder of the user is only read.
pub fn new(file: &Path, case: &str) -> Result<String, String> {
    let file = folders::whole(file)?;
    let (project, own) = folders::repo_of(&file)?;
    let own = Path::new(&own);
    read(&file)?;
    if !name_fits(case) || case == "answers" {
        return Err(
            "The name of a case has small letters, digits and dashes, and is not `answers`".into(),
        );
    }
    let has_remote = git(own, &["remote", "get-url", "origin"]).is_ok();
    let main = if has_remote {
        default_branch(own)?
    } else {
        git(own, &["branch", "--show-current"])?
    };
    let all = cases(&project, &file);
    shielded_path(&all.join(case).join("bin"))?;
    fs::create_dir_all(all.join("answers")).map_err(wrong(&all))?;
    let folder = all.canonicalize().map_err(wrong(&all))?.join(case);
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(wrong(&folder))?;
    }
    for name in ["remote.git", "bin", "tmp", "gh"] {
        fs::create_dir_all(folder.join(name)).map_err(wrong(&folder))?;
    }
    let (remote, repo) = (folder.join("remote.git"), folder.join("repo"));

    // The remote is what the user's repo knows of its own one, or its branches when it has none.
    let main = if main.is_empty() { "main" } else { &main };
    git(&remote, &["init", "-q", "--bare", "-b", main])?;
    let own_path = own.display().to_string();
    let mut fetch = vec!["fetch", "-q", &own_path, "+refs/tags/*:refs/tags/*"];
    if has_remote {
        fetch.extend([
            "+refs/remotes/origin/*:refs/heads/*",
            "^refs/remotes/origin/HEAD",
        ]);
    } else {
        fetch.push("+refs/heads/*:refs/heads/*");
    }
    git(&remote, &fetch)?;

    let remote = remote.display().to_string();
    git(&folder, &["clone", "-q", &remote, "repo"])?;
    for key in ["user.name", "user.email"] {
        if let Ok(value) = git(own, &["config", key]) {
            git(&repo, &["config", key, &value])?;
        }
    }
    if !has_remote {
        git(&repo, &["remote", "remove", "origin"])?;
    }
    // What the user ignores only for themselves is ignored in the copies of real jobs too.
    let exclude = git(own, &["rev-parse", "--git-path", "info/exclude"])?;
    let exclude = own.join(exclude);
    if exclude.exists() {
        let to = repo.join(".git/info");
        fs::create_dir_all(&to).map_err(wrong(&to))?;
        copy::copy_all(&exclude, &to.join("exclude"))?;
    }
    let base = if has_remote { "origin/HEAD" } else { "HEAD" };
    git(
        &repo,
        &["worktree", "add", "-q", "--detach", "../work", base],
    )?;
    // The pipelines are read from the folder of the user, also when they are not committed.
    let pipelines = own.join(folders::PIPELINES);
    if file.parent() == Some(&pipelines) {
        let to = repo.join(folders::PIPELINES);
        fs::create_dir_all(&to).map_err(wrong(&to))?;
        copy::copy_all(&pipelines.join("."), &to)?;
    }

    let shown = folder.display().to_string();
    Case {
        folder,
        file,
        results: BTreeMap::new(),
        givers: BTreeMap::new(),
    }
    .save()?;
    Ok(shown)
}

/// `step`: runs one, `setup`, or an entry of `on`, and says what came of it.
pub fn step(folder: &Path, id: &str, given: &[&str]) -> Result<String, String> {
    let mut case = Case::open(folder)?;
    let p = read(&case.file)?;
    let steps = list(&p, "steps");
    let mut names: BTreeSet<&str> = pipeline::inputs(&p).iter().map(|(name, _)| *name).collect();
    names.extend(steps.iter().filter_map(|s| s["gives"].as_str()));
    let mut told = vec![];
    for g in given {
        let Some((name, value)) = g.split_once('=').filter(|(n, _)| names.contains(n)) else {
            let names: Vec<&str> = names.into_iter().collect();
            let names = names.join(", ");
            return Err(format!("{g}: it must be NAME=TEXT with one of {names}"));
        };
        case.results.insert(name.into(), value.into());
        case.givers.remove(name);
        told.push(name);
    }

    let (refs, calls) = (case.refs()?, case.calls().len());
    let mut out = if id == "setup" {
        setup(&case, &p)?
    } else if let Some(n) = id.strip_prefix("on:") {
        let n = n.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let entry = n.and_then(|n| list(&p, "on").get(n));
        let entry = entry.ok_or("There is no such entry in `on`")?;
        beside(&case, &p, entry)?
    } else if let Some(i) = steps.iter().position(|s| text(s, "id") == id) {
        if has(&steps[i], "run") {
            with_command(&mut case, steps, i)?
        } else {
            without_command(&mut case, steps, i, &told)?
        }
    } else {
        let ids: Vec<&str> = steps.iter().map(|s| text(s, "id")).collect();
        let ids = ids.join(", ");
        return Err(format!("There is no step {id}. There are: {ids}"));
    };

    let after = case.refs()?;
    let all: BTreeSet<&String> = refs.keys().chain(after.keys()).collect();
    for name in all {
        let (old, new) = (refs.get(name), after.get(name));
        if old != new {
            let old = old.map_or("new", String::as_str);
            let new = new.map_or("deleted", String::as_str);
            out.push(format!("-- on the remote: {name} {old} → {new}"));
        }
    }
    let called = case.calls().into_iter().skip(calls);
    out.extend(called.map(|line| format!("-- called: {line}")));
    case.save()?;
    Ok(out.join("\n"))
}

fn setup(case: &Case, p: &Value) -> Result<Vec<String>, String> {
    let setup = &p["setup"];
    if !has(p, "setup") {
        return Err("This pipeline has no `setup`".into());
    }
    let work = case.folder.join("work");
    let files = texts(setup, "copy");
    let (_, own) = folders::repo_of(&case.file)?;
    copy::bring(&BY_HAND, &files, Path::new(&own), &work, copy::copy_all)?;
    let copied = match files.is_empty() {
        true => "nothing".into(),
        false => files.join(", "),
    };
    let mut out = vec![format!("-- copied: {copied}")];
    if has(setup, "run") {
        let mut command = command::bash(setup, &case.results);
        command.current_dir(&work);
        let (code, output) = case.run(command)?;
        out.push(output.trim_end().into());
        out.push(format!("-- exit code {code}"));
    }
    let changed = git(&work, &["status", "--short"])?;
    if !changed.is_empty() {
        out.push(format!(
            "-- it changed files that git keeps, and an agent could commit them:\n{changed}"
        ));
    }
    Ok(out)
}

/// Runs the command of a step or of an entry of `on` with what it needs. The exit code, what it printed, and what to show.
fn run(
    case: &Case,
    of: &Value,
    folder: &str,
    more: &[(&str, &str)],
) -> Result<(i32, String, Vec<String>), String> {
    let needs = texts(of, "needs");
    let mut out = vec![];
    let mut empty = needs.clone();
    empty.retain(|n| !case.results.contains_key(*n));
    if !empty.is_empty() {
        let empty = empty.join(", ");
        out.push(format!("(empty, as nothing gave it: {empty})"));
    }
    let mut command = command::bash(of, &case.results);
    command
        .current_dir(case.folder.join(folder))
        .envs(more.iter().copied());
    let (code, output) = case.run(command)?;
    out.push(output.trim_end().into());
    out.push(format!("-- exit code {code}"));
    Ok((code, output, out))
}

/// An entry of `on`. It works in the folder of the user.
fn beside(case: &Case, p: &Value, entry: &Value) -> Result<Vec<String>, String> {
    if has(entry, "hook") {
        let mut with = Map::new();
        for (k, n) in pairs(entry, "with") {
            let value = case.results.get(n.as_str().unwrap_or("")).cloned();
            with.insert(k.into(), value.unwrap_or_default().into());
        }
        let (hook, with) = (text(entry, "hook"), Value::from(with));
        return Ok(vec![format!(
            "-- would pull the hook {hook} with {with}. Nothing is started here"
        )]);
    }
    let event = [("EVENT_TEXT", "done"), ("EVENT_PIPELINE", text(p, "name"))];
    let began = Instant::now();
    let (_, _, mut out) = run(case, entry, "repo", &event)?;
    if began.elapsed() > Duration::from_secs(60) {
        out.push("-- it took more than a minute, and a real run stops it then".into());
    }
    Ok(out)
}

fn without_command(
    case: &mut Case,
    steps: &[Value],
    i: usize,
    told: &[&str],
) -> Result<Vec<String>, String> {
    let s = &steps[i];
    if let Some(gives) = s["gives"].as_str() {
        if !told.contains(&gives) {
            return Err(format!(
                "This step has no command. Say what it gave: {gives}=TEXT"
            ));
        }
        case.givers.insert(gives.into(), text(s, "id").into());
    }
    let next = match s["kind"] == "route" {
        true => "The way it takes is up to you".into(),
        false => goes_on(steps, i, ""),
    };
    Ok(vec![format!("-- kept. {next}")])
}

/// A `check` or a `route`: what its end means for the results, and where the job goes from here.
fn with_command(case: &mut Case, steps: &[Value], i: usize) -> Result<Vec<String>, String> {
    let s = &steps[i];
    let (code, output, mut out) = run(case, s, "work", &[])?;
    let (way, result) = match command::judge(s, code, &output) {
        Ok(passed) => passed,
        Err(why) => {
            if code == 0 {
                out.push(format!("-- {why}"));
            }
            if has(s, "back") {
                out.extend(goes_back(case, steps, i));
                return Ok(out);
            }
            if !has(s, "else") {
                out.push("-- stops, and the user gets a card".into());
                return Ok(out);
            }
            ("else".into(), why)
        }
    };
    if let Some(gives) = s["gives"].as_str() {
        case.results.insert(gives.into(), result);
        case.givers.insert(gives.into(), text(s, "id").into());
    }
    out.push(format!("-- {}", goes_on(steps, i, &way)));
    Ok(out)
}

fn goes_on(steps: &[Value], i: usize, way: &str) -> String {
    let ways = pipeline::ways(steps, i);
    let to = ways.iter().find(|(word, _)| *word == way);
    let to = to.map_or(pipeline::END, |(_, to)| to);
    let step = steps.iter().find(|s| text(s, "id") == to);
    format!(
        "goes on to: {}",
        step.map_or("the end", |s| text(s, "title"))
    )
}

/// Drops the results of the steps after the one that it goes back to.
fn goes_back(case: &mut Case, steps: &[Value], i: usize) -> Vec<String> {
    let back = &steps[i]["back"];
    let to = steps[..i].iter().position(|s| s["id"] == back["to"]);
    let to = to.unwrap_or(0); // there is one, as the file is valid
    let mut gone: Vec<String> = case.results.keys().cloned().collect();
    gone.retain(|name| !pipeline::stays(steps, to, name, case.givers.get(name)));
    for name in &gone {
        case.results.remove(name);
        case.givers.remove(name);
    }
    let (title, max) = (text(&steps[to], "title"), &back["max"]);
    vec![
        format!("-- goes back to: {title}, at most {max}×, then the user gets a card"),
        match gone.is_empty() {
            true => "-- nothing to drop".into(),
            false => format!("-- dropped, to be made again: {}", gone.join(", ")),
        },
    ]
}

/// `push`: somebody else changes a file on the remote.
pub fn push(folder: &Path, branch: &str, path: &str, content: &str) -> Result<String, String> {
    let case = Case::open(folder)?;
    let mut parts = Path::new(path).components();
    if path.is_empty() || !parts.all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("{path}: it must be the path of a file in the repo"));
    }
    let other = case.folder.join("other");
    if other.exists() {
        fs::remove_dir_all(&other).map_err(wrong(&other))?; // from a push that failed
    }
    git(
        &case.folder,
        &["clone", "-q", "-b", branch, "remote.git", "other"],
    )?;
    let file = other.join(path);
    fs::create_dir_all(file.parent().unwrap_or(&other))
        .and_then(|()| fs::write(&file, format!("{content}\n")))
        .map_err(wrong(&file))?;
    git(&other, &["add", "-f", "--", path])?;
    for (key, value) in [
        ("user.name", "Somebody else"),
        ("user.email", "else@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        git(&other, &["config", key, value])?;
    }
    let message = format!("Somebody else changes {path}");
    git(&other, &["commit", "-q", "-m", &message])?;
    let to = format!("HEAD:refs/heads/{branch}");
    git(&other, &["push", "-q", "origin", &to])?;
    let now = git(&other, &["rev-parse", "--short", "HEAD"])?;
    fs::remove_dir_all(&other).map_err(wrong(&other))?;
    Ok(format!("{branch} on the remote is now {now}"))
}

/// `end`: deletes all cases of a pipeline.
pub fn end(file: &Path) -> Result<String, String> {
    let file = folders::whole(file)?;
    let (project, _) = folders::repo_of(&file)?;
    let all = cases(&project, &file);
    let shown = all.display();
    if !all.exists() {
        return Err(format!("There are no copies of this pipeline: {shown}"));
    }
    fs::remove_dir_all(&all).map_err(wrong(&all))?;
    Ok(format!("Deleted {shown}"))
}
