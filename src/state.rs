//! What others see of the jobs: `state.json`, and the commands that only read.

use crate::command::{last_line, read_ends};
use crate::job::{self, Job, Status, now};
use crate::json::{self, list, text};
use crate::service::{Control, Running};
use crate::settings::Settings;
use crate::{card, draw, folders, pipeline, tab};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

const DAY: f64 = 86_400.0;

/// All jobs on the disk, by id. One that cannot be read hides no other.
pub fn jobs() -> BTreeMap<String, Job> {
    jobs_and_unread().0
}

/// The same, and the files that cannot be read, each with the reason.
pub fn jobs_and_unread() -> (BTreeMap<String, Job>, Vec<(PathBuf, String)>) {
    let (mut jobs, mut unread) = (BTreeMap::new(), vec![]);
    for file in folders::files(&folders::home().join("jobs")) {
        match json::read(&file).and_then(job::from_file) {
            Ok(job) => _ = jobs.insert(job.id.clone(), job),
            Err(why) => {
                eprintln!("{}: {why}", file.display());
                unread.push((file, why));
            }
        }
    }
    (jobs, unread)
}

/// Keeps the jobs that are in the state: all that are not over or that the service still has to do something for, and those that
/// ended in the last day. A job that the user started and all that it called stay and go together, as they need each other.
pub fn retain_shown(jobs: &mut BTreeMap<String, Job>) {
    let open = jobs.values().filter(|j| !j.is_through());
    let open: Vec<&str> = open.map(|j| j.root.as_str()).collect();
    let is_old = |j: &&Job| now() - j.since >= DAY && !open.contains(&j.id.as_str());
    let roots = jobs.values().filter(|j| j.id == j.root);
    let old: Vec<String> = roots.filter(is_old).map(|j| j.id.clone()).collect();
    jobs.retain(|_, job| !old.contains(&job.root));
}

/// `state.json` without its time.
pub fn view(
    jobs: &BTreeMap<String, Job>,
    running: &HashMap<String, Running>,
    feed: &[Value],
    settings: &Settings,
    control: &Control,
    timetable: &[Value],
) -> Value {
    let mut newest: Vec<&Job> = jobs.values().collect();
    newest.sort_by(|a, b| b.created.total_cmp(&a.created));
    let mut waiting: Vec<&Job> = jobs.values().filter(|j| j.card.is_some()).collect();
    waiting.sort_by(|a, b| a.since.total_cmp(&b.since));
    let rows: Vec<Value> = newest
        .iter()
        .map(|j| row(j, jobs, running, control))
        .collect();
    let cards = waiting.into_iter().filter_map(|j| card(j, jobs));
    let cards: Vec<Value> = cards.collect();
    json!({
        "interface": 1, "stopped": control.stopped, "until": control.until, "maxParallel": settings.max_parallel,
        "jobs": rows, "cards": cards, "feed": &feed[..feed.len().min(60)], "timetable": timetable,
    })
}

fn card(job: &Job, jobs: &BTreeMap<String, Job>) -> Option<Value> {
    let mut card = job.card.clone()?;
    let said = card.as_object_mut()?.remove("said");
    // One that an older service has made has its whole text already.
    if let Some(said) = said {
        let said = (text(&said, "title"), text(&said, "text"));
        card["brief"] = card::brief(jobs, job, list(&card, "options"), said).into();
    }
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
        ("terminal", json!(terminal(job))),
        ("work", json!(work)),
    ] {
        card[key] = value;
    }
    Some(card)
}

/// The tab that a card opens: of its own step, of the one it can go back to, or of the last agent before it.
fn terminal(job: &Job) -> Option<&str> {
    let step = &job.steps[job.at];
    let before = job.steps[..job.at].iter().rev().map(|s| text(s, "id"));
    let mut order = [text(step, "id"), text(&step["back"], "to")]
        .into_iter()
        .chain(before);
    let tab = order.find_map(|id| job.tabs.get(id))?;
    Some(&tab.address)
}

/// A job as others see it.
fn row(
    job: &Job,
    jobs: &BTreeMap<String, Job>,
    running: &HashMap<String, Running>,
    control: &Control,
) -> Value {
    let child = job.open_child(jobs);
    // A job that has called another one shows what is going on there.
    let mut deepest = job;
    while let Some(child) = deepest.open_child(jobs) {
        deepest = child;
    }
    let copy_of = deepest.waits_for_copy_of(jobs);
    let status = match deepest.status {
        Status::Calling if copy_of.is_some() => Status::Queued,
        Status::Calling => Status::Working, // the called one is about to begin, or has just ended
        Status::InLine => Status::Queued,
        status => status,
    };
    let run = running.get(&deepest.id);
    let at = deepest.steps.get(deepest.at); // none when it is done
    let title = at.map_or("", |s| text(s, "title"));
    let mut note: String = match status {
        _ if job.is_clearing => "clears up its copy of the project".into(),
        Status::Queued if control.stopped => "stopped by you".into(),
        Status::Queued if now() < control.until => "waits for the limit".into(),
        Status::Queued | Status::InLine => match deepest.is_after(jobs) {
            Some(other) if deepest.status == Status::InLine => {
                format!("waits for {}, in use by {}", deepest.pipeline, other.title)
            }
            _ => match copy_of {
                Some(other) => format!("waits until the copy of {} is cleared up", other.title),
                None => "waits for a free place".into(),
            },
        },
        Status::Working | Status::Calling => run
            .and_then(|r| doing(deepest, r))
            .unwrap_or(format!("{title} has started")),
        Status::Waiting => text(&json!(deepest.card), "ask").into(),
        Status::Done => match &job.refused {
            None => "finished".into(),
            Some(r) if r.by_user => "finished: you said no".into(),
            Some(_) => "finished: it failed".into(),
        },
        Status::Cancelled => "cancelled".into(),
    };
    let shown = if control.stopped && status == Status::Queued {
        json!("stopped")
    } else if job.is_clearing {
        json!(Status::Working)
    } else {
        json!(status)
    };
    if child.is_some() {
        note = format!("{} · {note}", deepest.pipeline);
    }
    let is_passed = |i: usize| job.passed.contains_key(text(&job.steps[i], "id"));
    let state = |i: usize| match status {
        _ if job.has_failed(&job.steps[i]) => "failed",
        _ if is_passed(i) => "done",
        Status::Queued if i == job.at => "next",
        Status::Waiting if i == job.at => "wait",
        Status::Working | Status::Calling if i == job.at => "run",
        Status::Cancelled if i == job.at => "cancelled",
        _ if i < job.from => "skipped",
        _ if job.unreached.contains(text(&job.steps[i], "id")) => "back",
        _ => "",
    };
    let spent = |i: usize| {
        let runs = job.runs.iter().filter(|r| job.steps[i]["id"] == r.step);
        let mut spent: f64 = runs.map(|r| r.end - r.start).sum();
        spent += job.waits.get(text(&job.steps[i], "id")).unwrap_or(&0.0);
        if i == job.at {
            spent += match child {
                Some(child) if child.status == Status::InLine => 0.0,
                Some(child) => now() - child.start(),
                None if job.is_running() => now() - job.begun,
                None if job.card.is_some() => now() - job.since,
                None => 0.0,
            };
        }
        rounded(spent, 5)
    };
    let end = if job.is_over() { job.since } else { now() };
    let title_of = |id: &str| {
        let step = job.steps.iter().find(|s| s["id"] == id);
        step.map_or("", |s| text(s, "title"))
    };
    let results: Vec<Value> = job.runs[job.runs.len().saturating_sub(12)..]
        .iter()
        .map(|r| json!({"step": title_of(&r.step), "outcome": r.outcome, "text": r.summary}))
        .collect();
    let all = 0..job.steps.len();
    // The tabs are closed when the job is over that the user started.
    let has_tabs = jobs.get(&job.root).is_some_and(|root| !root.is_over());
    let address = |s: &Value| job.tabs.get(text(s, "id")).map(|t| t.address.as_str());
    let terms: Vec<_> = job
        .steps
        .iter()
        .map(|s| address(s).filter(|_| has_tabs))
        .collect();
    let at = if job.status == Status::Done {
        job.steps.len() - usize::from(job.is_clearing)
    } else {
        job.at
    };
    json!({
        "id": job.id, "project": job.project, "file": job.file, "pipeline": job.pipeline, "title": job.title,
        "status": shown, "note": note, "since": job.since,
        "steps": job.steps.iter().map(|s| text(s, "title")).collect::<Vec<_>>(),
        "at": at, "from": job.from,
        "states": all.clone().map(state).collect::<Vec<_>>(),
        "passed": job.passed,
        "line": line(job),
        "graph": draw::graph(&job.steps),
        "tries": job.sent_back(), "loop": job.last_return, "plan": job.plan, "files": job.top(jobs).files,
        "parent": job.parent, "child": child.map(|c| &c.id), "children": job.children,
        "space": tab::space(job), "terms": terms,
        "spent": all.map(spent).collect::<Vec<_>>(),
        "total": rounded(end - job.created, 10), "waited": rounded(job.waited(jobs), 10),
        "results": results,
    })
}

/// The job as one row: indexes of the steps it went through and will surely go through. What a route has not decided is a text.
fn line(job: &Job) -> Vec<Value> {
    let steps = &job.steps;
    // One that was started in the middle may have gone back to before that.
    let been = |i: &usize| *i < job.from || job.passed.contains_key(text(&steps[*i], "id"));
    let been = (0..steps.len()).filter(been);
    if job.is_over() {
        let mut out: Vec<usize> = been.collect();
        if job.at < steps.len() && !out.contains(&job.at) {
            out.push(job.at); // where it was cancelled, or got its last no
            out.sort_unstable();
        }
        return out.into_iter().map(|i| json!(i)).collect();
    }
    let mut out: Vec<Value> = been.filter(|i| *i < job.at).map(|i| json!(i)).collect();
    let ahead = pipeline::certain(steps, job.at);
    for i in &ahead {
        out.push(json!(i));
        if steps[*i]["kind"] != "route" {
            continue;
        }
        let mut open: Vec<&str> = vec![];
        for (_, to) in pipeline::ways(steps, *i) {
            let to = steps.iter().position(|s| s["id"] == to);
            if let Some(to) = to.filter(|to| !ahead.contains(to)) {
                let title = text(&steps[to], "title");
                if !open.contains(&title) {
                    open.push(title);
                }
            }
        }
        if !open.is_empty() {
            out.push(json!(open.join(" / ")));
        }
    }
    out
}

/// What goes on in a step that runs: where the agent is in its checklist, its last words, or what the command printed last.
pub fn doing(job: &Job, run: &Running) -> Option<String> {
    if !job.is_by_agent() {
        return last_line(&read_ends(&run.log, 0).ok()?);
    }
    let now = job.plan.iter().position(|(mark, _)| mark == ">");
    let item = now.map(|i| format!("{} · {} of {}", job.plan[i].1, i + 1, job.plan.len()));
    item.or(Some(run.said.clone()).filter(|said| !said.is_empty()))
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
    // Others see a job as over when it is cleared up. Its last commands may still run then, so this is not `is_through`.
    let mut roots: Vec<&str> = newest
        .iter()
        .filter(|j| j.id == j.root && j.is_over() && !j.is_clearing)
        .map(|j| j.id.as_str())
        .collect();
    let more = roots.len() > limit;
    roots.truncate(limit);
    newest.retain(|j| roots.contains(&j.root.as_str()));
    let rows = newest
        .iter()
        .map(|j| row(j, &jobs, &HashMap::new(), &Control::default()));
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
    if state["stopped"] == true {
        out.push("You have stopped all work. It goes on with `pipeflows continue`.".into());
    }
    for j in list(&state, "jobs") {
        let [id, status, project, title, note] =
            ["id", "status", "project", "title", "note"].map(|k| text(j, k));
        out.push(format!("{id:<16} {status:<9} {project} · {title} · {note}"));
    }
    Ok(out.join("\n"))
}
