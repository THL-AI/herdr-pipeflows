//! A job: what `start` makes, the service moves on, and `jobs/<id>.json` keeps.

use crate::json::{has, list, pairs, text, texts};
use crate::{folders, inbox, pipeline, tab, timers};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// It waits for the only place of its `single` pipeline. Nothing of it has run yet.
    InLine,
    Queued,
    Working,
    /// It has called another pipeline and waits for that. It takes no place.
    Calling,
    Waiting,
    Done,
    /// By the user.
    Cancelled,
}

/// Who has started a job.
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    #[default]
    User,
    Hook,
    /// It pulled the hook.
    Timer,
}

/// The steps are those of the file when the job was started, so a change of the file does not touch it. Only one of a timer
/// that is still in line is `renewed`.
/// A new field needs `#[serde(default)]`, here and in `Refusal`, `Run` and `Tab`: the files of the versions before do not have
/// it, and a job whose file cannot be read is lost to the user.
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
    /// What happens beside the work, see "On" in FORMAT.md.
    #[serde(default)]
    pub on: Vec<Value>,
    /// Which results a caller gets. None: that of the last step that was passed.
    pub gives: Vec<String>,
    /// The job that called it.
    pub parent: Option<String>,
    /// The job that the user started: itself, or the first of those that called.
    pub root: String,
    /// Who has started it, or the first of those that called it.
    #[serde(default)]
    pub by: By,
    /// A command or an agent of it has pulled a hook.
    #[serde(default)]
    pub has_pulled: bool,
    /// The job that the user started, when it or one that it called has pulled the hook that started this one.
    #[serde(default)]
    pub pulled_by: Option<String>,
    /// Id of a step -> id of the job that it called.
    pub children: BTreeMap<String, String>,
    pub status: Status,
    /// Index of the step where it is; the number of steps when it is done.
    pub at: usize,
    pub from: usize,
    /// The inputs, and what the steps gave: name -> text.
    pub results: BTreeMap<String, String>,
    /// Name of a result -> id of the step that gave it, as several may give the same. What came with the start has none.
    #[serde(default)]
    pub givers: BTreeMap<String, String>,
    /// What agents wrote for the user about the results that count now: name of the result -> text.
    pub briefs: BTreeMap<String, String>,
    /// The same about the result of the step where it is. It is kept when that result is, and goes when the step sends back.
    #[serde(default)]
    pub brief: String,
    /// What the whole job is about, in the words of an agent. Only the job that the user started has it.
    pub about: String,
    /// How much its copy of the project has changed, for people. Only the job that the user started has it.
    pub files: String,
    /// Id of a step that is over -> its way.
    pub passed: BTreeMap<String, String>,
    pub runs: Vec<Run>,
    /// The command of all agents that have none of their own.
    pub agent: String,
    /// Whether claude gets the MCP servers of the user.
    pub mcp: bool,
    /// Id of a step -> where its agent was last.
    pub tabs: BTreeMap<String, Tab>,
    /// `tab::LOG` or `tab::TRY` -> the address of the tab that the user has opened so.
    #[serde(default)]
    pub user_tabs: BTreeMap<String, String>,
    /// The number of the current run. An agent has to name it, so that one whose step is over can change nothing.
    pub ticket: u64,
    /// The checklist of the agent: each item with its mark.
    pub plan: Vec<(String, String)>,
    /// Why its step is done once more, and what the user has added. For the agent of the step.
    pub feedback: String,
    pub reply: String,
    /// The last run of its step broke off after the agent had got its work.
    pub interrupted: bool,
    /// Id of a step -> how often it has failed by itself since the last "no" or "try again" of the user.
    /// Only this is compared with `back.max`. How often it has sent back in all: `sent_back`.
    #[serde(default)]
    pub rounds: BTreeMap<String, u64>,
    /// Ids of the steps that have sent back and were not reached again yet.
    #[serde(default)]
    pub unreached: BTreeSet<String>,
    /// Each time that something was to go back: `from` and `to` (ids of steps), `why`, `at`, and whether that was `by_user`.
    /// `to` is null when it was once too often and the user was asked instead.
    pub returns: Vec<Value>,
    /// The last of these, as the state shows it.
    pub last_return: Option<Value>,
    /// Why it ends without doing its work. While it is not over: the user has cancelled it.
    pub refused: Option<Refusal>,
    /// When the current run began, and how long that has waited for the user.
    pub begun: f64,
    pub held: f64,
    /// Id of a step -> how long its cards have waited while nothing ran.
    pub waits: BTreeMap<String, f64>,
    /// How often its step has broken off in a row.
    pub errors: u32,
    /// How many cards it has had.
    pub cards: u64,
    pub card: Option<Value>,
    pub created: f64,
    /// When it left the line of its `single` pipeline and got the only place. None: it is still in line, or never was there.
    /// One that was cancelled in line has none either, see `never_began`.
    #[serde(default)]
    pub entered: Option<f64>,
    /// It was cancelled while it was still in line.
    #[serde(default)]
    pub never_began: bool,
    /// It is over, but not all of its last commands have run. Until then it keeps its place.
    #[serde(default)]
    pub is_leaving: bool,
    /// It is over, but its tabs, its TMPDIR and its copy of the project are not cleared up yet. Until then others see it as working,
    /// and it keeps its place.
    #[serde(default)]
    pub is_clearing: bool,
    pub since: f64,
}

/// Why a job has not done its work: the user has cancelled it or said no, or a step has failed. Its caller has to deal with that.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Refusal {
    pub why: String,
    /// The same in a few words.
    pub short: String,
    pub by_user: bool,
}

/// One run of a step that is over.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub step: String,
    pub outcome: Outcome,
    pub summary: String,
    pub start: f64,
    pub end: f64,
    /// How much of this it has waited for the user.
    pub waited: f64,
    /// The conversation of claude; "" when something else did the step.
    pub session: String,
}

/// Where the agent of a step is, or was.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// Its address in Herdr.
    pub address: String,
    /// The process of the agent. When another one is in the tab, the agent is gone.
    pub pid: i64,
    /// The conversation of claude; "" for any other agent.
    pub session: String,
    /// The ticket of the last work that it got; 0 before the first, and when an input has changed since.
    pub told: u64,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Done,
    Failed,
    /// The agent has a question.
    Ask,
    Error,
    /// The subscription limit is reached.
    Limit,
    Stopped,
}

/// The job that a file in `jobs/` holds.
pub fn from_file(file: Value) -> Result<Job, String> {
    let old_try = text(&file, "try_tab").to_string();
    let mut job: Job = serde_json::from_value(file).map_err(|e| e.to_string())?;
    // Older files have the tabs of the user in `try_tab` and among those of the agents.
    if !old_try.is_empty() {
        job.user_tabs.insert(tab::TRY.into(), old_try);
    }
    if let Some(log) = job.tabs.remove(tab::LOG) {
        job.user_tabs.insert(tab::LOG.into(), log.address);
    }
    Ok(job)
}

/// The `input` of a job when its timer gives none.
const NO_INPUT: &str = "(started by a timer)";

/// Seconds since 1970.
pub fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs_f64()
}

/// For a long text of many lines, such as a report: it keeps its beginning and its end, with empty lines around the gap.
/// For a short text there is `one_line`.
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

/// For a short text in a place of one line, such as a title or a summary: it keeps its beginning, and never has a line break.
/// For a long text there is `clip`.
pub fn one_line(text: &str, characters: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines.join(" ").chars().take(characters).collect()
}

/// What the command line, or a hook, says about a new job.
#[derive(Default)]
pub struct Start<'a> {
    pub file: &'a str,
    pub from: Option<&'a str>,
    pub set: Vec<(&'a str, &'a str)>,
    pub text: &'a str,
    /// What it is called. Without it: the first line of its first input.
    pub title: &'a str,
    /// A hook may give more than the pipeline takes, and a timer less.
    pub by: By,
}

/// `pipeflows start`: puts a whole job into the inbox, so nothing can refuse it later. Returns its id.
pub fn start(o: &Start) -> Result<String, String> {
    let job = make(o)?;
    inbox::send(&json!({"cmd": "start", "job": job}))?;
    Ok(job.id)
}

/// A new job that nobody has called, at the step where it begins.
pub fn make(o: &Start) -> Result<Job, String> {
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
    // What a timer gives is the same each time. The day tells its jobs apart.
    let dated = if o.by == By::Timer && has(&p, "input") {
        let about = one_line(about, 70);
        format!("{about} · {}", timers::today())
    } else {
        String::new()
    };
    let title = [
        o.title,
        &dated,
        o.text,
        results.get(first).map_or("", String::as_str),
        about,
    ]
    .into_iter()
    .flat_map(str::lines)
    .map(str::trim)
    .find(|l| !l.is_empty())
    .unwrap_or_default();
    let title = one_line(title, 90);
    let id = new_id(text(&p, "name"));
    let mut job = new(id, &file, &p, title, results)?;
    (job.at, job.from) = (from, from);
    job.by = o.by;
    job.line_up(&p);
    Ok(job)
}

/// The file of a pipeline that listens to a hook, and its new job or why it cannot start.
pub type Listener = (PathBuf, Result<Job, String>);

/// What each pipeline that listens to this hook makes of it. `pipeflows hook` says it at once,
/// and the service begins them.
pub fn pulled(
    hook: &str,
    repo: &Path,
    with: &BTreeMap<String, String>,
    title: &str,
    by: By,
) -> Result<Vec<Listener>, String> {
    let files = folders::listeners(repo, hook)?;
    let made = files.into_iter().map(|file| {
        let start = Start {
            file: &file.to_string_lossy(),
            set: with.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
            title,
            by,
            ..Start::default()
        };
        let made = make(&start);
        (file, made)
    });
    Ok(made.collect())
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
    job.by = caller.by;
    job.mcp &= caller.mcp;
    // Its first step has to know why the work is done once more.
    job.feedback = caller.feedback.clone();
    let own = std::mem::replace(&mut job.setups, caller.setups.clone());
    for setup in own {
        if !job.setups.contains(&setup) {
            job.setups.push(setup);
        }
    }
    job.line_up(&p);
    Ok(job)
}

/// The file of the pipeline that a step of this one calls.
fn called(file: &Path, step: &Value) -> PathBuf {
    file.with_file_name(format!("{}.json", text(step, "pipeline")))
}

/// A job of a valid pipeline, at its first step. It still has to `line_up`.
fn new(
    id: String,
    file: &Path,
    p: &Value,
    title: String,
    results: BTreeMap<String, String>,
) -> Result<Job, String> {
    let folder = file.parent().unwrap_or(file);
    let Some((project, repo)) = folders::project(folder) else {
        return Err(format!("{} is in no folder for pipelines", file.display()));
    };
    let Some(repo) = repo else {
        let file = folder.join(".repo");
        return Err(format!("{} must hold the path of the repo", file.display()));
    };
    Ok(Job {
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
        on: list(p, "on").to_vec(),
        parent: None,
        by: By::User,
        has_pulled: false,
        pulled_by: None,
        children: BTreeMap::new(),
        status: Status::Queued,
        at: 0,
        from: 0,
        results,
        briefs: BTreeMap::new(),
        brief: String::new(),
        about: String::new(),
        files: String::new(),
        givers: BTreeMap::new(),
        passed: BTreeMap::new(),
        runs: vec![],
        agent: p["agent"].as_str().unwrap_or("claude").into(),
        mcp: p["mcp"] != false,
        tabs: BTreeMap::new(),
        user_tabs: BTreeMap::new(),
        ticket: 0,
        plan: vec![],
        feedback: String::new(),
        reply: String::new(),
        interrupted: false,
        rounds: BTreeMap::new(),
        unreached: BTreeSet::new(),
        returns: vec![],
        last_return: None,
        refused: None,
        begun: 0.0,
        held: 0.0,
        waits: BTreeMap::new(),
        errors: 0,
        cards: 0,
        card: None,
        created: now(),
        entered: None,
        never_began: false,
        is_leaving: false,
        is_clearing: false,
        since: 0.0,
    })
}

impl Job {
    /// Begins its first step, or stands in line for the only place of its pipeline.
    fn line_up(&mut self, p: &Value) {
        self.arrive();
        if p["single"] == true {
            self.status = Status::InLine;
        }
    }

    /// Whether a timer has started it, and not a job that a timer has started.
    fn is_of_timer(&self) -> bool {
        self.by == By::Timer && self.parent.is_none()
    }

    /// Whether a timer has started it from this file and with these inputs, and it is still in line. `with` may hold more than
    /// the pipeline takes.
    pub fn waits_for_timer(&self, file: &Path, with: &BTreeMap<String, String>) -> bool {
        let is_given = |(name, value): (&String, &String)| match with.get(name) {
            Some(given) => given == value,
            None => name == "input" && value == NO_INPUT,
        };
        self.status == Status::InLine
            && self.is_of_timer()
            && Path::new(&self.file) == file
            && self.results.iter().all(is_given)
    }

    /// The same job, in line since the same time, with all that its file says now. When that starts nothing, such as while it
    /// is not valid, the job stays as it is. So does one that no timer has started.
    pub fn renewed(self, with: &BTreeMap<String, String>) -> Job {
        if !self.is_of_timer() {
            return self;
        }
        let start = Start {
            file: &self.file,
            set: with.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
            by: By::Timer,
            ..Start::default()
        };
        let Ok(new) = make(&start) else {
            return self;
        };
        Job {
            root: self.root,
            id: self.id,
            created: self.created,
            since: self.since,
            // Its pipeline may not be `single` now. Then it begins here, and not when it was created.
            entered: (new.status != Status::InLine).then(now),
            ..new
        }
    }

    /// Whether it has the only place of its `single` pipeline, also while it waits for the user.
    fn has_place(&self) -> bool {
        self.entered.is_some() && !self.is_through()
    }

    /// The job that this one, which is in line, waits for.
    pub fn is_after<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        jobs.values().find(|j| j.file == self.file && j.has_place())
    }

    /// The job that has pulled its hook, while git clears up the copy of that one. No step begins until then, as git
    /// lets nobody else check out the branch that is checked out there.
    pub fn waits_for_copy_of<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        let by = jobs.get(&self.root)?.pulled_by.as_ref()?;
        jobs.get(by).filter(|j| j.is_clearing)
    }

    /// When its work began, without the time in line. None: it is still there, or was cancelled there.
    pub fn start(&self) -> Option<f64> {
        let has_begun = self.status != Status::InLine && !self.never_began;
        has_begun.then(|| self.entered.unwrap_or(self.created))
    }

    /// How long it took from its start to its end, or until now.
    pub fn seconds(&self) -> f64 {
        let end = if self.is_over() { self.since } else { now() };
        self.start().map_or(0.0, |start| end - start)
    }

    /// It has come to its step, which has to begin now.
    pub fn arrive(&mut self) {
        let is_call = self.steps[self.at]["kind"] == "pipeline";
        self.status = if is_call {
            Status::Calling
        } else {
            Status::Queued
        };
        self.since = now();
        // Whoever worked on the step before is too late now.
        self.ticket += 1;
    }

    pub fn is_over(&self) -> bool {
        self.status == Status::Done || self.status == Status::Cancelled
    }

    /// It is over, and the service has nothing left to do for it: it is cleared up and its last commands have run.
    pub fn is_through(&self) -> bool {
        self.is_over() && !self.is_leaving && !self.is_clearing
    }

    /// The user has cancelled it, and it is over as soon as its step has stopped.
    pub fn is_being_cancelled(&self) -> bool {
        self.refused.is_some() && !self.is_over()
    }

    /// The id of the job that its step calls. Another one each time that it comes to the step, but always the same one
    /// until then, so that a crash between two writes cannot start it twice.
    pub fn id_of_child(&self) -> String {
        format!(
            "{}-{}-{}",
            self.id,
            text(&self.steps[self.at], "id"),
            self.ticket
        )
    }

    /// The job that its step calls now, when it is there already.
    pub fn child<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        (self.status == Status::Calling).then(|| jobs.get(&self.id_of_child()))?
    }

    /// The same, when it is not over.
    pub fn open_child<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        self.child(jobs).filter(|c| !c.is_over())
    }

    pub fn caller<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        jobs.get(self.parent.as_ref()?)
    }

    /// The nearest of those that called it whose step has a way for a failure: `back` or `else`.
    /// None: a failure here that has no way of its own is for the user.
    pub fn way_above<'a>(&self, jobs: &'a BTreeMap<String, Job>) -> Option<&'a Job> {
        let caller = self.caller(jobs)?;
        let step = &caller.steps[caller.at];
        if has(step, "back") || has(step, "else") {
            return Some(caller);
        }
        caller.way_above(jobs)
    }

    /// The job that the user started: this one, or the first of those that called.
    pub fn top<'a>(&'a self, jobs: &'a BTreeMap<String, Job>) -> &'a Job {
        if self.id == self.root {
            return self; // the one in the list may be older
        }
        jobs.get(&self.root).unwrap_or(self)
    }

    /// Whether its step is a conversation with the user.
    pub fn is_talk(&self) -> bool {
        self.steps[self.at]["talk"] == true
    }

    /// Whether an agent does its step, and not a command.
    pub fn is_by_agent(&self) -> bool {
        pipeline::is_by_agent(&self.steps[self.at])
    }

    /// The only input that the command of its step needs, when the user has typed it at the start. A card can let them correct it.
    pub fn typed_input(&self) -> Option<&str> {
        let step = &self.steps[self.at];
        if !has(step, "run") || self.by != By::User || self.parent.is_some() {
            return None;
        }
        // No step may give what has the name of an input.
        let is_given = |name: &&str| self.steps.iter().any(|s| text(s, "gives") == *name);
        let mut inputs = texts(step, "needs").into_iter().filter(|n| !is_given(n));
        let input = inputs.next()?;
        inputs.next().is_none().then_some(input)
    }

    /// Gives an input another value. No agent has had its work with that, so each gets the whole of it when it is its turn again.
    pub fn change_input(&mut self, name: &str, value: &str) {
        self.results.insert(name.into(), value.into());
        for tab in self.tabs.values_mut() {
            tab.told = 0;
        }
    }

    /// Whether this step has failed and the job went on, or ended, all the same.
    pub fn has_failed(&self, step: &Value) -> bool {
        // A case of a route may be called `else` too.
        step["kind"] != "route"
            && self
                .passed
                .get(text(step, "id"))
                .is_some_and(|w| w == "else")
    }

    /// Whether a no or a failure has ended it, also by an `else` that leads to the end. For its caller that is no failure.
    pub fn ends_with_failure(&self) -> bool {
        // Ways lead only down, and going back forgets what was passed below.
        let passed = |s: &&Value| self.passed.contains_key(text(s, "id"));
        let last = self.steps.iter().rfind(passed);
        self.refused.is_some() || last.is_some_and(|s| self.has_failed(s))
    }

    /// Whether a timer has looked and there was nothing to do: only commands ran, all went well, and nobody was told anything.
    pub fn found_nothing(&self) -> bool {
        let is_command = |s: &Value| has(s, "run");
        let is_fine = |r: &Run| [Outcome::Done, Outcome::Stopped].contains(&r.outcome);
        let is_last = |e: &Value| e["when"] == "done" || e["when"] == "ended";
        self.is_of_timer()
            && self.status == Status::Done
            && self.cards == 0
            && !self.has_pulled
            && self.steps.iter().all(is_command)
            && self.runs.iter().all(is_fine)
            && !self.on.iter().any(is_last)
    }

    /// Whether the agent in this tab has got the work of the current run.
    pub fn has_its_work(&self, tab: &Tab) -> bool {
        tab.told == self.ticket
    }

    /// Id of a step -> how often it has sent back, for whatever reason, with the times when the user was asked instead.
    pub fn sent_back(&self) -> BTreeMap<&str, u64> {
        let mut times = BTreeMap::new();
        for back in &self.returns {
            *times.entry(text(back, "from")).or_default() += 1;
        }
        times
    }

    /// Whether an agent has got the work of its step. It may have handed in already.
    pub fn is_at_work(&self) -> bool {
        let tab = self.tabs.get(text(&self.steps[self.at], "id"));
        self.is_by_agent() && tab.is_some_and(|t| self.has_its_work(t))
    }

    /// Takes away the results of the steps after the one with this index, and what the user would read about them.
    pub fn forget_after(&mut self, to: usize) {
        self.results
            .retain(|name, _| pipeline::stays(&self.steps, to, name, self.givers.get(name)));
        self.briefs
            .retain(|name, _| self.results.contains_key(name));
    }

    /// Keeps the result of its step, with who gave it and what the user reads about it. All that was known about the
    /// one before under this name goes.
    pub fn keep_result(&mut self, result: String) {
        let step = &self.steps[self.at];
        let (id, gives) = (text(step, "id"), text(step, "gives"));
        let brief = std::mem::take(&mut self.brief);
        if gives.is_empty() {
            return;
        }
        self.results.insert(gives.into(), result);
        self.givers.insert(gives.into(), id.into());
        if brief.is_empty() {
            self.briefs.remove(gives);
        } else {
            self.briefs.insert(gives.into(), brief);
        }
    }

    /// Whether the result that counts now under the name that this step gives is its own, and not that of another one.
    pub fn has_result_of(&self, step: &Value) -> bool {
        let giver = self.givers.get(text(step, "gives"));
        giver.is_some_and(|id| id == text(step, "id"))
    }

    /// Whether somebody still waits for what the agent with this ticket has to say.
    pub fn takes(&self, ticket: u64) -> bool {
        self.ticket == ticket
            && [Status::Working, Status::Waiting].contains(&self.status)
            && !self.is_being_cancelled()
    }

    /// Whether its card is about an agent that is still at work.
    pub fn is_held(&self) -> bool {
        let kind = self.card.as_ref().map_or("", |c| text(c, "kind"));
        ["tab", "late", "talk"].contains(&kind)
    }

    /// Takes its card away, and counts how long that has waited.
    pub fn close_card(&mut self) {
        let waited = now() - self.since;
        if self.is_held() {
            self.held += waited;
        } else if self.card.is_some() {
            let step = text(&self.steps[self.at], "id").to_string();
            *self.waits.entry(step).or_default() += waited;
        }
        self.card = None;
        self.since = now();
    }

    /// How long a step has waited for the user, without a card that is open now.
    pub fn waited_at(&self, step: &str) -> f64 {
        let runs = self.runs.iter().filter(|r| r.step == step);
        self.waits.get(step).unwrap_or(&0.0) + runs.map(|r| r.waited).sum::<f64>()
    }

    /// How long it has waited for the user, with what it calls now.
    pub fn waited(&self, jobs: &BTreeMap<String, Job>) -> f64 {
        let steps = self.steps.iter().map(|s| self.waited_at(text(s, "id")));
        let card = self.card.as_ref().map_or(0.0, |_| now() - self.since);
        let child = self.child(jobs).map_or(0.0, |c| c.waited(jobs));
        // What a run has waited is counted there when the run is over.
        let held = if self.is_running() { self.held } else { 0.0 };
        steps.sum::<f64>() + card + child + held
    }

    pub fn is_running(&self) -> bool {
        self.status == Status::Working || self.is_held()
    }

    /// The names of the results that a caller gets back.
    pub fn gives_back(&self) -> Vec<&str> {
        if self.refused.as_ref().is_some_and(|r| !r.by_user) {
            return vec![]; // why it failed says it all
        }
        let mut gives: Vec<&str> = self.gives.iter().map(String::as_str).collect();
        if gives.is_empty() {
            let passed = |s: &&Value| self.passed.contains_key(text(s, "id"));
            let passed = self.steps.iter().filter(passed);
            // A route may give nothing.
            gives.extend(passed.map(|s| text(s, "gives")).rfind(|g| !g.is_empty()));
        }
        gives
    }

    /// What a caller gets back.
    pub fn answer(&self) -> String {
        let end = match &self.refused {
            None => "is done.".into(),
            Some(r) => format!("did not finish its work. {}", r.why),
        };
        let mut out = format!("The pipeline `{}` {end}", self.pipeline);
        for name in self.gives_back() {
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
            if o.by != By::User {
                continue;
            }
            let names = names.join(", ");
            return Err(format!("there is no input {name}; it has {names}"));
        }
        if out.insert(name.to_string(), value.to_string()).is_some() {
            return Err(format!("{name} is given twice"));
        }
    }
    if o.by == By::Timer && has(p, "input") {
        out.entry("input".into()).or_insert_with(|| NO_INPUT.into());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn a_long_text_keeps_its_ends() {
        assert_eq!(clip("äöü", 3), "äöü");
        assert_eq!(clip("äbcdü", 4), "äb\n\n[...]\n\ndü");
    }

    #[test]
    fn a_short_text_is_one_line_and_keeps_its_beginning() {
        assert_eq!(one_line("äbcdü", 4), "äbcd");
        assert_eq!(one_line(" ä  b\r\n\n  c\n", 9), "ä  b c");
    }

    /// As version 0.1.0 has written it, only with a refusal beside the card. Never change it: jobs like this wait on the disk
    /// while the engine is updated.
    const WRITTEN: &str = include_str!("../tests/job-0.1.0.json");

    #[test]
    fn the_file_of_a_job_that_version_0_1_0_wrote_can_be_read() {
        let job = from_file(json::parse(WRITTEN).unwrap()).unwrap();
        assert_eq!(job.runs.len(), 4);
        assert_eq!(job.runs[1].summary, "Test: passed");
        assert_eq!(
            (&*job.tabs["build"].address, job.tabs["build"].told),
            ("t1", 8)
        );
        assert_eq!(job.card.unwrap()["ask"], "Is it right?");
        assert_eq!(job.refused.unwrap().short, "You cancelled it");
    }

    #[test]
    fn a_file_with_the_tabs_of_the_user_in_other_places_can_be_read() {
        let mut old = json::parse(WRITTEN).unwrap();
        old.as_object_mut().unwrap().remove("user_tabs");
        let tab = |address: &str| json!({"address": address, "pid": 0, "session": "", "told": 0});
        old["tabs"] = json!({"a": tab("t1"), "+log": tab("t2")});
        old["try_tab"] = json!("t3");
        let job = from_file(old.clone()).unwrap();
        assert_eq!(json!(job.tabs), json!({"a": tab("t1")}));
        assert_eq!(json!(job.user_tabs), json!({"+log": "t2", "Try": "t3"}));

        old["tabs"] = json!({});
        old["try_tab"] = json!("");
        assert!(from_file(old).unwrap().user_tabs.is_empty());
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
