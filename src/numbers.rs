//! `pipeflows numbers`: what the steps of a pipeline take, from its jobs. Prices are not read yet, so they are not known.

use crate::job::{Job, Status, now};
use crate::json::{list, text};
use crate::{folders, inbox, pipeline, state};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::path::Path;

/// What the command line asks for.
pub struct Asked<'a> {
    pub file: &'a Path,
    pub last: usize,
    pub job: Option<&'a str>,
}

/// The average of the last finished jobs of a pipeline, or one job alone.
pub fn numbers(asked: &Asked) -> Result<String, String> {
    let file = folders::whole(asked.file)?;
    let all = state::jobs();
    let (jobs, steps) = if let Some(id) = asked.job {
        let job = inbox::the_job(id)?;
        let steps = job.steps.clone();
        (vec![job], steps)
    } else {
        let p = pipeline::read(&file).map_err(|bad| bad[0].clone())?;
        let path = file.display().to_string();
        let mut jobs: Vec<Job> = all.values().cloned().collect();
        jobs.retain(|j| j.file == path && j.status == Status::Done);
        jobs.sort_by(|a, b| b.created.total_cmp(&a.created));
        jobs.truncate(asked.last);
        (jobs, list(&p, "steps").to_vec())
    };
    let steps: Vec<Value> = steps.iter().map(|s| step(s, &jobs)).collect();
    let end = |j: &Job| if j.is_over() { j.since } else { now() };
    let out = json!({
        "jobs": jobs.len(), "seconds": mean(jobs.iter().map(|j| end(j) - j.created)),
        "waited": mean(jobs.iter().map(|j| j.waited(&all))),
        "usd": null, "priced": 0, "steps": steps,
    });
    Ok(out.to_string())
}

fn step(step: &Value, jobs: &[Job]) -> Value {
    let id = text(step, "id");
    let came = |j: &&Job| j.waits.contains_key(id) || j.runs.iter().any(|r| r.step == id);
    let came: Vec<&Job> = jobs.iter().filter(came).collect();
    // What it has waited for the user is counted apart.
    let seconds = |j: &&Job| -> f64 {
        let runs = j.runs.iter().filter(|r| r.step == id);
        runs.map(|r| r.end - r.start - r.waited).sum()
    };
    let mut whys = vec![];
    for job in jobs {
        for back in job.returns.iter().filter(|b| b["from"] == id) {
            whys.push(json!({"why": back["why"], "title": job.title, "at": back["at"]}));
        }
    }
    whys.sort_by(|a, b| {
        b["at"]
            .as_f64()
            .partial_cmp(&a["at"].as_f64())
            .unwrap_or(Ordering::Equal)
    });
    json!({
        "id": id, "title": step["title"], "kind": step["kind"], "ran": came.len(),
        "seconds": mean(came.iter().map(seconds)), "waited": mean(came.iter().map(|j| j.waited_at(id))),
        "usd": null, "share": 0, "written": null, "models": [],
        "back": whys.len(), "whys": whys[..whys.len().min(3)],
    })
}

/// None without a value.
fn mean(values: impl ExactSizeIterator<Item = f64>) -> Option<f64> {
    let count = values.len();
    (count > 0).then(|| values.sum::<f64>() / count as f64)
}
