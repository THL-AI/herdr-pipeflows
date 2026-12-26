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

/// Whether a job is in the state: it is not over, or it ended in the last day.
pub fn is_shown(job: &Job) -> bool {
    job.status != Status::Done || now() - job.since < DAY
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
    let rows: Vec<Value> = newest.iter().map(|j| row(j, running.get(&j.id))).collect();
    let cards: Vec<Value> = waiting.into_iter().filter_map(card).collect();
    json!({
        "interface": 1, "stopped": false, "until": 0, "maxParallel": settings.max_parallel,
        "jobs": rows, "cards": cards, "feed": &feed[..feed.len().min(60)], "timetable": [],
    })
}

fn card(job: &Job) -> Option<Value> {
    let mut card = job.card.clone()?;
    for (key, value) in [
        ("job", json!(job.id)),
        ("root", json!(job.id)),
        ("project", json!(job.project)),
        ("title", json!(job.title)),
        ("step", job.steps[job.at]["title"].clone()),
        ("since", json!(job.since)),
        ("terminal", Value::Null),
        ("work", json!("")),
    ] {
        card[key] = value;
    }
    Some(card)
}

/// A job as others see it. `run` is its step that runs now.
fn row(job: &Job, run: Option<&Running>) -> Value {
    let at = job.steps.get(job.at); // none when it is done
    let title = at.map_or("", |s| text(s, "title"));
    let waited = match job.status {
        Status::Waiting => now() - job.since,
        _ => 0.0,
    };
    let note = match job.status {
        Status::Queued => "waits for a free place".into(),
        Status::Working => run
            .and_then(|r| last_line(&read_ends(&r.log).ok()?))
            .unwrap_or(format!("{title} has started")),
        Status::Waiting => text(&json!(job.card), "ask").into(),
        Status::Done => "finished".into(),
    };
    let state = |i: usize| match job.status {
        _ if i < job.from => "skipped",
        _ if i < job.at => "done",
        _ if i > job.at => "",
        Status::Queued => "next",
        Status::Waiting => "wait",
        Status::Working | Status::Done => "run",
    };
    let spent = |i: usize| {
        let runs = job.runs.iter().filter(|r| job.steps[i]["id"] == r.step);
        let mut spent: f64 = runs.map(|r| r.end - r.start).sum();
        if i == job.at {
            spent += waited + run.map_or(0.0, |r| now() - r.start);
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
    json!({
        "id": job.id, "project": job.project, "file": job.file, "pipeline": job.pipeline, "title": job.title,
        "status": job.status, "note": note, "since": job.since,
        "steps": job.steps.iter().map(|s| text(s, "title")).collect::<Vec<_>>(),
        "at": job.at, "from": job.from,
        "states": all.clone().map(state).collect::<Vec<_>>(),
        "passed": job.passed,
        "line": all.clone().collect::<Vec<_>>(), // commands one after the other know no other way
        "graph": draw::graph(&job.steps),
        "tries": {}, "loop": null, "plan": [], "files": "",
        "parent": null, "child": null, "children": {},
        "space": format!("pl-{}", job.id), "terms": vec![Value::Null; job.steps.len()],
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
    let mut jobs: Vec<Job> = jobs().into_values().collect();
    jobs.retain(|j| j.project == project && j.status == Status::Done);
    jobs.sort_by(|a, b| b.created.total_cmp(&a.created));
    let rows: Vec<Value> = jobs.iter().take(limit).map(|j| row(j, None)).collect();
    Ok(json!({"jobs": rows, "more": jobs.len() > limit}).to_string())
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
