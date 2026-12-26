//! What others see of the jobs: `state.json`, and the commands that only read.

use crate::command::{last_line, read_ends};
use crate::job::{Job, Status, now};
use crate::json::{self, list, text};
use crate::service::{Running, Settings};
use crate::{draw, folders, pipeline};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const DAY: f64 = 86_400.0;

/// All jobs on the disk, by id. One that cannot be read hides no other.
pub fn jobs() -> BTreeMap<String, Job> {
    let mut out = BTreeMap::new();
    for file in folders::files(&folders::home().join("jobs")) {
        let job = json::read(&file)
            .and_then(|j| serde_json::from_value::<Job>(j).map_err(|e| e.to_string()));
        match job {
            Ok(job) => _ = out.insert(job.id.clone(), job),
            Err(e) => eprintln!("{}: {e}", file.display()),
        }
    }
    out
}

/// Keeps the jobs that are in the state: all that are not over, and those that ended in the last day.
/// Called ones stay as long as the job that the user started, which may still need them.
pub fn retain_shown(jobs: &mut BTreeMap<String, Job>) {
    let is_old = |j: &Job| j.status == Status::Done && now() - j.since >= DAY;
    let roots = jobs.values().filter(|j| j.id == j.root);
    let old: Vec<String> = roots.filter(|j| is_old(j)).map(|j| j.id.clone()).collect();
    jobs.retain(|_, job| !old.contains(&job.root));
}

/// `state.json` without its time.
pub fn view(
    jobs: &BTreeMap<String, Job>,
    running: &HashMap<String, Running>,
    feed: &[Value],
    settings: &Settings,
) -> Value {
    let mut newest: Vec<&Job> = jobs.values().collect();
    newest.sort_by(|a, b| b.created.total_cmp(&a.created));
    let mut waiting: Vec<&Job> = jobs.values().filter(|j| j.card.is_some()).collect();
    waiting.sort_by(|a, b| a.since.total_cmp(&b.since));
    let rows: Vec<Value> = newest.iter().map(|j| row(j, jobs, running)).collect();
    let cards: Vec<Value> = waiting.into_iter().filter_map(card).collect();
    json!({
        "interface": 1, "stopped": false, "until": 0, "maxParallel": settings.max_parallel,
        "jobs": rows, "cards": cards, "feed": &feed[..feed.len().min(60)], "timetable": [],
    })
}

fn card(job: &Job) -> Option<Value> {
    let mut card = job.card.clone()?;
    let work = folders::work(&job.root);
    let work = work.exists().then(|| work.display().to_string());
    let work = work.unwrap_or_default();
    for (key, value) in [
        ("job", json!(job.id)),
        ("root", json!(job.root)),
        ("project", json!(job.project)),
        ("title", json!(job.title)),
        ("step", job.steps[job.at]["title"].clone()),
        ("since", json!(job.since)),
        ("terminal", Value::Null),
        ("work", json!(work)),
    ] {
        card[key] = value;
    }
    Some(card)
}

/// A job as others see it.
fn row(job: &Job, jobs: &BTreeMap<String, Job>, running: &HashMap<String, Running>) -> Value {
    let child = job.child(jobs).filter(|c| c.status != Status::Done);
    // A job that has called another one shows what is going on there.
    let mut deepest = job;
    while let Some(child) = deepest.child(jobs).filter(|c| c.status != Status::Done) {
        deepest = child;
    }
    let status = match deepest.status {
        Status::Calling => Status::Working, // the called one is about to begin, or has just ended
        status => status,
    };
    let run = running.get(&deepest.id);
    let at = deepest.steps.get(deepest.at); // none when it is done
    let title = at.map_or("", |s| text(s, "title"));
    let waited = match status {
        Status::Waiting => now() - deepest.since,
        _ => 0.0,
    };
    let mut note: String = match status {
        Status::Queued => "waits for a free place".into(),
        Status::Working | Status::Calling => run
            .and_then(|r| last_line(&read_ends(&r.log, 0).ok()?))
            .unwrap_or(format!("{title} has started")),
        Status::Waiting => text(&json!(deepest.card), "ask").into(),
        Status::Done => "finished".into(),
    };
    if child.is_some() {
        note = format!("{} · {note}", deepest.pipeline);
    }
    let way = |i: usize| job.passed.get(text(&job.steps[i], "id"));
    let state = |i: usize| match status {
        _ if i < job.from => "skipped",
        _ if way(i).is_some_and(|w| w == "else") => "failed",
        _ if way(i).is_some() => "done",
        _ if i != job.at => "",
        Status::Queued => "next",
        Status::Waiting => "wait",
        Status::Working | Status::Calling | Status::Done => "run",
    };
    let spent = |i: usize| {
        let runs = job.runs.iter().filter(|r| job.steps[i]["id"] == r.step);
        let mut spent: f64 = runs.map(|r| r.end - r.start).sum();
        if i == job.at {
            spent += match child {
                Some(child) => now() - child.created,
                None => waited + run.map_or(0.0, |r| now() - r.start),
            };
        }
        rounded(spent, 5)
    };
    let end = match job.status {
        Status::Done => job.since,
        _ => now(),
    };
    let title_of = |id: &str| {
        let step = job.steps.iter().find(|s| s["id"] == id);
        step.map_or("", |s| text(s, "title"))
    };
    let results: Vec<Value> = job.runs[job.runs.len().saturating_sub(12)..]
        .iter()
        .map(|r| json!({"step": title_of(&r.step), "outcome": r.outcome, "text": r.summary}))
        .collect();
    let all = 0..job.steps.len();
    // Only a failure leaves steps out, and nobody knows of one before it comes.
    let goes = |i: usize| job.status != Status::Done || i < job.from || way(i).is_some();
    json!({
        "id": job.id, "project": job.project, "file": job.file, "pipeline": job.pipeline, "title": job.title,
        "status": status, "note": note, "since": job.since,
        "steps": job.steps.iter().map(|s| text(s, "title")).collect::<Vec<_>>(),
        "at": job.at, "from": job.from,
        "states": all.clone().map(state).collect::<Vec<_>>(),
        "passed": job.passed,
        "line": all.clone().filter(|i| goes(*i)).collect::<Vec<_>>(),
        "graph": draw::graph(&job.steps),
        "tries": {}, "loop": null, "plan": [], "files": "",
        "parent": job.parent, "child": child.map(|c| &c.id), "children": job.children,
        "space": format!("pl-{}", job.root), "terms": vec![Value::Null; job.steps.len()],
        "spent": all.map(spent).collect::<Vec<_>>(),
        "total": rounded(end - job.created, 10), "waited": rounded(waited, 10),
        "results": results,
    })
}

/// Spans are rounded, or the state would be another one every second.
fn rounded(seconds: f64, to: i64) -> i64 {
    (seconds / to as f64).round() as i64 * to
}

/// `pipeflows past`: read from the disk, beside the service.
pub fn past(project: &str, limit: usize) -> Result<String, String> {
    let jobs = jobs();
    let mut newest: Vec<&Job> = jobs.values().filter(|j| j.project == project).collect();
    newest.sort_by(|a, b| b.created.total_cmp(&a.created));
    let mut roots: Vec<&str> = newest
        .iter()
        .filter(|j| j.id == j.root && j.status == Status::Done)
        .map(|j| j.id.as_str())
        .collect();
    let more = roots.len() > limit;
    roots.truncate(limit);
    newest.retain(|j| roots.contains(&j.root.as_str()));
    let rows = newest.iter().map(|j| row(j, &jobs, &HashMap::new()));
    Ok(json!({"jobs": rows.collect::<Vec<_>>(), "more": more}).to_string())
}

/// `pipeflows status`, for people.
pub fn status() -> Result<String, String> {
    let state = json::read_or(&folders::home().join("state.json"), Value::Null)?;
    let Some(time) = state["time"].as_f64() else {
        return Err("The service has not run yet.".into());
    };
    let ago = now() - time;
    let runs = if ago > 60.0 { "does not run" } else { "runs" };
    let mut out = vec![format!(
        "The service {runs}. Its last sign of life was {ago:.0} s ago."
    )];
    for j in list(&state, "jobs") {
        let [id, status, project, title, note] =
            ["id", "status", "project", "title", "note"].map(|k| text(j, k));
        out.push(format!("{id:<16} {status:<9} {project} · {title} · {note}"));
    }
    Ok(out.join("\n"))
}

/// `pipeflows numbers --json`, as long as there is nothing to count.
pub fn numbers(file: &Path) -> Result<String, String> {
    let file = folders::whole(file)?;
    let p = pipeline::read(&file).map_err(|bad| bad[0].clone())?;
    let path = file.display().to_string();
    if jobs()
        .values()
        .any(|j| j.file == path && j.status == Status::Done)
    {
        return Err("this version cannot count the numbers of finished jobs yet".into());
    }
    let step = |s: &Value| {
        json!({
            "id": s["id"], "title": s["title"], "kind": s["kind"], "ran": 0, "seconds": null, "waited": null, "usd": null,
            "share": 0, "written": null, "models": [], "back": 0, "whys": [],
        })
    };
    let steps: Vec<Value> = list(&p, "steps").iter().map(step).collect();
    let out = json!({"jobs": 0, "seconds": null, "waited": null, "usd": null, "priced": 0, "steps": steps});
    Ok(out.to_string())
}
