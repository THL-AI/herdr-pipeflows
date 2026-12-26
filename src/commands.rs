//! How a command of a pipeline runs: what it finds around it, and what its end means. See "Commands" in FORMAT.md.

use crate::json::{pairs, text};
use regex_lite::Regex;
use serde_json::{Map, Value};
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A program with the PATH of the user, and without the variables of the agent or the tab that started us.
pub fn program(name: &str) -> Command {
    let mut command = Command::new(name);
    for (key, _) in std::env::vars_os() {
        let of_agent = ["CLAUDECODE", "CLAUDE_CODE_", "HC_", "HERDR"];
        if of_agent
            .iter()
            .any(|x| key.to_string_lossy().starts_with(x))
        {
            command.env_remove(key);
        }
    }
    command.env("PATH", path(&[]));
    command
}

/// The PATH for programs that we start, with more folders before it.
pub fn path(before: &[&Path]) -> std::ffi::OsString {
    let home = std::env::home_dir().unwrap_or_default();
    let now = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let mut all: Vec<PathBuf> = before.iter().map(|x| x.into()).collect();
    all.extend([".cargo/bin", ".bun/bin", ".local/bin"].map(|x| home.join(x)));
    all.extend(std::env::split_paths(&now));
    std::env::join_paths(all).unwrap_or(now)
}

/// Results as variables: `ticket-id` is `$IN_TICKET_ID`. One that is not there is empty.
pub fn variables(names: &[&str], results: &Map<String, Value>) -> Vec<(String, String)> {
    let value = |n: &str| results.get(n).and_then(Value::as_str).unwrap_or("").into();
    names
        .iter()
        .map(|n| {
            (
                format!("IN_{}", n.to_uppercase().replace('-', "_")),
                value(n),
            )
        })
        .collect()
}

/// Ends a process group, whose number is the first line it reads, when nobody holds the other end of its input any more.
const END_GROUP: &str = r#"trap '' INT TERM HUP
read -r group && { read -r _; kill -KILL -- "-$group"; }"#;

/// The exit code, and all that was printed, without NUL: no variable can hold it, and the output may become one.
/// What the command leaves running in its process group is ended with it, and all of it when we are ended ourselves.
pub fn run(mut command: Command) -> Result<(i32, String), String> {
    let wrong = |e: std::io::Error| format!("cannot run the command: {e}");
    let (mut reader, writer) = std::io::pipe().map_err(wrong)?;
    command
        .stdin(Stdio::null())
        .stdout(writer.try_clone().map_err(wrong)?)
        .stderr(writer)
        .process_group(0);
    // Only we hold `alive`, so it closes however we end. The helper has its own group, or Ctrl-C would end it too.
    let (input, mut alive) = std::io::pipe().map_err(wrong)?;
    let mut helper = Command::new("bash")
        .args(["-c", END_GROUP])
        .stdin(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null()) // usually nothing is left to end, and it would say so
        .process_group(0)
        .spawn()
        .map_err(wrong)?;
    let child = command.spawn();
    drop(command); // it holds the other end of the pipe, and reading ends only when nobody does
    let reading = std::thread::spawn(move || {
        let mut all = vec![];
        reader.read_to_end(&mut all).map(|_| all)
    });
    let status = child.and_then(|mut child| {
        let told = writeln!(alive, "{}", child.id());
        let status = child.wait();
        told.and(status)
    });
    drop(alive);
    let _ = helper.wait();
    let status = status.map_err(wrong)?;
    let output = reading.join().expect("reading does not panic");
    let output = String::from_utf8_lossy(&output.map_err(wrong)?).replace('\0', "");
    let code = status.code().or(status.signal().map(|s| -s));
    Ok((code.unwrap_or(-1), output))
}

/// What a command that ran means for its step. Ok: the word of the way it takes, as in `pipeline::ways`, and its result. Err: it failed, and why.
pub fn judge(step: &Value, code: i32, output: &str) -> Result<(String, String), String> {
    let result = match clip(output, 6000) {
        x if x.is_empty() => "(no output)".into(),
        x => x,
    };
    if step["kind"] == "route" && code == 0 {
        let mut lines = output.lines().rev().map(str::trim);
        let case = lines.find(|l| !l.is_empty()).unwrap_or("");
        let cases: Vec<&str> = pairs(step, "to").iter().map(|(case, _)| *case).collect();
        if cases.contains(&case) {
            return Ok((case.into(), result));
        }
        let case: String = case.chars().take(200).collect();
        let cases = cases.join(", ");
        return Err(format!(
            "Its last line must be one of: {cases}. It was: {case}"
        ));
    }
    let result = format!("exit code {code}\n{result}");
    if code == 0 {
        Ok((String::new(), result))
    } else {
        Err(result)
    }
}

/// A long text keeps its beginning and its end.
fn clip(text: &str, most: usize) -> String {
    let text: Vec<char> = text.trim().chars().collect();
    if text.len() <= most {
        return text.iter().collect();
    }
    let first: String = text[..most / 2].iter().collect();
    let last: String = text[text.len() - most / 2..].iter().collect();
    format!("{first}\n\n[...]\n\n{last}")
}

/// `copy` of a `setup`: brings what git does not keep, such as `.env`, from the folder of the user into a copy of the project.
pub fn bring(patterns: &[&str], repo: &Path, copy: &Path) -> Result<(), String> {
    for pattern in patterns {
        let found = find(repo, pattern);
        if found.is_empty() {
            let repo = repo.display();
            return Err(format!("setup: there is no {pattern} in {repo}"));
        }
        for name in found {
            let (from, to) = (repo.join(&name), copy.join(&name));
            if to.exists() {
                continue; // git keeps it, or it is there from a try before
            }
            // git has to be told that it is a folder: it is not in the copy yet, and `deps/` ignores only folders.
            let slash = if from.is_dir() { "/" } else { "" };
            let mut ignored = program("git");
            ignored.args(["check-ignore", "-q", "--"]).current_dir(copy);
            ignored.arg(format!("{}{slash}", name.display()));
            if !ignored.status().is_ok_and(|s| s.success()) {
                return Err(format!(
                    "setup: git does not ignore {}, so an agent could commit it. Put it in .gitignore, or in .git/info/exclude",
                    name.display()
                ));
            }
            let above = to.parent().unwrap_or(copy);
            std::fs::create_dir_all(above).map_err(|e| format!("{}: {e}", above.display()))?;
            copy_all(&from, &to)?;
        }
    }
    Ok(())
}

/// Copies a file or a folder with all that is in it. Links inside a folder stay links.
pub fn copy_all(from: &Path, to: &Path) -> Result<(), String> {
    let done = Command::new("cp")
        .args(["-RpH", "--"])
        .args([from, to])
        .output()
        .map_err(|e| format!("cp: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&done.stderr).trim().into())
}

/// The paths in a folder that fit a pattern with `*` and `?`, but never git's own.
fn find(folder: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if !part.contains(['*', '?']) {
            found = found.iter().map(|f| f.join(part)).collect();
            continue;
        }
        let like = regex_lite::escape(part)
            .replace("\\*", ".*")
            .replace("\\?", ".");
        let like = Regex::new(&format!("^{like}$")).expect("our own pattern");
        let mut more = vec![];
        for f in &found {
            let entries = std::fs::read_dir(folder.join(f)).into_iter().flatten();
            let names = entries.flatten().map(|e| e.file_name());
            let names = names.filter(|n| n != ".git" && like.is_match(&n.to_string_lossy()));
            more.extend(names.map(|n| f.join(n)));
        }
        found = more;
    }
    found.retain(|f| folder.join(f).exists());
    found.sort();
    found
}

/// The command in `run`, for bash.
pub fn bash(of: &Value) -> Command {
    let mut command = program("bash");
    command.args(["-c", "--", text(of, "run")]);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_long_result_keeps_both_ends() {
        let step = json!({"kind": "check"});
        let (_, short) = judge(&step, 0, &"é".repeat(6000)).unwrap();
        assert_eq!(short, format!("exit code 0\n{}", "é".repeat(6000)));
        let long = judge(&step, 3, &format!("a{}z", "é".repeat(6000))).unwrap_err();
        assert!(long.starts_with("exit code 3\naé") && long.ends_with("éz"));
        assert!(long.contains("é\n\n[...]\n\né"));
    }
}
