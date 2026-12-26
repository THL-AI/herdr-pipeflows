//! A job: what `start` makes, the service moves on, and `jobs/<id>.json` keeps.

use crate::json::{self, has, list, pairs, text, texts};
use crate::{folders, pipeline};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Working,
    /// It has called another pipeline and waits for that. It takes no place.
    Calling,
    Waiting,
    Done,
}

/// The steps are those of the file when the job was started, so a change of the file does not touch it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub project: String,
    /// The folder of the user.
    pub repo: String,
    pub file: String,
    pub pipeline: String,
    pub title: String,
    pub steps: Vec<Value>,
    /// What the copy of the project needs: the `setup` of all that called it, then its own.
    pub setups: Vec<Value>,
    /// Which results a caller gets. None: that of the last step that was passed.
    pub gives: Vec<String>,
    /// The job that called it.
    pub parent: Option<String>,
    /// The job that the user started: itself, or the first of those that called.
    pub root: String,
    /// Id of a step -> id of the job that it called.
    pub children: BTreeMap<String, String>,
    pub status: Status,
    /// Index of the step where it is; the number of steps when it is done.
    pub at: usize,
    pub from: usize,
    /// The inputs, and what the steps gave: name -> text.
    pub results: BTreeMap<String, String>,
    /// Id of a step that is over -> its way.
    pub passed: BTreeMap<String, String>,
    pub runs: Vec<Run>,
    /// How often its step has broken off in a row.
    pub errors: u32,
    /// How many cards it has had.
    pub cards: u64,
    pub card: Option<Value>,
    pub created: f64,
    pub since: f64,
}

/// One run of a step that is over.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub step: String,
    pub outcome: Outcome,
    pub summary: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Done,
    Failed,
    Error,
    Stopped,
}

/// Seconds since 1970.
pub fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs_f64()
}

/// A long text keeps its beginning and its end.
pub fn clip(text: &str, characters: usize) -> String {
    let count = text.chars().count();
    if count <= characters {
        return text.into();
    }
    let half = characters / 2;
    let start: String = text.chars().take(half).collect();
    let end: String = text.chars().skip(count - half).collect();
    format!("{start}\n\n[...]\n\n{end}")
}

/// What the command line says about a new job.
#[derive(Default)]
pub struct Start<'a> {
    pub file: &'a str,
    pub from: Option<&'a str>,
    pub set: Vec<(&'a str, &'a str)>,
    pub text: &'a str,
}

/// `pipeflows start`: puts a whole job into the inbox, so nothing can refuse it later. Returns its id.
pub fn start(o: &Start) -> Result<String, String> {
    let file = folders::whole(Path::new(o.file))?;
    let p = pipeline::read(&file).map_err(|bad| bad[0].clone())?;
    let steps = list(&p, "steps");
    let from = match o.from {
        None => 0,
        Some(id) => steps
            .iter()
            .position(|s| s["id"] == id)
            .ok_or(format!("there is no step {id}"))?,
    };
    let results = given(&p, from, o)?;
    let first = pipeline::inputs(&p)[0].0;
    let about = text(&p, "about");
    let title = [o.text, results.get(first).map_or("", String::as_str), about]
        .into_iter()
        .flat_map(str::lines)
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let title = title.chars().take(90).collect();
    let id = new_id(text(&p, "name"));
    let mut job = new(id, &file, &p, title, results)?;
    (job.at, job.from) = (from, from);
    job.arrive();
    send(&json!({"cmd": "start", "job": job}))?;
    Ok(job.id)
}

/// The job that a step calls. It works in the copy of its caller.
pub fn call(caller: &Job, id: String) -> Result<Job, String> {
    let step = &caller.steps[caller.at];
    let file = called(Path::new(&caller.file), step);
    let p = pipeline::read(&file).map_err(|bad| format!("{}: {}", file.display(), bad[0]))?;
    let value = |name: &Value| {
        let name = name.as_str().unwrap_or("");
        caller.results.get(name).cloned().unwrap_or_default()
    };
    let with = pairs(step, "with").into_iter();
    let results = with.map(|(name, from)| (name.into(), value(from)));
    let mut job = new(id, &file, &p, caller.title.clone(), results.collect())?;
    job.parent = Some(caller.id.clone());
    job.root = caller.root.clone();
    let own = std::mem::replace(&mut job.setups, caller.setups.clone());
    for setup in own {
        if !job.setups.contains(&setup) {
            job.setups.push(setup);
        }
    }
    Ok(job)
}

/// The file of the pipeline that a step of this one calls.
fn called(file: &Path, step: &Value) -> PathBuf {
    file.with_file_name(format!("{}.json", text(step, "pipeline")))
}

/// A job of a valid pipeline, at its first step.
fn new(
    id: String,
    file: &Path,
    p: &Value,
    title: String,
    results: BTreeMap<String, String>,
) -> Result<Job, String> {
    if let Some(what) = not_yet(p, file) {
        return Err(format!("this version cannot run {what} yet"));
    }
    let folder = file.parent().unwrap_or(file);
    let Some((project, repo)) = folders::project(folder) else {
        return Err(format!("{} is in no folder for pipelines", file.display()));
    };
    let Some(repo) = repo else {
        let file = folder.join(".repo");
        return Err(format!("{} must hold the path of the repo", file.display()));
    };
    let mut job = Job {
        root: id.clone(),
        id,
        project,
        repo,
        file: file.display().to_string(),
        pipeline: text(p, "name").into(),
        title,
        steps: list(p, "steps").to_vec(),
        setups: p.get("setup").into_iter().cloned().collect(),
        gives: texts(p, "gives").into_iter().map(String::from).collect(),
        parent: None,
        children: BTreeMap::new(),
        status: Status::Queued,
        at: 0,
        from: 0,
        results,
        passed: BTreeMap::new(),
        runs: vec![],
        errors: 0,
        cards: 0,
        card: None,
        created: now(),
        since: 0.0,
    };
    job.arrive();
    Ok(job)
}

impl Job {
    /// It has come to its step, which has to begin now.
    pub fn arrive(&mut self) {
        let is_call = self.steps[self.at]["kind"] == "pipeline";
        self.status = if is_call {
            Status::Calling
        } else {
            Status::Queued
        };
        self.since = now();
    }

    /// The job that its step calls now, when it is there already.
    pub fn child<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        let step = self.steps.get(self.at)?;
        jobs.get(self.children.get(text(step, "id"))?)
    }

    /// What a caller gets back.
    pub fn answer(&self) -> String {
        let mut gives: Vec<&str> = self.gives.iter().map(String::as_str).collect();
        if gives.is_empty() {
            let passed = |s: &&Value| self.passed.contains_key(text(s, "id"));
            let last = self.steps.iter().rfind(passed);
            gives.extend(last.map(|s| text(s, "gives")));
        }
        let mut out = format!("The pipeline `{}` is done.", self.pipeline);
        for name in gives {
            if let Some(result) = self.results.get(name) {
                out += &format!("\n\n## {name}\n\n{result}");
            }
        }
        clip(&out, 6000)
    }
}

/// The inputs of a new job. One that enters in the middle has `text` for all that it lacks.
fn given(p: &Value, from: usize, o: &Start) -> Result<BTreeMap<String, String>, String> {
    let names: Vec<&str> = pipeline::inputs(p).iter().map(|(name, _)| *name).collect();
    let mut out = BTreeMap::new();
    for (name, value) in &o.set {
        if !names.contains(name) {
            let names = names.join(", ");
            return Err(format!("there is no input {name}; it has {names}"));
        }
        if out.insert(name.to_string(), value.to_string()).is_some() {
            return Err(format!("{name} is given twice"));
        }
    }
    if from == 0 {
        if !o.text.is_empty() && out.insert(names[0].into(), o.text.into()).is_some() {
            return Err(format!("{} is given twice", names[0]));
        }
        let is_missing = |n: &&str| out.get(*n).is_none_or(|v| v.trim().is_empty());
        let missing: Vec<&str> = names.iter().copied().filter(is_missing).collect();
        if !missing.is_empty() {
            return Err(format!("it needs {}", missing.join(", ")));
        }
        return Ok(out);
    }
    let steps = list(p, "steps");
    let mut made = vec![];
    for s in &steps[from..] {
        for n in pipeline::needs(s) {
            if !made.contains(&n) && !out.contains_key(n) {
                out.insert(n.into(), o.text.into());
            }
        }
        made.push(text(s, "gives"));
    }
    Ok(out)
}

/// What the file has that the engine does not do yet. It is refused, as leaving it out would give the job another meaning.
fn not_yet(p: &Value, file: &Path) -> Option<String> {
    for s in list(p, "steps") {
        if s["kind"] != "check" && s["kind"] != "pipeline" {
            return Some(format!("steps of the kind {}", text(s, "kind")));
        }
        if let Some(way) = ["next", "back"].iter().find(|w| has(s, w)) {
            return Some(format!("steps with `{way}`"));
        }
        if has(s, "else") && s["else"] != pipeline::END {
            return Some("steps with an `else` that is not `end`".into());
        }
        if s["kind"] == "pipeline" {
            let file = called(file, s);
            // Whether it can be read at all, the check of the caller has said.
            let what = json::read(&file).ok().and_then(|p| not_yet(&p, &file));
            if what.is_some() {
                return what;
            }
        }
    }
    let field = has(p, "on").then_some("on");
    let field = field.or((p["single"] == true).then_some("single"));
    field.map(|f| format!("a pipeline with `{f}`"))
}

/// The name of the pipeline and four characters that no job of it has.
fn new_id(pipeline: &str) -> String {
    loop {
        let random = RandomState::new().build_hasher().finish() as u16;
        let id = format!("{pipeline}-{random:04x}");
        if !folders::job_file(&id).exists() {
            return id;
        }
    }
}

/// A command for the service. It waits in the inbox, also while the service is down.
fn send(command: &Value) -> Result<(), String> {
    let time = (now() * 1e6) as u64;
    let name = format!("{time}-{}.json", std::process::id());
    json::write(&folders::home().join("inbox").join(name), command)
}

/// Refuses what is about a job: there is none with this id, or the engine cannot do it yet.
pub fn refuse(id: &str, what: &str) -> String {
    if json::fits(id, "[a-z0-9-]+") && folders::job_file(id).exists() {
        format!("this version cannot {what} yet")
    } else {
        format!("there is no job {id}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_keeps_its_ends() {
        assert_eq!(clip("äöü", 3), "äöü");
        assert_eq!(clip("äbcdü", 4), "äb\n\n[...]\n\ndü");
    }

    #[test]
    fn in_the_middle_the_text_stands_for_what_is_missing() {
        let step =
            |needs: &str, gives: &str| json!({"kind": "check", "needs": [needs], "gives": gives});
        let steps = [
            step("a", "x"),
            step("x", "y"),
            step("y", "z"),
            step("b", "w"),
        ];
        let p = json!({"inputs": {"a": "A", "b": "B"}, "steps": steps});
        let o = Start {
            set: vec![("b", "2")],
            text: "it",
            ..Start::default()
        };
        let out = given(&p, 1, &o).unwrap();
        assert_eq!(json!(out), json!({"b": "2", "x": "it"}));
        assert_eq!(
            json!(given(&p, 0, &o).unwrap()),
            json!({"a": "it", "b": "2"})
        );
    }
}
