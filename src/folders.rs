//! The data folder, the projects that it knows, and the folder of the user.

use crate::git::BY_HAND;
use crate::{draw, json, pipeline, timers};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const PIPELINES: &str = ".pipeflows"; // in a repo

/// The data folder, see INTERFACE.md.
pub fn home() -> PathBuf {
    let folder = match std::env::var_os("PIPEFLOWS_HOME") {
        Some(folder) => folder.into(),
        None => std::env::home_dir()
            .unwrap_or_default()
            .join(".local/share/pipeflows"),
    };
    // Whole, as commands get it too, and they work in other folders.
    std::path::absolute(&folder).unwrap_or(folder)
}

pub fn job_file(id: &str) -> PathBuf {
    home().join("jobs").join(format!("{id}.json"))
}

/// Where a command goes from the inbox when it cannot be read and may be the start of a job. Nothing looks there but people.
pub fn unread() -> PathBuf {
    home().join("unread")
}

/// The copy of the project where a job works, with all that it calls. `id` is that of the job that the user started.
pub fn work(id: &str) -> PathBuf {
    home().join("work").join(id)
}

/// What is known of the copy: `base`, the commit where it began, and `setups`, each `setup` that it has had.
pub fn made(id: &str) -> PathBuf {
    home().join("work").join(format!("{id}.json"))
}

/// Where copies of a job go to be removed, each under a number. Nothing in them is needed any more.
pub fn old(id: &str) -> PathBuf {
    home().join("work").join(format!("{id}.old"))
}

/// The TMPDIR of the commands of a job and of all that it calls.
pub fn tmp(id: &str) -> PathBuf {
    home().join("tmp").join(id)
}

/// The whole path of a file. Its folder is taken without links, so that one project does not count as two.
pub fn whole(file: &Path) -> Result<PathBuf, String> {
    let wrong = |e| format!("{}: {e}", file.display());
    let path = std::path::absolute(file).map_err(wrong)?;
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(format!("{} is no file", file.display()));
    };
    Ok(folder.canonicalize().map_err(wrong)?.join(name))
}

/// The name of the project whose pipelines are in this folder, and its repo when it is known. None: it is no folder for pipelines.
pub fn project(folder: &Path) -> Option<(String, Option<String>)> {
    let name = |p: &Path| p.file_name().unwrap_or_default().display().to_string();
    let above = folder.parent()?;
    if name(folder) == PIPELINES {
        return Some((name(above), Some(above.display().to_string())));
    }
    if above != home().join("private").canonicalize().ok()? {
        return None;
    }
    let repo = json::read(&folder.join(".repo")).ok();
    let repo = repo.and_then(|r| r.as_str().map(String::from));
    Some((name(folder), repo))
}

/// The project of a pipeline file and its repo.
pub fn repo_of(file: &Path) -> Result<(String, String), String> {
    match file.parent().and_then(project) {
        Some((name, Some(repo))) => Ok((name, repo)),
        _ => Err(format!("{} belongs to no known repo", file.display())),
    }
}

/// The folders with pipelines that were checked at some time.
pub fn known() -> Result<Vec<String>, String> {
    let file = home().join("projects.json");
    let wrong = |e: String| format!("{}: {e}", file.display());
    match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| wrong(e.to_string())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(wrong(e.to_string())),
    }
}

/// Adds a folder to the known ones. False: it is no folder for pipelines.
pub fn remember(folder: &Path) -> Result<bool, String> {
    if project(folder).is_none() {
        return Ok(false);
    }
    let mut all = known()?;
    let folder = folder.display().to_string();
    if !all.contains(&folder) {
        all.push(folder);
        json::write(&home().join("projects.json"), &json!(all))?;
    }
    Ok(true)
}

/// The pipeline files in a folder, by name.
pub fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut out: Vec<PathBuf> = entries
        .map(|e| e.path())
        .filter(|f| f.extension().is_some_and(|e| e == "json"))
        .filter(|f| f.file_name().is_some_and(|n| n != timers::FILE))
        .collect();
    out.sort();
    out
}

/// The repo of the pipelines in this folder without links, when it is known and there.
fn real_repo(folder: &Path) -> Option<PathBuf> {
    let (_, repo) = project(folder)?;
    Path::new(&repo?).canonicalize().ok()
}

/// The known folders of the project with this repo, which has no links in its path.
fn of_repo(repo: &Path) -> Result<Vec<PathBuf>, String> {
    let mut all: Vec<PathBuf> = known()?.into_iter().map(PathBuf::from).collect();
    all.retain(|folder| real_repo(folder).as_deref() == Some(repo));
    Ok(all)
}

/// All folders of the project that this one belongs to, also when it is not known yet. Without a repo it is alone.
pub fn of_project(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut all = match real_repo(folder) {
        Some(repo) => of_repo(&repo)?,
        None => vec![],
    };
    if !all.iter().any(|f| f == folder) {
        all.push(folder.into());
    }
    Ok(all)
}

/// The files of the project with this repo that a hook starts, also those with a mistake.
pub fn listeners(repo: &Path, hook: &str) -> Result<Vec<PathBuf>, String> {
    let repo = (repo.canonicalize()).map_err(|e| format!("{}: {e}", repo.display()))?;
    Ok(listeners_in(&of_repo(&repo)?, hook))
}

/// The same for the folders of a project.
pub fn listeners_in(folders: &[PathBuf], hook: &str) -> Vec<PathBuf> {
    let mut out = vec![];
    for folder in folders {
        let mut files = files(folder);
        files.retain(|f| {
            let p = json::read(f).unwrap_or_default();
            pipeline::hears(&p, &pipeline::name(f), hook)
        });
        out.extend(files);
    }
    out
}

/// The folder of the user for a folder in a git project. From the copy of a job, too, it is the user's own.
pub fn repo_around(folder: &Path) -> Result<PathBuf, String> {
    let ask = [
        "rev-parse",
        "--path-format=absolute",
        "--git-common-dir",
        "--show-toplevel",
    ];
    let both = BY_HAND.ask(folder, &ask).map_err(|why| {
        let why = String::from(why);
        format!("This is no folder of a git project. Say which one: --repo FOLDER\n{why}")
    })?;
    let (common, top) = both.split_once('\n').unwrap_or((&both, &both));
    // A submodule has its git folder in another place.
    Ok(Path::new(common.strip_suffix("/.git").unwrap_or(top)).into())
}

/// `pipeflows list`. A file with a mistake is an entry that says so.
pub fn list() -> Result<String, String> {
    let mut out = vec![];
    for folder in known()? {
        let folder = Path::new(&folder);
        let Some((project, repo)) = project(folder) else {
            continue;
        };
        for file in files(folder) {
            let mut entry = json!({"project": project, "repo": repo, "file": file.display().to_string(), "name": pipeline::name(&file)});
            match pipeline::read(&file) {
                Err(bad) => entry["error"] = json!(bad[0]),
                Ok(p) => {
                    for (key, value) in p.as_object().into_iter().flatten() {
                        entry[key] = value.clone();
                    }
                    entry["inputs"] = pipeline::inputs(&p).into_iter().collect();
                    entry["graph"] = draw::graph(json::list(&p, "steps"));
                }
            }
            out.push(entry);
        }
    }
    Ok(Value::from(out).to_string())
}

/// `pipeflows unseen`. A job starts from the default branch as it is on the remote; this is what the folder of the user has beyond it.
pub fn unseen(file: &Path) -> Result<String, String> {
    let file = whole(file)?;
    let (_, repo) = repo_of(&file)?;
    let git = |args: &[&str]| BY_HAND.ask(Path::new(&repo), args);
    // The pipelines are read from the folder of the user, so they are no news for a job.
    let files = git(&[
        "status",
        "--porcelain",
        "--",
        ":/",
        &format!(":(exclude,top){PIPELINES}"),
    ])?;
    let base = git(&["remote", "get-url", "origin"])
        .and_then(|_| git(&["rev-parse", "--abbrev-ref", "origin/HEAD"]))
        .ok();
    let commits: u64 = match &base {
        // Without a commit of its own, a new repo has no HEAD to count from.
        Some(base) => git(&["rev-list", "--count", &format!("{base}..HEAD")])
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0),
        None => 0,
    };
    let branch = git(&["branch", "--show-current"])?;
    let branch = if branch.is_empty() { "HEAD" } else { &branch };
    Ok(
        json!({"base": base, "branch": branch, "commits": commits, "files": files.lines().count()})
            .to_string(),
    )
}
