//! `pipeflows serve`: the only one that changes jobs. It takes commands from the inbox, runs the steps and writes the state.

mod hooks;
mod way;

use self::way::option;
use crate::agent::{Agent, Need, News};
use crate::awake::Awake;
use crate::beside::Beside;
use crate::command::{self, Answer, NEVER, Task};
use crate::ending::{ENDING, end_by_signals};
use crate::herdr::{self, Trouble};
use crate::inbox::{self, Parts};
use crate::job::{By, Job, Outcome, Run, Status, clip, now, one_line};
use crate::json::{list, text, texts};
use crate::settings::Settings;
use crate::timers::Switch;
use crate::{clear, copy, folders, json, pipeline, prices, settings, state, tab, timers};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(500);

/// How often the prices of jobs that are over are kept. Agents delete a conversation after weeks.
const KEEP: Duration = Duration::from_secs(600);

/// A step that runs now.
pub struct Running {
    pub log: PathBuf,
    /// The last words of its agent.
    pub said: String,
    stop: Arc<AtomicBool>,
    halt: Arc<AtomicBool>,
    go: Arc<AtomicBool>,
}

impl Running {
    /// Stops the step, also when an agent does it. The news that the run is over comes when that is done.
    fn halt(&self) {
        self.halt.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// What the next service has to know beside the jobs.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Control {
    /// The user has stopped all work.
    pub stopped: bool,
    /// The subscription limit is reached: nothing starts before this time.
    pub until: f64,
}

/// What a thread tells the service.
enum Message {
    /// About a run: the id of its job, its ticket, and the news.
    Run(String, u64, News),
    /// About the copy of the project that belongs to a job.
    Copy {
        job: String,
        /// How much has changed in it, if git could say it.
        files: Option<String>,
        /// It is cleared up with these tabs and the TMPDIR, and this is what the user has to know of what stays.
        cleared: Option<Vec<String>>,
        tabs: Vec<String>,
    },
    /// The last screen of an agent is in this log, or could not be read.
    Screen(PathBuf),
    /// The tab with this address, of a `try` that came too late, is closed, or may still be open.
    Closed(String, Result<(), Trouble>),
}

struct Service {
    settings: Settings,
    /// Those that are in the state, by id.
    jobs: BTreeMap<String, Job>,
    /// The jobs as they are on the disk.
    saved: BTreeMap<String, Job>,
    running: HashMap<String, Running>,
    beside: Beside,
    /// The jobs whose `ended` commands are given to `beside`.
    leaving: HashSet<String>,
    awake: Awake,
    /// The logs that get the screen of an agent now, each with the id of the job that the user started. Until that is done no step
    /// of that job begins, as it could take the tab, and it is not cleared up.
    reading: HashMap<PathBuf, String>,
    /// The tabs of a `try` that came after its job was cleared up, by address. None: a thread closes it now.
    closing: HashMap<String, Option<Result<(), Trouble>>>,
    /// The copies where a run has ended since git was last asked about them, by the job that the user started.
    touched: HashSet<String>,
    /// Those that a thread asks git about, or clears up, now.
    at_git: HashSet<String>,
    /// Ends both.
    stop_git: Arc<AtomicBool>,
    control: Control,
    /// All timers of all known projects, as their files say now.
    timetable: Vec<Value>,
    /// Those that were turned on or off here, by key, and the same as it is on the disk.
    switches: BTreeMap<String, Switch>,
    saved_switches: BTreeMap<String, Switch>,
    feed: Vec<Value>,
    /// What stands in `state.json` but its time, and when it was written.
    shown: (Value, f64),
    sender: Sender<Message>,
    messages: Receiver<Message>,
}

pub fn serve() -> Result<String, String> {
    let home = folders::home();
    fs::create_dir_all(&home).map_err(|e| format!("cannot make {}: {e}", home.display()))?;
    let lock = File::create(home.join("lock")).map_err(|e| format!("cannot make the lock: {e}"))?;
    lock.try_lock()
        .map_err(|e| format!("a service runs in {} already ({e})", home.display()))?;
    end_by_signals();
    if cfg!(target_os = "macos") {
        command::learn_path(&ENDING); // before the first command runs
    }
    let mut service = Service::load()?;
    // Beside the work, as it may read a lot. It ends with the service.
    std::thread::spawn(|| {
        loop {
            prices::keep();
            std::thread::sleep(KEEP);
        }
    });
    let mut result = service.tick(Duration::ZERO, true);
    while result.is_ok() && !ENDING.load(Ordering::Relaxed) {
        result = service.tick(TICK, true);
    }
    // Commands do not outlive the service. The next one runs their steps again. Agents do, and the next one finds them.
    for run in service.running.values() {
        run.stop.store(true, Ordering::Relaxed);
    }
    let asked = Instant::now();
    let is_late = || asked.elapsed() > Duration::from_secs(10);
    // Git was asked to stop by then. If it does not, or a big folder is deleted, the next service goes on with that.
    let is_too_late = || asked.elapsed() > Duration::from_secs(17);
    // Herdr may not answer the thread of an agent. Nobody has to wait for that.
    let is_open = |id: &String, s: &Service| !s.jobs[id].is_by_agent() || !is_late();
    while service.running.keys().any(|id| is_open(id, &service))
        || service.beside.left > 0
        || !service.reading.is_empty() && !is_late()
        || !service.at_git.is_empty() && !is_too_late()
    {
        if is_late() {
            // Only the `ended` commands run again with the next service, so all had some time to finish.
            service.beside.stop.store(true, Ordering::Relaxed);
            service.stop_git.store(true, Ordering::Relaxed);
        }
        let ended = service.tick(Duration::from_millis(100), false);
        result = result.and(ended);
    }
    result.and(service.save()).map(|()| String::new())
}

fn control_file() -> PathBuf {
    folders::home().join("control.json")
}

impl Service {
    fn load() -> Result<Service, String> {
        let feed = json::read_or(&folders::home().join("events.json"), json!([]))?;
        let control = json::read_or(&control_file(), json!({}))?;
        let control: Control = serde_json::from_value(control)
            .map_err(|e| format!("{}: {e}", control_file().display()))?;
        let switches = timers::switches()?;
        let (mut jobs, unread) = state::jobs_and_unread();
        state::retain_shown(&mut jobs);
        let saved = jobs.clone();
        let mut at_work = vec![];
        for job in jobs.values_mut().filter(|j| j.is_running()) {
            let is_at_work = job.is_at_work();
            if is_at_work {
                // Agents live in Herdr and not in the service: this one went on without it.
                at_work.push(job.id.clone());
            }
            if is_at_work && job.is_talk() {
                continue; // its card stays until the talk is over
            }
            job.close_card(); // it comes again when the agent still needs the user
            if is_at_work {
                job.status = Status::Working;
            } else {
                // The service before this one had no time to end well.
                job.status = Status::Queued;
            }
        }
        let (sender, messages) = mpsc::channel();
        let mut service = Service {
            settings: settings::read()?,
            jobs,
            saved,
            running: HashMap::new(),
            beside: Beside::new(),
            leaving: HashSet::new(),
            awake: Awake::default(),
            reading: HashMap::new(),
            closing: HashMap::new(),
            touched: HashSet::new(),
            at_git: HashSet::new(),
            stop_git: Arc::default(),
            control,
            timetable: vec![],
            saved_switches: switches.clone(),
            switches,
            feed: feed.as_array().cloned().unwrap_or_default(),
            shown: (Value::Null, 0.0),
            sender,
            messages,
        };
        for (file, why) in unread {
            // Its project and title may be readable all the same.
            let job = json::read(&file).unwrap_or_default();
            let (id, file) = (pipeline::name(&file), file.display());
            let what =
                format!("The job {id} is left out, as its file cannot be read: {file}: {why}");
            let (title, project) = (text(&job, "title"), text(&job, "project"));
            service.add_event(Some(&id), title, project, &what, "you");
        }
        for id in at_work {
            let job = service.jobs[&id].clone();
            service.run(&job);
            if control.stopped || job.is_being_cancelled() {
                // The service before this one had no time to stop it.
                service.running[&id].halt();
            }
        }
        Ok(service)
    }

    /// Waits so long for a run that has something to say, and moves all jobs on.
    fn tick(&mut self, wait: Duration, starts: bool) -> Result<(), String> {
        let message = self.messages.recv_timeout(wait);
        // An agent may hand in and be gone in the same moment. So its result, which is here by now, comes before that news.
        let (taken, unread) = self.inbox();
        if let Ok(message) = message {
            self.hear(message);
        }
        while let Some(ended) = self.beside.next_ended() {
            let Some(mut job) = self.jobs.get(&ended.job).cloned() else {
                continue;
            };
            for (text, level) in ended.told {
                self.tell(&job, &text, level);
            }
            if ended.has_left {
                self.leaving.remove(&job.id);
                job.is_leaving = false;
                self.jobs.insert(job.id.clone(), job);
            }
        }
        self.end_cancelled();
        self.calls();
        // Without the list of the projects there are none. `pipeflows timers` says what is wrong with it.
        self.timetable = timers::all().unwrap_or_default();
        let starts_work = starts && !self.control.stopped && now() >= self.control.until;
        if starts_work {
            self.pull_timers();
            self.admit();
        }
        self.ask();
        if starts_work {
            self.launch()?;
        }
        if cfg!(target_os = "macos") {
            self.awake.keep(self.is_busy());
        }
        self.forget();
        self.save()?;
        if starts {
            self.look_after_copies();
            self.leave();
        }
        // Only now, or a crash could lose what they said.
        for file in taken {
            fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        for (file, kept) in unread {
            fs::create_dir_all(folders::unread())
                .and_then(|()| fs::rename(&file, &kept))
                .map_err(|e| format!("cannot move {}: {e}", file.display()))?;
        }
        Ok(())
    }

    /// Whether something runs or is about to, also when that waits for the subscription limit. A card may wait for a Mac that sleeps.
    fn is_busy(&self) -> bool {
        self.jobs.values().any(|j| match j.status {
            Status::Working => true,
            Status::Queued => !self.control.stopped,
            _ => false,
        })
    }

    /// Does what the commands say, the oldest first. Returns the files that are done with, and those to keep, each with its new path.
    fn inbox(&mut self) -> (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>) {
        let (mut taken, mut unread) = (vec![], vec![]);
        for file in folders::files(&folders::home().join("inbox")) {
            let command = json::read(&file);
            match command.clone().and_then(|c| self.obey(&c)) {
                Ok(true) => taken.push(file),
                Ok(false) => {}
                // One that is no JSON may be a start too.
                Err(why) if command.as_ref().map_or(true, |c| c["cmd"] == "start") => {
                    let kept = folders::unread().join(file.file_name().unwrap_or_default());
                    self.tell_unread_start(&command.unwrap_or_default()["job"], &kept, &why);
                    unread.push((file, kept));
                }
                Err(why) => {
                    eprintln!("{}: {why}", file.display());
                    taken.push(file);
                }
            }
        }
        (taken, unread)
    }

    /// `job` is what can be read of it, if anything.
    fn tell_unread_start(&mut self, job: &Value, kept: &Path, why: &str) {
        let [id, title, project] = ["id", "title", "project"].map(|k| text(job, k));
        let what = if id.is_empty() {
            "A command".into()
        } else {
            format!("The start of {id}")
        };
        let kept = kept.display();
        let what = format!("{what} cannot be read and is not done. It is kept in {kept}: {why}");
        eprintln!("{what}");
        let id = Some(id).filter(|id| !id.is_empty());
        self.add_event(id, title, project, &what, "you");
    }

    /// False: it is too early for this command, and it stays in the inbox.
    fn obey(&mut self, command: &Value) -> Result<bool, String> {
        let what = text(command, "cmd");
        match what {
            "start" => {
                let job = serde_json::from_value(command["job"].clone());
                self.begin(job.map_err(|e| e.to_string())?);
                return Ok(true);
            }
            "hook" => {
                let with = serde_json::from_value(command["with"].clone());
                let with = with.map_err(|e| e.to_string())?;
                let by = self.jobs.get_mut(text(command, "job"));
                let by = by.map(|job| {
                    job.has_pulled = true;
                    job.clone()
                });
                let [hook, repo, title] = ["hook", "repo", "title"].map(|k| text(command, k));
                self.pull(hook, repo, &with, title, By::Hook, by.as_ref());
                return Ok(true);
            }
            "stop" => {
                self.control.stopped = true;
                self.running.values().for_each(Running::halt);
                self.tell_all("You stopped all work");
                return Ok(true);
            }
            "continue" => {
                self.control = Control::default();
                self.tell_all("You let it go on");
                return Ok(true);
            }
            "parallel" => {
                self.parallel(command["n"].as_u64().ok_or("it needs a number")?)?;
                return Ok(true);
            }
            "timer" => {
                self.turn(command)?;
                return Ok(true);
            }
            _ => {}
        }
        let id = text(command, "job");
        let mut job = self.jobs.get(id).cloned().ok_or("there is no such job")?;
        match what {
            "answer" => {
                let card = job.card.as_ref().filter(|c| c["id"] == command["card"]);
                let options = list(card.ok_or("this card is already answered")?, "options");
                let mut options = options.iter().cloned();
                let option = options.find(|o| o["choice"] == command["choice"]);
                let option = option.ok_or("this is no answer to the card")?;
                let note = text(command, "note").trim();
                if option["choice"] == "cancel" {
                    self.cancel(job, note);
                    return Ok(true);
                }
                self.answer(&mut job, &option, note);
            }
            "cancel" if job.is_over() => return Err("this job is over".into()),
            "cancel" => {
                self.cancel(job, "");
                return Ok(true);
            }
            // The user has opened it. It is closed when the job ends.
            "tab" => {
                let (which, address) = (text(command, "which"), text(command, "address"));
                let top = job.top(&self.jobs);
                if top.is_over() && which == tab::LOG {
                    return Ok(true); // it stays open, as it is there to be read
                }
                if top.is_over() && !top.is_clearing {
                    return Ok(self.close_late(&job, address));
                }
                job.user_tabs.insert(which.into(), address.into());
            }
            "hand-in" | "plan" => {
                if !job.takes(command["ticket"].as_u64().unwrap_or(0)) {
                    return Err("this step is over".into());
                }
                let tab = job.tabs.get(text(&job.steps[job.at], "id"));
                if self.running.contains_key(id) && !tab.is_some_and(|t| job.has_its_work(t)) {
                    // The agent was faster than the news of the tab where it is.
                    return Ok(false);
                }
                if what == "hand-in" {
                    self.handed_in(&mut job, command)?;
                } else {
                    let plan = serde_json::from_value(command["plan"].clone());
                    job.plan = plan.map_err(|e| e.to_string())?;
                }
            }
            _ => return Err(format!("unknown command {what}")),
        }
        self.jobs.insert(job.id.clone(), job);
        Ok(true)
    }

    /// Closes the tab of a `try` whose job is cleared up already. False: that is not done yet. Its command stays in the inbox until
    /// then, so that the next service knows of it too.
    fn close_late(&mut self, job: &Job, address: &str) -> bool {
        match self.closing.get(address) {
            None => {
                self.closing.insert(address.into(), None);
                let (address, sender) = (address.to_string(), self.sender.clone());
                std::thread::spawn(move || {
                    let closed = herdr::close(&[&address]);
                    let _ = sender.send(Message::Closed(address, closed));
                });
                false
            }
            Some(None) => false,
            Some(Some(closed)) => {
                if let Err(why) = closed {
                    let why = why.words();
                    let text = format!("{why}, so the tab with what you tried may still be open");
                    self.tell(job, &text, "you");
                }
                self.closing.remove(address);
                true
            }
        }
    }

    fn begin(&mut self, job: Job) {
        if folders::job_file(&job.id).exists() {
            return; // taken by a service that crashed before it could remove the command
        }
        self.tell_start(&job);
        self.jobs.insert(job.id.clone(), job);
    }

    /// A look of a timer that found nothing leaves no job and no line in the feed. Otherwise one that looks every few minutes
    /// would push out all else.
    fn forget(&mut self) {
        // When something of its copy is left, the user has to know of it.
        let folders = |id: &str| [folders::work(id), folders::old(id), folders::tmp(id)];
        let is_gone = |id: &str| !folders(id).iter().any(|f| f.exists());
        let jobs = self.jobs.values();
        let jobs = jobs.filter(|j| j.found_nothing() && !j.is_clearing && is_gone(&j.id));
        let ids: Vec<String> = jobs.map(|j| j.id.clone()).collect();
        for id in ids {
            self.jobs.remove(&id);
            self.feed.retain(|e| e["job"] != *id);
            let logs = folders::home().join("logs").join(&id);
            for gone in [
                fs::remove_dir_all(&logs),
                fs::remove_file(folders::job_file(&id)),
            ] {
                if let Err(e) = gone {
                    eprintln!("something of {id} stays: {e}");
                }
            }
        }
    }

    /// One that is in line has not started yet.
    fn tell_start(&mut self, job: &Job) {
        if job.status == Status::InLine {
            return;
        }
        let title = |job: &Job| text(&job.steps[job.at], "title").to_string();
        let Some(caller) = job.caller(&self.jobs).cloned() else {
            let who = match job.by {
                By::User => "Started",
                By::Hook => "A hook started",
                By::Timer => "The timer started",
            };
            let text = format!("{who} {} from {}", job.pipeline, title(job));
            return self.tell(job, &text, "plain");
        };
        let title = title(&caller);
        self.tell(
            job,
            &format!("{title} started, by {}", job.pipeline),
            "plain",
        );
        self.event(&caller, "started", &title);
    }

    /// Lets the next job into each `single` pipeline that has none. The line is kept nowhere: it is all jobs that have not entered, the oldest work first.
    fn admit(&mut self) {
        for job in self.by_age(Status::InLine) {
            // On the disk the last one may still have the place. After a crash both would have it.
            if job
                .is_after(&self.jobs)
                .or(job.is_after(&self.saved))
                .is_some()
            {
                continue;
            }
            // Its file may have been corrected since its timer last pulled.
            let inputs = job.results.clone();
            let mut job = job.renewed(&inputs);
            job.entered = Some(now());
            job.arrive();
            self.tell_start(&job);
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// Asks git how much a run has changed in the copy of the project, and clears up the jobs that are over. Each in a thread of
    /// its own, as git and Herdr may hang. The disk knows by now which jobs are over.
    fn look_after_copies(&mut self) {
        for job in self.jobs.values().filter(|j| j.id == j.root) {
            let is_touched = self.touched.contains(&job.id);
            if job.is_clearing && self.is_reading(&job.id) {
                continue; // the tab is still needed
            }
            if !(is_touched || job.is_clearing) || !self.at_git.insert(job.id.clone()) {
                continue; // nothing to ask, or the last answer is not here yet
            }
            self.touched.remove(&job.id);
            let (id, repo, clears) = (job.id.clone(), job.repo.clone(), job.is_clearing);
            let (stop, sender) = (self.stop_git.clone(), self.sender.clone());
            let minutes = self.settings.step_minutes;
            let tabs = self.tabs_of(&job.id);
            std::thread::spawn(move || {
                let files = copy::changed(&id, minutes, &stop);
                let clear = || clear::clear(&id, Path::new(&repo), tabs.clone(), minutes, &stop);
                let cleared = clears.then(clear).flatten();
                // Nobody listens any more when the service has ended.
                let _ = sender.send(Message::Copy {
                    job: id,
                    files,
                    cleared,
                    tabs,
                });
            });
        }
    }

    /// The tabs of a job that the user started and of all that it called, also those that the user has opened.
    fn tabs_of(&self, root: &str) -> Vec<String> {
        let mut tabs = vec![];
        for job in self.jobs.values().filter(|j| j.root == root) {
            tabs.extend(job.tabs.values().map(|t| t.address.clone()));
            tabs.extend(job.user_tabs.values().cloned());
        }
        tabs
    }

    /// What a thread has found out about the copy of a job, and whether it has cleared the job up, with these tabs.
    fn copy_seen(
        &mut self,
        id: &str,
        files: Option<String>,
        cleared: Option<Vec<String>>,
        tabs: &[String],
    ) {
        self.at_git.remove(id);
        let Some(mut job) = self.jobs.get(id).cloned() else {
            return;
        };
        if let Some(files) = files {
            job.files = files;
        }
        // The user may have opened one more meanwhile. Then it is cleared up once more, and says again what stays.
        if let Some(stays) = cleared.filter(|_| self.tabs_of(id) == tabs) {
            for text in stays {
                self.tell(&job, &text, "you");
            }
            job.is_clearing = false;
        }
        self.jobs.insert(job.id.clone(), job);
    }

    /// The jobs with this status, those first that were started first. A called pipeline is as old as the job that the user started.
    fn by_age(&self, status: Status) -> Vec<Job> {
        let age = |j: &Job| self.jobs.get(&j.root).unwrap_or(j).created;
        let mut jobs: Vec<Job> = self.jobs.values().cloned().collect();
        jobs.retain(|j| j.status == status);
        jobs.sort_by(|a, b| age(a).total_cmp(&age(b)));
        jobs
    }

    /// Fewer places stop nothing: what works goes on, and the next one waits longer.
    fn parallel(&mut self, n: u64) -> Result<(), String> {
        self.settings.max_parallel = n;
        let file = settings::file();
        let mut all = json::read_or(&file, json!({}))?;
        let fields = all.as_object_mut();
        let fields = fields.ok_or(format!("{}: it must hold an object", file.display()))?;
        fields.insert("maxParallel".into(), json!(n));
        json::write(&file, &all)
    }

    fn tell(&mut self, job: &Job, text: &str, level: &str) {
        self.add_event(Some(&job.id), &job.title, &job.project, text, level);
    }

    /// What the user did to all jobs at once.
    fn tell_all(&mut self, text: &str) {
        self.add_event(None, "", "", text, "you");
    }

    fn add_event(
        &mut self,
        job: Option<&str>,
        title: &str,
        project: &str,
        text: &str,
        level: &str,
    ) {
        let event = json!({"at": now(), "job": job, "title": title, "project": project, "text": text, "level": level});
        self.feed.insert(0, event);
        self.feed.truncate(200);
    }

    /// Starts what has a place. What was started first is finished first.
    fn launch(&mut self) -> Result<(), String> {
        // An agent that waits for the user takes no place, and neither does one that talks with them.
        let is_working = |id: &&String| self.jobs[*id].status == Status::Working;
        let taken = self.running.keys().filter(is_working).count();
        let mut free = (self.settings.max_parallel as usize).saturating_sub(taken);
        for mut job in self.by_age(Status::Queued) {
            if job.waits_for_copy_of(&self.jobs).is_some() {
                continue; // it takes no place
            }
            if !job.is_talk() {
                if free == 0 {
                    continue;
                }
                free -= 1;
            }
            if self.is_reading(&job.root) {
                continue; // it keeps its place, as this is over in a moment
            }
            job.status = Status::Working;
            job.since = now();
            (job.begun, job.held) = (now(), 0.0);
            job.ticket += 1;
            job.plan.clear();
            let title = text(&job.steps[job.at], "title").to_string();
            self.tell(&job, &format!("{title} started"), "plain");
            if job.is_talk() {
                self.invite(&mut job, &title);
            }
            // An agent looks into this file when it hands in, so it has to be there first.
            json::write(&folders::job_file(&job.id), &json!(job))?;
            self.saved.insert(job.id.clone(), job.clone());
            self.run(&job);
            self.jobs.insert(job.id.clone(), job);
        }
        Ok(())
    }

    /// The card of a talk. It is there until the agent hands in what both have agreed on.
    fn invite(&mut self, job: &mut Job, title: &str) {
        let needs = texts(&job.steps[job.at], "needs").into_iter();
        let mut given = needs.filter_map(|n| job.results.get(n));
        let why = Some(&job.feedback).filter(|f| !f.is_empty());
        let why = why.or(given.find(|t| !t.is_empty())).unwrap_or(&job.title);
        let why = why.clone();
        let said = "Open its tab: an agent talks with you there. It hands in the result when you say yes to it, and the job goes on.";
        let ask = format!("{title}: let's talk");
        self.card(job, "talk", &ask, &why, vec![], ("What to do", said));
    }

    /// Runs the step of a job in a thread of its own. When its agent is at work already, that only watches it.
    fn run(&mut self, job: &Job) {
        let signals: [Arc<AtomicBool>; 3] = Default::default();
        let [stop, halt, go] = signals.clone();
        let run = Running {
            log: command::log(job),
            said: String::new(),
            stop: stop.clone(),
            halt,
            go,
        };
        self.running.insert(job.id.clone(), run);
        let task = Task::new(job, self.settings.step_minutes, stop);
        let (id, ticket, sender) = (job.id.clone(), job.ticket, self.sender.clone());
        // Nobody listens any more when the service ends.
        let tell = move |news| _ = sender.send(Message::Run(id.clone(), ticket, news));
        if job.is_by_agent() {
            // A talk may change what the job is about.
            let knows_about = !job.is_talk() && !job.top(&self.jobs).about.is_empty();
            let agent = Agent::new(task, job, knows_about, self.settings, signals, tell.clone());
            std::thread::spawn(move || tell(agent.run()));
        } else {
            std::thread::spawn(move || tell(News::Over(task.run())));
        }
    }

    /// Does what the news of a thread mean for its job.
    fn hear(&mut self, message: Message) {
        let (id, ticket, news) = match message {
            Message::Run(id, ticket, news) => (id, ticket, news),
            Message::Copy {
                job,
                files,
                cleared,
                tabs,
            } => return self.copy_seen(&job, files, cleared, &tabs),
            Message::Screen(log) => {
                self.reading.remove(&log);
                return;
            }
            Message::Closed(address, closed) => {
                self.closing.insert(address, Some(closed));
                return;
            }
        };
        let job = self.jobs.get(&id).filter(|j| j.ticket == ticket);
        let (Some(mut job), Some(run)) = (job.cloned(), self.running.get_mut(&id)) else {
            return; // the service is done with this run
        };
        match news {
            News::Tab(tab) => {
                let step = text(&job.steps[job.at], "id").to_string();
                job.tabs.insert(step, tab);
            }
            News::Said(words) => run.said = words,
            News::Need(_) if job.is_being_cancelled() => {}
            News::Need(need) => self.attend(&mut job, need),
            News::Over(answer) => {
                self.close_run(&mut job, answer.outcome, &answer.summary);
                if answer.outcome == Outcome::Stopped && !answer.text.is_empty() {
                    self.tell(&job, &answer.text, "you");
                }
                if !job.is_being_cancelled() {
                    self.over(&mut job, answer);
                }
            }
            News::Left => _ = self.running.remove(&id),
        }
        self.jobs.insert(id, job);
    }

    /// An agent that needs the user becomes a card, and stops being one as soon as it goes on.
    fn attend(&mut self, job: &mut Job, need: Option<Need>) {
        job.close_card();
        job.status = Status::Working;
        if let Some(need) = need {
            let mut options = vec![];
            if need.kind == "late" {
                options.push(option("go", "Let it go on"));
                options[0]["primary"] = json!(true);
            }
            let mut said = vec![];
            if let Some(doing) = (self.running.get(&job.id)).and_then(|r| state::doing(job, r)) {
                said.push(format!("- It was at: {doing}"));
            }
            said.push("- To answer it or to see more, open its tab".into());
            let why = "Open its tab to see what it does.";
            self.card(
                job,
                need.kind,
                &need.ask,
                why,
                options,
                ("Where it is", &said.join("\n")),
            );
        }
    }

    /// Whether the screen of an agent of this job, which the user started, is read now.
    fn is_reading(&self, root: &str) -> bool {
        self.reading.values().any(|r| r == root)
    }

    /// The run is over: its thread is not needed any more, and it goes into the list.
    fn close_run(&mut self, job: &mut Job, outcome: Outcome, summary: &str) {
        // The thread of an agent that has asked something ended with the question.
        if let Some(run) = self.running.remove(&job.id) {
            run.stop.store(true, Ordering::Relaxed);
        }
        let is_running = job.is_running();
        job.close_card();
        // While the card of a question was open, all time counts as waiting for the user, in `waits`. So a result that comes then
        // is a run that takes no time.
        let (start, waited) = if is_running {
            (job.begun, job.held)
        } else {
            (now(), 0.0)
        };
        let log = command::log(job); // of this run, as it is not in the list yet
        let step = text(&job.steps[job.at], "id");
        if job.is_by_agent()
            && let Some(tab) = job.tabs.get(step).filter(|t| job.has_its_work(t))
        {
            // Beside the work, as Herdr may not answer.
            self.reading.insert(log.clone(), job.root.clone());
            let address = tab.address.clone();
            let sender = self.sender.clone();
            std::thread::spawn(move || {
                if let Ok(screen) = herdr::read(&address, 5, &NEVER)
                    && let Ok(mut file) = File::options().append(true).create(true).open(&log)
                {
                    let _ = file.write_all(screen.as_bytes());
                }
                let _ = sender.send(Message::Screen(log));
            });
        }
        let session = job.tabs.get(step).map(|t| t.session.clone());
        let session = session.unwrap_or_default();
        let step = step.to_string();
        self.touched.insert(job.root.clone());
        job.runs.push(Run {
            step,
            outcome,
            summary: summary.into(),
            start,
            end: now(),
            waited,
            session,
        });
    }

    /// What an agent has handed in. While its card asks something, the user has answered in the tab instead.
    fn handed_in(&mut self, job: &mut Job, command: &Value) -> Result<(), String> {
        let outcome = serde_json::from_value(command["outcome"].clone());
        let outcome: Outcome = outcome.map_err(|e| e.to_string())?;
        let Parts {
            result,
            brief,
            about,
        } = inbox::parts(command);
        let way = text(command, "way");
        let mut summary = one_line(text(command, "summary"), 160);
        if summary.is_empty() {
            summary = format!(
                "{}: {}",
                text(&job.steps[job.at], "title"),
                text(command, "outcome")
            );
        }
        self.close_run(job, outcome, &summary);
        if !about.is_empty() {
            // It is one thing for the whole job, whichever pipeline has found it out.
            self.top(job).about = clip(&about, 1200);
        }
        job.brief = clip(&brief, 3000);
        let text = clip(&result, 20_000);
        self.over(
            job,
            Answer {
                outcome,
                way: way.into(),
                text,
                summary,
            },
        );
        Ok(())
    }

    /// The job that the user started, to change what is one thing for the whole of it.
    fn top<'a>(&'a mut self, job: &'a mut Job) -> &'a mut Job {
        match self.jobs.get_mut(&job.root) {
            Some(top) if job.id != job.root => top,
            _ => job,
        }
    }

    /// Writes what has changed. The state comes last, so that whoever reads it finds the rest.
    fn save(&mut self) -> Result<(), String> {
        for (id, job) in &self.jobs {
            if self.saved.get(id) != Some(job) {
                json::write(&folders::job_file(id), &json!(job))?;
                self.saved.insert(id.clone(), job.clone());
            }
        }
        state::retain_shown(&mut self.jobs);
        self.saved.retain(|id, _| self.jobs.contains_key(id));
        if self.switches != self.saved_switches {
            timers::keep(&self.switches)?;
            self.saved_switches = self.switches.clone();
        }
        let timetable = self.timetable.iter();
        let timetable: Vec<Value> = timetable
            .map(|t| timers::row(t, self.switches.get(text(t, "key")), now()))
            .collect();
        let view = state::view(
            &self.jobs,
            &self.running,
            &self.feed,
            &self.settings,
            &self.control,
            &timetable,
        );
        let is_same = view == self.shown.0;
        if is_same && (0.0..20.0).contains(&(now() - self.shown.1)) {
            return Ok(());
        }
        if !is_same {
            json::write(&folders::home().join("events.json"), &json!(self.feed))?;
            json::write(&control_file(), &json!(self.control))?;
        }
        let mut state = view.clone();
        state["time"] = json!(now());
        self.shown = (view, now());
        json::write(&folders::home().join("state.json"), &state)
    }
}
