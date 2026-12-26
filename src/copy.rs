//! Copies files: what `setup` brings into a copy of the project, see "Setup" in FORMAT.md.

use crate::command::program;
use regex_lite::Regex;
use std::path::{Path, PathBuf};
use std::process::Command;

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
