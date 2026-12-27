//! What the agents of the jobs have cost: what Claude Code and OpenCode write down about themselves. It is the price at API rates;
//! whoever has a subscription does not pay it, but it shows where the limits go.

use crate::agent;
use crate::folders;
use crate::job::{Job, now};
use crate::json::{self, text};
use crate::pipeline;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Id of a job -> id of a step -> what its agents have cost. Steps without a known conversation are not there.
pub type Prices = BTreeMap<String, BTreeMap<String, Cost>>;

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Cost {
    /// None: not known.
    pub usd: Option<f64>,
    /// Tokens, with those of its thoughts.
    pub written: u64,
    pub models: BTreeSet<String>,
}

/// One conversation with an agent. All of it belongs to one step, as each step has a tab of its own.
struct Conversation {
    /// As claude knows it; "" for any other agent.
    session: String,
    /// When it began.
    at: f64,
    cost: Cost,
}

/// An agent at work: a run of a step, over or not.
struct Turn<'a> {
    start: f64,
    job: &'a str,
    step: &'a str,
    session: &'a str,
}

/// The prices of a job that the user started and of all that it called.
pub fn of(root: &str, jobs: &BTreeMap<String, Job>) -> Prices {
    let kept = json::read(&file(root)).ok();
    let kept = kept.and_then(|p| serde_json::from_value(p).ok());
    kept.unwrap_or_else(|| read(root, jobs).0)
}

/// Keeps the prices of all jobs that are over, as agents delete their old conversations.
pub fn keep() {
    let mut ids = vec![];
    for job in folders::files(&folders::home().join("jobs")) {
        let id = job.file_stem().unwrap_or_default().display().to_string();
        if !file(&id).exists() {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return;
    }
    let jobs = crate::state::jobs();
    for id in ids {
        let Some(job) = jobs.get(&id).filter(|j| j.id == j.root && j.is_over()) else {
            continue;
        };
        let ago = now() - job.since;
        // Claude writes its price when it ends, a moment after the job.
        if ago < 20.0 {
            continue;
        }
        let (prices, is_whole) = read(&id, &jobs);
        // OpenCode's database may be busy. If it cannot be read for a day, the prices of the others are kept without it.
        if !is_whole && ago < 86_400.0 {
            continue;
        }
        if let Err(why) = json::write(&file(&id), &json!(prices)) {
            eprintln!("{why}");
        }
    }
}

fn file(root: &str) -> PathBuf {
    folders::home().join("prices").join(format!("{root}.json"))
}

/// Asks the agents. False: OpenCode's part is missing, because its database cannot be read.
fn read(root: &str, jobs: &BTreeMap<String, Job>) -> (Prices, bool) {
    let mut turns = vec![];
    for job in jobs.values().filter(|j| j.root == root) {
        turns.extend(turns_of(job));
    }
    turns.sort_by(|a, b| a.start.total_cmp(&b.start));
    // Agents see their folder without links. The copy itself is gone when the job is over.
    let home = folders::home();
    let work = home.canonicalize().unwrap_or(home).join("work").join(root);
    let mut talks = claude(&work);
    let others = opencode(&work);
    if let Err(why) = &others {
        eprintln!("the prices of OpenCode cannot be read: {why}");
    }
    let is_whole = others.is_ok();
    talks.extend(others.unwrap_or_default());

    let mut out = Prices::new();
    for talk in talks {
        let is_its = |t: &&Turn| !t.session.is_empty() && t.session == talk.session;
        // One that we did not begin ourselves, like after `/clear`, is of the agent that was started last.
        let turn = turns.iter().find(is_its);
        let Some(turn) = turn.or(turns.iter().rfind(|t| t.start <= talk.at)) else {
            continue;
        };
        let steps = out.entry(turn.job.into()).or_default();
        let cost = steps.entry(turn.step.into()).or_default();
        if let Some(usd) = talk.cost.usd {
            cost.usd = Some(cost.usd.unwrap_or(0.0) + usd);
        }
        cost.written += talk.cost.written;
        cost.models.extend(talk.cost.models);
    }
    (out, is_whole)
}

fn turns_of(job: &Job) -> Vec<Turn<'_>> {
    let mut out = vec![];
    for step in job.steps.iter().filter(|s| pipeline::is_by_agent(s)) {
        let id = text(step, "id");
        let turn = |start, session| Turn {
            start,
            job: &job.id,
            step: id,
            session,
        };
        let runs = job.runs.iter().filter(|r| r.step == id);
        out.extend(runs.map(|r| turn(r.start, r.session.as_str())));
        if job.is_running() && job.steps[job.at]["id"] == id {
            let session = job.tabs.get(id).map_or("", |t| &t.session);
            out.push(turn(job.begun, session));
        }
    }
    out
}

/// The conversations of Claude Code in a folder.
fn claude(work: &Path) -> Vec<Conversation> {
    let name = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    let name: String = work.to_string_lossy().chars().map(name).collect();
    let folder = agent::claude_projects().join(name);
    let mut out = vec![];
    for file in conversations(&folder) {
        let session = file.file_stem().unwrap_or_default().display().to_string();
        let mut files = below(&folder.join(&session).join("subagents"));
        files.insert(0, file);
        let mut usd = None;
        let mut models = BTreeSet::new();
        // Id of an answer -> its tokens. One answer is written in several lines with the same numbers.
        let mut written = HashMap::new();
        let mut began = String::new();
        for line in files.iter().flat_map(|f| lines(f)) {
            if line["type"] == "cost-state" {
                // Of the whole conversation until now, with its subagents.
                usd = line["totalCostUSD"].as_f64().or(usd);
            } else if line["type"] == "assistant" {
                let message = &line["message"];
                let tokens = message["usage"]["output_tokens"].as_u64();
                written.insert(text(message, "id").to_string(), tokens.unwrap_or(0));
                let model = text(message, "model");
                // Errors stand there as answers of the model `<synthetic>`.
                if !model.is_empty() && !model.starts_with('<') {
                    models.insert(model.into());
                }
                if began.is_empty() {
                    began = text(&line, "timestamp").into();
                }
            }
        }
        if let Some(at) = seconds(&began) {
            let written = written.values().sum();
            let cost = Cost {
                usd,
                written,
                models,
            };
            out.push(Conversation { session, at, cost });
        }
    }
    out
}

/// The files of conversations in a folder.
fn conversations(folder: &Path) -> Vec<PathBuf> {
    let mut files = entries(folder);
    files.retain(|f| f.extension().is_some_and(|e| e == "jsonl"));
    files
}

/// The same with those in all folders below: subagents may be sorted into more folders.
fn below(folder: &Path) -> Vec<PathBuf> {
    let mut files = conversations(folder);
    for inner in entries(folder).iter().filter(|f| f.is_dir()) {
        files.extend(below(inner));
    }
    files
}

fn entries(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| e.path()).collect()
}

/// The lines of a conversation that say something about its price.
fn lines(file: &Path) -> Vec<Value> {
    let text = fs::read(file).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let lines = text.lines();
    let lines = lines.filter(|l| l.contains("\"cost-state\"") || l.contains("\"usage\""));
    // The last line may be half written.
    lines.filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Seconds since 1970 of a time like 2026-12-27T01:02:03.456Z. SQLite can read it, so no calendar of our own is needed.
fn seconds(time: &str) -> Option<f64> {
    let db = Connection::open_in_memory().ok()?;
    db.query_row("select unixepoch(?1, 'subsec')", [time], |row| row.get(0))
        .ok()
}

/// The conversations of OpenCode in a folder. Each subagent has one of its own there, with its own price.
fn opencode(work: &Path) -> rusqlite::Result<Vec<Conversation>> {
    let data = std::env::var_os("XDG_DATA_HOME").map_or_else(
        || {
            std::env::home_dir()
                .unwrap_or_default()
                .join(".local/share")
        },
        PathBuf::from,
    );
    let file = data.join("opencode/opencode.db");
    if !file.exists() {
        return Ok(vec![]);
    }
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(2))?;
    let mut query = db.prepare(
        "select time_created / 1000.0, cost, tokens_output + tokens_reasoning, coalesce(model, '')
         from session_v2 where directory = ?1",
    )?;
    let rows = query.query_map([work.to_string_lossy()], |row| {
        let usd: f64 = row.get(1)?;
        let model: String = row.get(3)?;
        let model: Value = serde_json::from_str(&model).unwrap_or_default();
        let model = model["id"].as_str().map(String::from);
        Ok(Conversation {
            session: String::new(),
            at: row.get(0)?,
            cost: Cost {
                // It writes 0 when it does not know the price of a model.
                usd: Some(usd).filter(|usd| *usd > 0.0),
                written: row.get::<_, i64>(2)?.unsigned_abs(),
                models: model.into_iter().collect(),
            },
        })
    })?;
    rows.collect()
}
