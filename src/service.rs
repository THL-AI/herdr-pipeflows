//! `pipeflows serve`: the only one that changes jobs. It takes commands from the inbox, runs the steps and writes the state.

use crate::agent::{Agent, Need, News};
use crate::awake::Awake;
use crate::beside::Beside;
use crate::command::{self, Answer, Task};
use crate::inbox::{self, Parts};
use crate::job::{By, Job, Outcome, Refusal, Run, Status, clip, now};
use crate::json::{has, list, text, texts};
use crate::timers::Switch;
use crate::{clear, copy, folders, herdr, job, json, notice, pipeline, prices, state, tab, timers};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// Set by the signals of `end_by_signals`.
pub static ENDING: AtomicBool = AtomicBool::new(false);

const TICK: Duration = Duration::from_millis(500);

/// How often the prices of jobs that are over are kept. Agents delete a conversation after weeks.
const KEEP: Duration = Duration::from_secs(600);

/// The numbers of INTERFACE.md, "Settings".
#[derive(Clone, Copy)]
pub struct Settings {
    pub max_parallel: u64,
    pub step_minutes: f64,
    pub silent_minutes: f64,
    pub quiet_seconds: f64,
    pub poll_seconds: f64,
    limit_minutes: f64,
}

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
    /// The last screen of an agent is in its log, or could not be read. With the id of the job that the user started.
    Screen(String),
    /// The tab with this address, of a `try` that came too late, is closed. False: Herdr was away for too long.
    Closed(String, bool),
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
    /// The jobs that the user started where the screen of an agent is read now. Until that is done no step of them begins,
    /// as it could take the tab, and none is cleared up.
    reading: HashSet<String>,
    /// The tabs of a `try` that came after its job was cleared up, by address. None: a thread closes it now.
    closing: HashMap<String, Option<bool>>,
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

fn settings_file() -> PathBuf {
    folders::home().join("settings.json")
}

/// From now on Ctrl-C and `kill` only set `ENDING`, so that there is time to clean up.
pub fn end_by_signals() {
    extern "C" fn end(_: libc::c_int) {
        ENDING.store(true, Ordering::Relaxed);
    }
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: all that the handler does is to set an atomic.
        unsafe { libc::signal(signal, end as *const () as libc::sighandler_t) };
    }
}

fn settings() -> Result<Settings, String> {
    let file = settings_file();
    let all = json::read_or(&file, json!({}))?;
    let wrong = |what: &str| format!("{}: {what}", file.display());
    if !all.is_object() {
        return Err(wrong("it must hold an object"));
    }
    let max_parallel = all.get("maxParallel").map_or(Some(1), Value::as_u64);
    let number = |name: &str, without: f64| {
        let n = all.get(name).map_or(Some(without), Value::as_f64);
        n.filter(|n| *n > 0.0)
            .ok_or(wrong(&format!("`{name}` must be a number above 0")))
    };
    Ok(Settings {
        max_parallel: max_parallel
            .filter(|n| (1..=9).contains(n))
            .ok_or(wrong("`maxParallel` must be 1 to 9"))?,
        step_minutes: number("stepMinutes", 90.0)?,
        silent_minutes: number("silentMinutes", 20.0)?,
        quiet_seconds: number("quietSeconds", 10.0)?,
        poll_seconds: number("pollSeconds", 1.0)?,
        limit_minutes: number("limitMinutes", 30.0)?,
    })
}

fn control_file() -> PathBuf {
    folders::home().join("control.json")
}

fn option(choice: &str, label: &str) -> Value {
    json!({"choice": choice, "label": label})
}

/// One that takes a text.
fn with_note(choice: &str, label: &str) -> Value {
    json!({"choice": choice, "label": label, "note": true})
}

/// A command of `on` with its title, for `beside`. `what` has happened in the job.
fn command_of(job: &Job, entry: &Value, what: &str) -> (String, Command) {
    let mut command = command::bash(entry, &job.results);
    command
        .current_dir(&job.repo)
        .env("PIPEFLOWS_JOB", &job.id)
        .env("EVENT_TEXT", what)
        .env("EVENT_PIPELINE", &job.pipeline);
    (text(entry, "title").into(), command)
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
            settings: settings()?,
            jobs,
            saved,
            running: HashMap::new(),
            beside: Beside::new(),
            leaving: HashSet::new(),
            awake: Awake::default(),
            reading: HashSet::new(),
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
                    let is_closed = herdr::close(&[&address]);
                    let _ = sender.send(Message::Closed(address, is_closed));
                });
                false
            }
            Some(None) => false,
            Some(Some(is_closed)) => {
                if !is_closed {
                    let text =
                        "Herdr does not answer, so the tab with what you tried may still be open";
                    self.tell(job, text, "you");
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

    /// Turns a timer on or off. `instead`: the one that the user has changed into it, or has deleted when there is no `key`.
    fn turn(&mut self, command: &Value) -> Result<(), String> {
        let (key, instead) = (text(command, "key"), text(command, "instead"));
        let is_other = !instead.is_empty() && instead != key;
        let before = if is_other {
            self.switches.remove(instead)
        } else {
            self.switches.get(key).cloned()
        };
        let (on, was_on) = (command["on"] == true, before.as_ref().is_some_and(|b| b.on));
        if key.is_empty() || !is_other && on == was_on {
            return Ok(());
        }
        let timer = timers::find(key)?;
        // A changed one waits for its next time. One that was off begins at once if it has `every`.
        let since = if on && !was_on {
            timers::begin(&timer, now())
        } else {
            now()
        };
        let last = before.filter(|_| !is_other).and_then(|b| b.last);
        self.switches.insert(key.into(), Switch { on, last, since });
        if on != was_on {
            let title = format!("timer {}", text(&timer, "hook"));
            let (word, when) = (if on { "on" } else { "off" }, text(&timer, "when"));
            let what = format!("You turned the timer {word}: {when}");
            self.add_event(None, &title, text(&timer, "project"), &what, "you");
        }
        Ok(())
    }

    /// Pulls the hooks of the timers that are due. However many times one has missed, that is one pull.
    fn pull_timers(&mut self) {
        let open = timers::open_projects();
        for timer in self.timetable.clone() {
            let Some(switch) = self.switches.get_mut(text(&timer, "key")) else {
                continue;
            };
            let next = timers::next(&timer, switch, now());
            let repo = text(&timer, "repo");
            if next.is_none_or(|next| now() < next) || !timers::is_open(repo, open.as_deref()) {
                continue;
            }
            (switch.last, switch.since) = (Some(now()), now());
            let with = json::pairs(&timer, "with").into_iter();
            let with = with.map(|(name, v)| (name.into(), v.as_str().unwrap_or("").into()));
            let with = with.collect();
            self.pull(text(&timer, "hook"), repo, &with, "", By::Timer, None);
        }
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

    /// Starts each pipeline of a project that listens to a hook. `job` has pulled it, if one has, and waits for none of them.
    fn pull(
        &mut self,
        hook: &str,
        repo: &str,
        with: &BTreeMap<String, String>,
        title: &str,
        by: By,
        job: Option<&Job>,
    ) {
        let mut say = |text: &str, level: &str| match job {
            Some(job) => self.tell(job, text, level),
            // The job says it itself, and is forgotten with that when it finds nothing.
            None if by == By::Timer && level == "plain" => {}
            None => {
                let project = Path::new(repo).file_name().unwrap_or_default();
                let project = project.to_string_lossy();
                self.add_event(None, &format!("hook {hook}"), &project, text, level);
            }
        };
        let files = match folders::listeners(Path::new(repo), hook) {
            Ok(files) => files,
            Err(why) => return say(&format!("The hook {hook} started nothing: {why}"), "back"),
        };
        if files.is_empty() {
            let level = if by == By::Timer { "back" } else { "plain" };
            say(&format!("The hook {hook}: nothing listens to it"), level);
        }
        let mut jobs = vec![];
        for file in files {
            let name = pipeline::name(&file);
            let start = job::Start {
                file: &file.to_string_lossy(),
                set: with.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
                title,
                by,
                ..job::Start::default()
            };
            match job::make(&start) {
                Ok(mut made) => {
                    made.pulled_by = job.map(|j| j.root.clone());
                    say(&format!("The hook {hook} starts {name}"), "plain");
                    jobs.push(made);
                }
                Err(why) => {
                    let text = format!("The hook {hook} did not start {name}: {why}");
                    say(&text, "back");
                }
            }
        }
        for job in jobs {
            self.begin(job);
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
        for mut job in self.by_age(Status::InLine) {
            // On the disk the last one may still have the place. After a crash both would have it.
            if job
                .is_after(&self.jobs)
                .or(job.is_after(&self.saved))
                .is_some()
            {
                continue;
            }
            job.entered = Some(now());
            job.arrive();
            self.tell_start(&job);
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// Runs the `ended` commands of the jobs that are over, beside the work. The disk knows by now that they are over.
    fn leave(&mut self) {
        let over = self.jobs.values();
        let over = over.filter(|j| j.is_leaving && !j.is_clearing);
        let mut over: Vec<&Job> = over.collect();
        over.sort_by(|a, b| a.since.total_cmp(&b.since)); // a called one ends before its caller
        for job in over {
            if !self.leaving.insert(job.id.clone()) {
                continue; // they are on their way already
            }
            let end = json!(job.status);
            let end = end.as_str().unwrap_or("");
            let commands = job.on.iter();
            let commands = commands
                .filter(|e| e["when"] == "ended" && has(e, "run"))
                .map(|e| command_of(job, e, end))
                .collect();
            self.beside.leave(&job.id, commands);
        }
    }

    /// Asks git how much a run has changed in the copy of the project, and clears up the jobs that are over. Each in a thread of
    /// its own, as git and Herdr may hang. The disk knows by now which jobs are over.
    fn look_after_copies(&mut self) {
        for job in self.jobs.values().filter(|j| j.id == j.root) {
            let is_touched = self.touched.contains(&job.id);
            if job.is_clearing && self.reading.contains(&job.id) {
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
        let file = settings_file();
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

    /// Something has happened in this job: does what its pipeline, and those that called it, have for that in `on`.
    /// `done` and `ended` are only about the job itself, as for its caller the work goes on.
    fn event(&mut self, job: &Job, when: &str, what: &str) {
        let mut next = Some(job.clone());
        while let Some(job) = next {
            for entry in job.on.iter().filter(|e| e["when"] == when) {
                if has(entry, "hook") {
                    let value = |name: &Value| {
                        let value = job.results.get(name.as_str().unwrap_or(""));
                        value.cloned().unwrap_or_default()
                    };
                    let with = json::pairs(entry, "with").into_iter();
                    let with = with
                        .map(|(name, from)| (name.into(), value(from)))
                        .collect();
                    self.pull(
                        text(entry, "hook"),
                        &job.repo,
                        &with,
                        "",
                        By::Hook,
                        Some(&job),
                    );
                } else if when != "ended" {
                    self.beside.add(&job.id, command_of(&job, entry, what));
                } // `leave` runs those, when the disk knows that the job is over
            }
            let is_its_own = when == "done" || when == "ended";
            next = job.caller(&self.jobs).filter(|_| !is_its_own).cloned();
        }
    }

    /// Starts the pipelines that are called, and goes on with the caller when one is over.
    fn calls(&mut self) {
        let mut calling: Vec<Job> = self.jobs.values().cloned().collect();
        calling.retain(|j| j.status == Status::Calling);
        for mut job in calling {
            let step = job.steps[job.at].clone();
            let (id_of_step, title) = (text(&step, "id"), text(&step, "title"));
            match job.child(&self.jobs).cloned() {
                None if job.is_being_cancelled() => self.finish(&mut job, Status::Cancelled),
                None if job.waits_for_copy_of(&self.jobs).is_some() => {}
                None => {
                    let id = job.id_of_child();
                    let file = folders::job_file(&id);
                    let child = if file.exists() {
                        // Its file has to stay as it is, so a new one gets another id.
                        let file = file.display();
                        Err(format!(
                            "It was called already, but the file of that job cannot be read: {file}. An agent of it may still be at work."
                        ))
                    } else {
                        job::call(&job, id.clone())
                    };
                    match child {
                        Ok(child) => {
                            self.tell_start(&child);
                            job.children.insert(id_of_step.into(), id.clone());
                            self.jobs.insert(id, child);
                        }
                        Err(why) => {
                            let ask = format!("{title} could not be called. Try again?");
                            self.stuck(&mut job, &ask, &why);
                        }
                    }
                }
                Some(child) if child.is_over() => {
                    let (outcome, end) = match child.refused {
                        None => (Outcome::Done, "done"),
                        Some(_) => (Outcome::Failed, "did not finish its work"),
                    };
                    job.runs.push(Run {
                        step: id_of_step.into(),
                        outcome,
                        summary: format!("{}: {end}", child.pipeline),
                        start: child.start(),
                        end: child.since,
                        waited: child.waited(&self.jobs),
                        session: String::new(),
                    });
                    if job.is_being_cancelled() {
                        self.finish(&mut job, Status::Cancelled);
                    } else {
                        self.returned(&mut job, &child);
                    }
                }
                Some(_) => {}
            }
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// What the job has called is over. A no, a failure or a cancel there takes the way that the step of the job has for it.
    fn returned(&mut self, job: &mut Job, child: &Job) {
        let step = job.steps[job.at].clone();
        let briefs = child.gives_back().into_iter();
        let briefs: Vec<&str> = briefs
            .filter_map(|name| Some(child.briefs.get(name)?.as_str()))
            .collect();
        job.brief = briefs.join("\n\n");
        let text = child.answer();
        let Some(refusal) = &child.refused else {
            return self.go_on(job, "", text);
        };
        // Who cancels a part of a job has not said that the work before it is bad. So that goes nowhere back by itself.
        let is_cancelled = child.status == Status::Cancelled;
        if has(&step, "else") {
            self.go_on(job, "else", text);
        } else if has(&step, "back") && !is_cancelled {
            self.send_back(job, text, &refusal.short, refusal.by_user);
        } else if job.way_above(&self.jobs).is_some() && !is_cancelled {
            let refusal = Refusal {
                why: text,
                ..refusal.clone()
            };
            self.give_up(job, refusal);
        } else {
            let ask = format!(
                "{} did not finish its work. Go on without it?",
                self::text(&step, "title")
            );
            let mut on = option("on", "Go on");
            on["primary"] = json!(true);
            let options = vec![on, option("again", "Start it again")];
            let said = ("What it says", &*clip(&text, 1500));
            self.card(job, "stuck", &ask, &text, options, said);
        }
    }

    /// A step for the user becomes a card at once and takes no place.
    fn ask(&mut self) {
        let mut asking: Vec<Job> = self.jobs.values().cloned().collect();
        asking.retain(|j| j.status == Status::Queued && j.steps[j.at]["kind"] == "human");
        asking.retain(|j| j.waits_for_copy_of(&self.jobs).is_none());
        for mut job in asking {
            let step = job.steps[job.at].clone();
            let needs = texts(&step, "needs");
            let given = needs.iter().filter_map(|n| Some((n, job.results.get(*n)?)));
            let why: Vec<String> = given.map(|(n, t)| format!("## {n}\n\n{t}")).collect();
            let why = why.join("\n\n");
            let mut said = vec![];
            for s in &job.steps[..job.at] {
                let gives = text(s, "gives");
                // Another one may give the same.
                let is_its = needs.contains(&gives) && job.has_result_of(s);
                if let Some(brief) = job.briefs.get(gives).filter(|_| is_its) {
                    said.push(format!("**{}**\n\n{brief}", text(s, "title")));
                }
            }
            let said = if said.is_empty() {
                clip(&why, 1500)
            } else {
                said.join("\n\n")
            };
            let mut yes = option("yes", "Yes");
            yes["primary"] = json!(true);
            // Without a way of its own the no goes up to a caller that has one.
            let above = job.way_above(&self.jobs).filter(|_| !has(&step, "else"));
            let goes_back = above.is_some_and(|j| has(&j.steps[j.at], "back"));
            let no = if has(&step, "back") || goes_back {
                with_note("no", "No, send it back")
            } else {
                option("no", "No")
            };
            self.card(
                &mut job,
                "ok",
                text(&step, "ask"),
                &why,
                vec![yes, no],
                ("What was done", &said),
            );
            // Before the first run of a command or an agent there is no copy where it could start.
            let can_try = has(&step, "try") && folders::work(&job.root).exists();
            if let Some(card) = &mut job.card {
                card["try"] = json!(can_try);
            }
            self.jobs.insert(job.id.clone(), job);
        }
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
            if self.reading.contains(&job.root) {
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
            Message::Screen(root) => {
                self.reading.remove(&root);
                return;
            }
            Message::Closed(address, is_closed) => {
                self.closing.insert(address, Some(is_closed));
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

    /// The run is over: its thread is not needed any more, and it goes into the list.
    fn close_run(&mut self, job: &mut Job, outcome: Outcome, summary: &str) {
        let Some(run) = self.running.remove(&job.id) else {
            return;
        };
        run.stop.store(true, Ordering::Relaxed);
        job.close_card();
        let step = text(&job.steps[job.at], "id");
        if job.is_by_agent()
            && let Some(tab) = job.tabs.get(step).filter(|t| job.has_its_work(t))
        {
            // Beside the work, as Herdr may not answer.
            self.reading.insert(job.root.clone());
            let (address, root) = (tab.address.clone(), job.root.clone());
            let sender = self.sender.clone();
            std::thread::spawn(move || {
                if let Ok(screen) = herdr::read(&address, 5)
                    && let Ok(mut log) = File::options().append(true).create(true).open(&run.log)
                {
                    let _ = log.write_all(screen.as_bytes());
                }
                let _ = sender.send(Message::Screen(root));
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
            start: job.begun,
            end: now(),
            waited: job.held,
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
        let mut summary: String = text(command, "summary").trim().chars().take(160).collect();
        if summary.is_empty() {
            summary = format!(
                "{}: {}",
                text(&job.steps[job.at], "title"),
                text(command, "outcome")
            );
        }
        self.close_run(job, outcome, &summary);
        job.close_card();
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

    /// Moves a job on whose step has ended so.
    fn over(&mut self, job: &mut Job, answer: Answer) {
        let step = job.steps[job.at].clone();
        let title = text(&step, "title");
        let had_its_work = job.is_at_work();
        job.since = now();
        job.status = Status::Queued;
        match answer.outcome {
            Outcome::Stopped => job.interrupted |= had_its_work,
            Outcome::Limit => {
                self.control.until = now() + self.settings.limit_minutes * 60.0;
                job.interrupted |= had_its_work;
                let text = "The subscription limit is reached, everything waits";
                self.tell(job, text, "back");
            }
            Outcome::Error => {
                job.errors += 1;
                job.interrupted |= had_its_work;
                if job.errors < 2 {
                    let text = format!("{title} broke off, trying once more: {}", answer.summary);
                    self.tell(job, &text, "back");
                } else {
                    let ask = format!("{title} broke off twice. Try again?");
                    self.stuck(job, &ask, &answer.text);
                }
            }
            Outcome::Ask => {
                let mut reply = with_note("reply", "Send the answer");
                reply["primary"] = json!(true);
                let said = ("What it asks about", &*clip(&answer.text, 3000));
                self.card(
                    job,
                    "question",
                    &answer.summary,
                    &answer.text,
                    vec![reply],
                    said,
                );
            }
            Outcome::Failed if has(&step, "back") => {
                self.send_back(job, answer.text, &answer.summary, false);
            }
            Outcome::Failed if has(&step, "else") => {
                self.tell(job, &answer.summary, "back");
                self.go_on(job, "else", answer.text);
            }
            Outcome::Failed if job.way_above(&self.jobs).is_some() => {
                self.tell(job, &answer.summary, "back");
                let refusal = Refusal {
                    why: format!("{title} failed:\n\n{}", answer.text),
                    short: answer.summary,
                    by_user: false,
                };
                self.give_up(job, refusal);
            }
            Outcome::Failed => {
                let ask = format!("{title} did not work out. Try again?");
                self.stuck(job, &ask, &answer.text);
            }
            Outcome::Done => {
                self.tell(job, &answer.summary, "good");
                self.go_on(job, &answer.way, answer.text);
            }
        }
    }

    /// What the user has said to a card.
    fn answer(&mut self, job: &mut Job, option: &Value, note: &str) {
        let step = job.steps[job.at].clone();
        let and = |before: &str| {
            if note.is_empty() {
                String::new()
            } else {
                format!("{before}{note}")
            }
        };
        let said = format!("You: {}{}", text(option, "label"), and(". "));
        self.tell(job, &said, "you");
        if option["choice"] == "go" {
            // The thread asks again if it takes as long once more.
            if let Some(run) = self.running.get(&job.id) {
                run.go.store(true, Ordering::Relaxed);
            }
            return self.attend(job, None);
        }
        let report = text(&json!(job.card), "why").to_string();
        job.close_card();
        match text(option, "choice") {
            "on" => self.go_on(job, "", report),
            "yes" => self.go_on(
                job,
                "",
                format!("The user said yes.{}", and(" They added: ")),
            ),
            "no" => {
                let why = format!("The user said no.{}", and(" They said: "));
                let short = if note.is_empty() { "You said no" } else { note };
                if has(&step, "back") {
                    self.send_back(job, why, short, true);
                } else if has(&step, "else") {
                    self.go_on(job, "else", why);
                } else {
                    let refusal = Refusal {
                        why,
                        short: short.into(),
                        by_user: true,
                    };
                    self.give_up(job, refusal);
                }
            }
            _ => {
                // `again` or `reply`: the step runs once more. A word from the user is a new beginning.
                job.rounds.remove(text(&step, "id"));
                job.errors = 0;
                job.interrupted = false;
                job.reply = if note.is_empty() {
                    "Try again.".into()
                } else {
                    note.into()
                };
                job.arrive();
            }
        }
    }

    /// Cancels a job with all that it calls. It is over when its step has stopped, as that works in the copy of the project.
    fn cancel(&mut self, mut job: Job, note: &str) {
        let title = text(&job.steps[job.at], "title");
        let mut why = format!("The user cancelled it at the step {title}.");
        if !note.is_empty() {
            why += &format!(" They said: {note}");
        }
        let refusal = Refusal {
            why,
            short: "You cancelled it".into(),
            by_user: true,
        };
        // Only the last one of those that are called has a step at work. The others end when what they called has.
        while let Some(child) = job.open_child(&self.jobs).cloned() {
            job.refused = Some(refusal.clone());
            self.jobs.insert(job.id.clone(), job);
            job = child;
        }
        job.refused = Some(refusal);
        job.close_card();
        if let Some(run) = self.running.get(&job.id) {
            run.halt();
            job.status = Status::Working;
        } else if job.status == Status::Waiting {
            job.status = Status::Queued;
        }
        self.jobs.insert(job.id.clone(), job);
    }

    /// Ends the cancelled jobs whose step has stopped. `calls` does it for those that have called another one.
    fn end_cancelled(&mut self) {
        let mut cancelled: Vec<Job> = self.jobs.values().cloned().collect();
        cancelled.retain(|j| {
            j.is_being_cancelled()
                && j.status != Status::Calling
                && !self.running.contains_key(&j.id)
        });
        for mut job in cancelled {
            self.finish(&mut job, Status::Cancelled);
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// The job ends without its work, because of a no or a failure that no step of it has a way for.
    fn give_up(&mut self, job: &mut Job, refusal: Refusal) {
        if !refusal.by_user {
            let step = text(&job.steps[job.at], "id").to_string();
            job.passed.insert(step, "else".into());
        }
        job.refused = Some(refusal);
        self.finish(job, Status::Done);
    }

    /// The step is over with this result, by the way with this word, see `pipeline::ways`.
    fn go_on(&mut self, job: &mut Job, way: &str, result: String) {
        let id = text(&job.steps[job.at], "id");
        let ways = pipeline::ways(&job.steps, job.at);
        let to = ways.iter().find(|(word, _)| *word == way);
        let (_, to) = to.expect("a step is left only by a way of its own");
        let to = job.steps.iter().position(|s| s["id"] == *to);
        job.passed.insert(id.into(), way.into());
        job.keep_result(result);
        self.move_to(job, to.unwrap_or(usize::MAX));
    }

    /// Goes to the step with this index, or ends the job when there is none. What was said about the last step does not count any more.
    fn move_to(&mut self, job: &mut Job, at: usize) {
        job.errors = 0;
        job.interrupted = false;
        job.reply.clear();
        job.brief.clear();
        job.at = at.min(job.steps.len());
        if job.at < job.steps.len() {
            job.unreached.remove(text(&job.steps[job.at], "id"));
            job.arrive();
        } else {
            self.finish(job, Status::Done);
        }
        job.feedback.clear();
    }

    /// The step of the job has failed, or the user has said no there, and it says where that goes back to.
    fn send_back(&mut self, job: &mut Job, mut why: String, short: &str, by_user: bool) {
        let step = job.steps[job.at].clone();
        let (id, title) = (text(&step, "id"), text(&step, "title"));
        let to = text(&step["back"], "to");
        let to = job.steps.iter().position(|s| s["id"] == to);
        let to = to.expect("a valid pipeline goes back to a step of its own");
        // A "no" does not count towards `max`, and all counts begin anew.
        let mut rounds = 0;
        if by_user {
            job.rounds.clear();
        } else {
            rounds = job.rounds.get(id).unwrap_or(&0) + 1;
            job.rounds.insert(id.into(), rounds);
        }
        if !job.reply.is_empty() {
            why += &format!("\n\nThe user added: {}", job.reply);
        }
        let short: String = short.chars().take(200).collect();
        let is_too_often = rounds > step["back"]["max"].as_u64().unwrap_or(0);
        let goes_to = (!is_too_often).then(|| text(&job.steps[to], "id"));
        let back =
            json!({"from": id, "to": goes_to, "why": short, "at": now(), "by_user": by_user});
        job.returns.push(back);
        let times = job.sent_back()[id];
        job.last_return = Some(
            json!({"from": job.at, "to": to, "times": times, "why": short, "text": clip(&why, 8000)}),
        );
        if is_too_often {
            let ask = format!("{title} failed {rounds} times. Try once more?");
            return self.stuck(job, &ask, &why);
        }
        for s in &job.steps[to..] {
            job.passed.remove(text(s, "id"));
        }
        job.forget_after(to);
        // What a command says about its end begins with the title already.
        let what = short.strip_prefix(&format!("{title}: ")).unwrap_or(&short);
        self.event(job, "back", &format!("{title}: {what}"));
        if !by_user {
            let text = format!("{title} sent it back to {}", text(&job.steps[to], "title"));
            self.tell(job, &text, "back");
        }
        job.unreached.insert(id.into());
        self.move_to(job, to);
        job.feedback = why;
    }

    /// The job is over, done or cancelled.
    fn finish(&mut self, job: &mut Job, status: Status) {
        // One that was still in line has not begun, so nothing of it ends.
        let has_begun = job.status != Status::InLine;
        let is_last = |e: &Value| has(e, "run") && (e["when"] == "done" || e["when"] == "ended");
        job.is_leaving = has_begun && job.on.iter().any(is_last);
        job.status = status;
        job.since = now();
        let (what, level) = match (status, &job.refused) {
            (Status::Cancelled, _) => ("was cancelled", "you"),
            (_, Some(r)) if r.by_user => ("is finished: you said no", "you"),
            (_, Some(_)) => ("is finished: it failed", "back"),
            _ => ("is finished", "good"),
        };
        self.tell(job, &format!("{} {what}", job.pipeline), level);
        if status == Status::Done && !job.ends_with_failure() {
            self.event(job, "done", "done");
        }
        let end = if status == Status::Done {
            "done"
        } else {
            "cancelled"
        };
        if has_begun {
            self.event(job, "ended", end);
        }
        if job.parent.is_some() {
            // The copy, the TMPDIR and the tabs belong to the job that the user started.
            return;
        }
        job.is_clearing = true; // `look_after_copies` does it
    }

    /// Asks the user what to do.
    fn stuck(&mut self, job: &mut Job, ask: &str, why: &str) {
        let is_call = job.steps[job.at]["kind"] == "pipeline";
        let mut again = if is_call {
            option("again", "Start it again") // it would not get a note
        } else {
            with_note("again", "Try again")
        };
        again["primary"] = json!(true);
        let said = ("What went wrong", &*clip(why, 1500));
        self.card(job, "stuck", ask, why, vec![again], said);
    }

    /// Makes the job wait for the user. Each card also offers to cancel. `said` is the main part of what they read, with its heading.
    /// The state puts the rest around it, as git may say only later how much has changed.
    fn card(
        &mut self,
        job: &mut Job,
        kind: &str,
        ask: &str,
        why: &str,
        mut options: Vec<Value>,
        said: (&str, &str),
    ) {
        let whole = if job.parent.is_some() {
            &job.pipeline
        } else {
            "the job"
        };
        options.push(option("cancel", &format!("Cancel {whole}")));
        job.status = Status::Waiting;
        job.since = now();
        job.cards += 1;
        job.card = Some(json!({
            "id": job.cards, "kind": kind, "ask": ask, "why": why, "options": options,
            "said": {"title": said.0, "text": said.1},
        }));
        self.tell(job, ask, "you");
        self.event(job, "waiting", ask);
        notice::show(&format!("{}: needs you", job.project), ask);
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
