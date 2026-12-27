//! `pipeflows check`: what is wrong in a file, or its drawing with some notes.

use crate::json::{self, has, list, pairs, text};
use crate::{command, draw, folders, pipeline, timers};
use regex_lite::Regex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub fn check(file: &Path) -> Result<String, String> {
    let file = folders::whole(file)?;
    let folder = file.parent().unwrap_or(&file);
    let project = folders::of_project(folder)?;
    let is_timers = file.file_name().is_some_and(|n| n == timers::FILE);
    let mut out = if is_timers {
        check_timers(&file, folder, &project)
    } else {
        check_pipeline(&file, folder, &project)
    }
    .map_err(|bad| format!("Not valid yet:\n- {}", bad.join("\n- ")))?;
    if !folders::remember(folder)? {
        out.push(
            "Note: this folder is not a pipeline folder, so the panel will not show it.".into(),
        );
    }
    Ok(out.join("\n\n"))
}

/// `project`: all folders of the project, as a hook is known in all of them.
fn check_timers(
    file: &Path,
    folder: &Path,
    project: &[PathBuf],
) -> Result<Vec<String>, Vec<String>> {
    if !file.exists() {
        return Err(vec!["there is no such file".into()]);
    }
    let mut out = vec![];
    for t in timers::read(folder)? {
        let starts = starts(project, text(&t, "hook"), &t, true);
        out.push(format!("◷ {}\n  {starts}", timers::words(&t)));
    }
    if out.is_empty() {
        out.push("No timers.".into());
    }
    Ok(out)
}

fn check_pipeline(
    file: &Path,
    folder: &Path,
    project: &[PathBuf],
) -> Result<Vec<String>, Vec<String>> {
    let p = pipeline::read(file)?;
    let commands = commands(&p);
    let unreadable: Vec<String> = commands
        .iter()
        .filter_map(|(at, command)| Some(format!("{at}: {}", unreadable(command)?)))
        .collect();
    if !unreadable.is_empty() {
        return Err(unreadable);
    }

    let mut out = vec![draw::draw(&p)];
    for agent in pipeline::agents(&p) {
        if !is_installed(agent) {
            out.push(format!("Note: {agent} is not installed on this computer"));
        }
    }
    for (at, command) in &commands {
        let words = only_linux(command);
        if !words.is_empty() {
            out.push(format!(
                "Note: {at} will not run on a Mac: {}",
                words.join(", ")
            ));
        }
    }
    let name = pipeline::name(file);
    let calls_it = |f: &Path| {
        let p = json::read(f).unwrap_or_default();
        list(&p, "steps").iter().any(|s| s["pipeline"] == *name)
    };
    let mut callers = folders::files(folder);
    callers.retain(|f| f != file && calls_it(f));
    if !callers.is_empty() {
        let names: Vec<String> = callers.iter().map(|f| pipeline::name(f)).collect();
        let names = names.join(", ");
        out.push(format!(
            "Called by: {names}. A change here changes them too."
        ));
    }
    for e in list(&p, "on").iter().filter(|e| has(e, "hook")) {
        out.push(starts(project, text(e, "hook"), e, false));
    }
    // A mistake in the timers is told when they are checked themselves.
    let timers = project
        .iter()
        .flat_map(|f| timers::read(f).unwrap_or_default());
    for t in timers {
        if pipeline::hears(&p, &name, text(&t, "hook")) {
            out.push(format!("Started by a timer: {}", timers::words(&t)));
        }
    }
    Ok(out)
}

/// What a hook does in this project, for people. `from` is what pulls it, with its `with`.
fn starts(project: &[PathBuf], hook: &str, from: &Value, is_timer: bool) -> String {
    let listeners = folders::listeners_in(project, hook);
    let names: Vec<String> = listeners.iter().map(|f| pipeline::name(f)).collect();
    let mut out = match names.is_empty() {
        true => format!("The hook {hook} starts: nothing yet"),
        false => format!("The hook {hook} starts: {}", names.join(", ")),
    };
    let given = pairs(from, "with");
    for (file, name) in listeners.iter().zip(&names) {
        let p = match pipeline::read(file) {
            Ok(p) => p,
            Err(bad) => {
                let why = &bad[0];
                out += &format!("\nNote: {name} will not start, as its file has a mistake: {why}");
                continue;
            }
        };
        if is_timer && has(&p, "input") {
            continue; // a timer starts it without a text too
        }
        let mut missing: Vec<&str> = pipeline::inputs(&p).iter().map(|(name, _)| *name).collect();
        missing.retain(|n| !given.iter().any(|(k, _)| k == n));
        if !missing.is_empty() {
            let missing = missing.join(", ");
            out += &format!("\nNote: {name} will not start, as this hook does not give {missing}");
        }
    }
    out
}

/// Every command in the file, with the place where it is.
fn commands(p: &Value) -> Vec<(String, &str)> {
    let mut out = vec![];
    for s in list(p, "steps") {
        for key in ["run", "try"] {
            out.push((format!("step `{}`", text(s, "id")), text(s, key)));
        }
    }
    out.push(("`setup`".into(), text(&p["setup"], "run")));
    for (i, e) in list(p, "on").iter().enumerate() {
        out.push((format!("on {}", i + 1), text(e, "run")));
    }
    out.retain(|(_, command)| !command.is_empty());
    out
}

/// Why the bash that jobs run with cannot even read a command. It runs nothing.
fn unreadable(command: &str) -> Option<String> {
    match command::program("bash")
        .args(["-n", "-c", "--", command])
        .output()
    {
        Ok(done) if done.status.success() => None,
        Ok(done) => {
            let why = String::from_utf8_lossy(&done.stderr);
            let why = why.trim().lines().next().unwrap_or("?");
            Some(format!("bash cannot read its command: {why}"))
        }
        Err(e) => Some(format!("cannot try its command with bash: {e}")),
    }
}

fn is_installed(program: &str) -> bool {
    // As `command::program` has it.
    let path = command::path(&[]).unwrap_or_else(|_| command::own_path());
    std::env::split_paths(&path).any(|folder| {
        let file = folder.join(program).metadata();
        file.is_ok_and(|f| f.is_file() && f.permissions().mode() & 0o111 != 0)
    })
}

/// What a Mac does not have in a command: its tools are the BSD ones, and its bash is 3.2.
fn only_linux(command: &str) -> Vec<&str> {
    let pattern = Regex::new(
        r"(?m)\bsed (?:-\w+ )*-i\b(?: ?'')?|\bgrep -\w*P|\bdate -d|\breadlink -f|\bmapfile\b|\breadarray\b|\bdeclare -A|(?:^|[|;&(]\s*)timeout \d|\bxargs -\w*d|\bnotify-send\b|\bsystemctl\b",
    )
    .expect("our own pattern");
    let found = pattern.find_iter(command).map(|m| m.as_str());
    let words: BTreeSet<&str> = found
        .filter(|w| !w.ends_with("''")) // `sed -i ''` is how a Mac wants it
        .map(|w| w.trim_matches([' ', '\t', '\n', '|', ';', '&', '(']))
        .collect();
    words.into_iter().collect()
}
