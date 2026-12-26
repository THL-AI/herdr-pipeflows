//! `pipeflows numbers`: what the steps of a pipeline take, from its jobs, and what their agents cost.

use crate::job::{Job, Status, now};
use crate::json::{list, text};
use crate::prices::{self, Prices};
use crate::{folders, inbox, pipeline, state};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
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
    let roots: BTreeSet<&str> = jobs.iter().map(|j| j.root.as_str()).collect();
    let prices = roots.into_iter().flat_map(|root| prices::of(root, &all));
    let all = All {
        prices: prices.collect(),
        jobs: all,
    };
    let totals: Vec<Option<f64>> = jobs.iter().map(|j| all.price(&j.id)).collect();
    let mut steps: Vec<Value> = steps.iter().map(|s| step(s, &jobs, &all)).collect();
    let whole: f64 = steps.iter().filter_map(|s| s["usd"].as_f64()).sum();
    for step in &mut steps {
        let usd = step["usd"].as_f64().filter(|_| whole > 0.0);
        step["share"] = json!(usd.map_or(0.0, |usd| usd / whole));
    }
    let end = |j: &Job| if j.is_over() { j.since } else { now() };
    let out = json!({
        "jobs": jobs.len(), "seconds": mean(jobs.iter().map(|j| end(j) - j.created)),
        "waited": mean(jobs.iter().map(|j| j.waited(&all.jobs))),
        "usd": mean(totals.iter().flatten().copied()), "priced": totals.iter().flatten().count(), "steps": steps,
    });
    Ok(out.to_string())
}

/// All jobs on the disk, and the prices of those that are asked for and of what they called.
struct All {
    jobs: BTreeMap<String, Job>,
    prices: Prices,
}

impl All {
    /// The price of a job with all that it called. None: not known.
    fn price(&self, job: &str) -> Option<f64> {
        let steps = self.prices.get(job).into_iter().flat_map(BTreeMap::values);
        let called = self.jobs.values().filter(|j| is_child(j, job));
        sum(steps
            .map(|c| c.usd)
            .chain(called.map(|j| self.price(&j.id))))
    }

    /// The price of one step of a job, with all that it called.
    fn price_of_step(&self, job: &str, step: &str) -> Option<f64> {
        let own = self.prices.get(job).and_then(|steps| steps.get(step));
        // A step may have called several, one each time that the job came to it. Their ids end with the ticket.
        let before = format!("{job}-{step}-");
        let is_of_step = |j: &&Job| {
            let ticket = j.id.strip_prefix(&before);
            is_child(j, job) && ticket.is_some_and(|t| t.parse::<u64>().is_ok())
        };
        let called = self.jobs.values().filter(is_of_step);
        sum(own
            .into_iter()
            .map(|c| c.usd)
            .chain(called.map(|j| self.price(&j.id))))
    }
}

fn is_child(job: &Job, of: &str) -> bool {
    job.parent.as_deref() == Some(of)
}

fn step(step: &Value, jobs: &[Job], all: &All) -> Value {
    let id = text(step, "id");
    let came = |j: &&Job| j.waits.contains_key(id) || j.runs.iter().any(|r| r.step == id);
    let came: Vec<&Job> = jobs.iter().filter(came).collect();
    // What it has waited for the user is counted apart.
    let seconds = |j: &&Job| -> f64 {
        let runs = j.runs.iter().filter(|r| r.step == id);
        runs.map(|r| r.end - r.start - r.waited).sum()
    };
    let priced = jobs.iter().filter(|j| all.price(&j.id).is_some());
    let usd: Vec<Option<f64>> = priced.map(|j| all.price_of_step(&j.id, id)).collect();
    // A job that did not come here has paid nothing for it. So the steps add up to the price of the whole.
    let is_known = usd.iter().any(Option::is_some);
    let usd = mean(usd.iter().map(|usd| usd.unwrap_or(0.0))).filter(|_| is_known);
    let costs = jobs.iter().filter_map(|j| all.prices.get(&j.id)?.get(id));
    let models: BTreeSet<&String> = costs.clone().flat_map(|c| &c.models).collect();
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
        "usd": usd, "share": 0, "written": mean(costs.map(|c| c.written as f64)), "models": models,
        "back": whys.len(), "whys": whys[..whys.len().min(3)],
    })
}

/// None without a value.
fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let values: Vec<f64> = values.collect();
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

/// The sum of those that are known. None: none is.
fn sum(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    values
        .flatten()
        .fold(None, |sum, x| Some(sum.unwrap_or(0.0) + x))
}
