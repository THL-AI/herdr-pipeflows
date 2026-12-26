//! `pipeflows serve`: the only one that changes jobs. It takes commands from the inbox, runs the steps and writes the state.

use crate::command::{self, Answer, Task};
use crate::job::{Job, Outcome, Run, Status, clip, now};
use crate::{copy, folders, job, json, state};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

/// Set by the signals that end the service.
static ENDING: AtomicBool = AtomicBool::new(false);

const TICK: Duration = Duration::from_millis(500);

pub struct Settings {
    pub max_parallel: u64,
    step_minutes: f64,
}

/// A step that runs now.
pub struct Running {
    pub start: f64,
    pub log: PathBuf,
    stop: Arc<AtomicBool>,
}

struct Service {
    settings: Settings,
    /// Those that are in the state, by id.
    jobs: BTreeMap<String, Job>,
    /// The jobs as they are on the disk.
    saved: BTreeMap<String, Job>,
    running: HashMap<String, Running>,
    feed: Vec<Value>,
    /// What stands in `state.json` but its time, and when it was written.
    shown: (Value, f64),
    sender: Sender<(String, Answer)>,
    answers: Receiver<(String, Answer)>,
}

pub fn serve() -> Result<String, String> {
    let home = folders::home();
    fs::create_dir_all(&home).map_err(|e| format!("cannot make {}: {e}", home.display()))?;
    let lock = File::create(home.join("lock")).map_err(|e| format!("cannot make the lock: {e}"))?;
    lock.try_lock()
        .map_err(|e| format!("a service runs in {} already ({e})", home.display()))?;
    let mut service = Service::load()?;
    extern "C" fn end(_: libc::c_int) {
        ENDING.store(true, Ordering::Relaxed);
    }
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: all that the handler does is to set an atomic.
        unsafe { libc::signal(signal, end as *const () as libc::sighandler_t) };
    }
    let mut result = Ok(());
    while result.is_ok() && !ENDING.load(Ordering::Relaxed) {
        result = service.tick();
    }
    // Commands do not outlive the service. The next one runs their steps again.
    for run in service.running.values() {
        run.stop.store(true, Ordering::Relaxed);
    }
    while !service.running.is_empty() {
        service.settle(Duration::MAX);
    }
    result.and(service.save()).map(|()| String::new())
}

fn settings() -> Result<Settings, String> {
    let file = folders::home().join("settings.json");
    let all = json::read_or(&file, json!({}))?;
    let wrong = |what: &str| format!("{}: {what}", file.display());
    if !all.is_object() {
        return Err(wrong("it must hold an object"));
    }
    let max_parallel = all.get("maxParallel").map_or(Some(1), Value::as_u64);
    let step_minutes = all.get("stepMinutes").map_or(Some(90.0), Value::as_f64);
    Ok(Settings {
        max_parallel: max_parallel
            .filter(|n| (1..=9).contains(n))
            .ok_or(wrong("`maxParallel` must be 1 to 9"))?,
        step_minutes: step_minutes
            .filter(|n| *n > 0.0)
            .ok_or(wrong("`stepMinutes` must be a number above 0"))?,
    })
}

impl Service {
    fn load() -> Result<Service, String> {
        let feed = json::read_or(&folders::home().join("events.json"), json!([]))?;
        let mut jobs = state::jobs();
        state::retain_shown(&mut jobs);
        let saved = jobs.clone();
        for job in jobs.values_mut().filter(|j| j.status == Status::Working) {
            // The service before this one had no time to end well.
            job.status = Status::Queued;
        }
        let (sender, answers) = mpsc::channel();
        Ok(Service {
            settings: settings()?,
            jobs,
            saved,
            running: HashMap::new(),
            feed: feed.as_array().cloned().unwrap_or_default(),
            shown: (Value::Null, 0.0),
            sender,
            answers,
        })
    }

    fn tick(&mut self) -> Result<(), String> {
        let taken = self.inbox();
        self.calls();
        self.launch();
        self.save()?;
        // Only now, or a crash could lose what they said.
        for file in taken {
            fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        self.settle(TICK);
        Ok(())
    }

    /// Does what the commands say, the oldest first, and returns their files.
    fn inbox(&mut self) -> Vec<PathBuf> {
        let files = folders::files(&folders::home().join("inbox"));
        for file in &files {
            let done = json::read(file).and_then(|c| self.obey(&c));
            if let Err(why) = done {
                eprintln!("{}: {why}", file.display());
            }
        }
        files
    }

    fn obey(&mut self, command: &Value) -> Result<(), String> {
        if command["cmd"] != "start" {
            return Err(format!("unknown command {}", command["cmd"]));
        }
        let job: Job = serde_json::from_value(command["job"].clone()).map_err(|e| e.to_string())?;
        if folders::job_file(&job.id).exists() {
            return Ok(()); // taken by a service that crashed before it could remove the command
        }
        let title = json::text(&job.steps[job.at], "title");
        let text = format!("Started {} from {title}", job.pipeline);
        self.tell(&job, &text, "plain");
        self.jobs.insert(job.id.clone(), job);
        Ok(())
    }

    fn tell(&mut self, job: &Job, text: &str, level: &str) {
        let event = json!({"at": now(), "job": job.id, "title": job.title, "project": job.project, "text": text, "level": level});
        self.feed.insert(0, event);
        self.feed.truncate(200);
    }

    /// Starts the pipelines that are called, and goes on with the caller when one is done.
    fn calls(&mut self) {
        let mut calling: Vec<Job> = self.jobs.values().cloned().collect();
        calling.retain(|j| j.status == Status::Calling);
        for mut job in calling {
            let step = job.steps[job.at].clone();
            let (id_of_step, title) = (json::text(&step, "id"), json::text(&step, "title"));
            match job.child(&self.jobs).cloned() {
                None => {
                    // Always the same id, so that a crash between two writes cannot start it twice.
                    let id = format!("{}-{id_of_step}", job.id);
                    match job::call(&job, id.clone()) {
                        Ok(child) => {
                            let text = format!("{title} started, by {}", child.pipeline);
                            self.tell(&child, &text, "plain");
                            job.children.insert(id_of_step.into(), id.clone());
                            self.jobs.insert(id, child);
                        }
                        Err(why) => {
                            let ask = format!("{title} could not be called. Try again?");
                            self.stuck(&mut job, &ask, &why);
                        }
                    }
                }
                Some(child) if child.status == Status::Done => {
                    job.runs.push(Run {
                        step: id_of_step.into(),
                        outcome: Outcome::Done,
                        summary: format!("{}: done", child.pipeline),
                        start: child.created,
                        end: child.since,
                    });
                    self.go_on(&mut job, "", child.answer());
                }
                Some(_) => {}
            }
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// Starts what has a place. What was started first is finished first.
    fn launch(&mut self) {
        let mut queued: Vec<Job> = self.jobs.values().cloned().collect();
        queued.retain(|j| j.status == Status::Queued);
        // A called pipeline is as old as the job that the user started.
        let age = |j: &Job| self.jobs.get(&j.root).unwrap_or(j).created;
        queued.sort_by(|a, b| age(a).total_cmp(&age(b)));
        let free = (self.settings.max_parallel as usize).saturating_sub(self.running.len());
        for mut job in queued.into_iter().take(free) {
            job.status = Status::Working;
            job.since = now();
            let stop = Arc::new(AtomicBool::new(false));
            let run = Running {
                start: job.since,
                log: command::log(&job),
                stop: stop.clone(),
            };
            self.running.insert(job.id.clone(), run);
            let task = Task::new(&job, self.settings.step_minutes, stop);
            let (id, sender) = (job.id.clone(), self.sender.clone());
            std::thread::spawn(move || sender.send((id, task.run())));
            let title = json::text(&job.steps[job.at], "title");
            self.tell(&job, &format!("{title} started"), "plain");
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// Waits so long for a step that is over, and moves its job on.
    fn settle(&mut self, wait: Duration) {
        let Ok((id, answer)) = self.answers.recv_timeout(wait) else {
            return;
        };
        let (Some(run), Some(mut job)) = (self.running.remove(&id), self.jobs.remove(&id)) else {
            return;
        };
        let step = job.steps[job.at].clone();
        let (id_of_step, title) = (json::text(&step, "id"), json::text(&step, "title"));
        job.runs.push(Run {
            step: id_of_step.into(),
            outcome: answer.outcome,
            summary: answer.summary.clone(),
            start: run.start,
            end: now(),
        });
        job.since = now();
        job.status = Status::Queued;
        match answer.outcome {
            Outcome::Stopped => {}
            Outcome::Error => {
                job.errors += 1;
                if job.errors < 2 {
                    let text = format!("{title} broke off, trying once more: {}", answer.summary);
                    self.tell(&job, &text, "back");
                } else {
                    let ask = format!("{title} broke off twice. Try again?");
                    self.stuck(&mut job, &ask, &answer.text);
                }
            }
            Outcome::Failed if json::has(&step, "else") => {
                self.tell(&job, &answer.summary, "back");
                self.go_on(&mut job, "else", answer.text);
            }
            Outcome::Failed => {
                let ask = format!("{title} did not work out. Try again?");
                self.stuck(&mut job, &ask, &answer.text);
            }
            Outcome::Done => {
                self.tell(&job, &answer.summary, "good");
                self.go_on(&mut job, "", answer.text);
            }
        }
        self.jobs.insert(id, job);
    }

    /// The step is over with this result, by its usual way or by `else`, which always leads to the end.
    fn go_on(&mut self, job: &mut Job, way: &str, result: String) {
        let step = &job.steps[job.at];
        let (id, gives) = (json::text(step, "id"), json::text(step, "gives"));
        job.passed.insert(id.into(), way.into());
        job.results.insert(gives.into(), result);
        job.errors = 0;
        job.at = if way == "else" {
            job.steps.len()
        } else {
            job.at + 1
        };
        if job.at < job.steps.len() {
            job.arrive();
        } else {
            self.finish(job);
        }
    }

    fn finish(&mut self, job: &mut Job) {
        job.status = Status::Done;
        job.since = now();
        if job.parent.is_some() {
            // The copy and the TMPDIR belong to the job that the user started.
            self.tell(job, &format!("{} is finished", job.pipeline), "good");
            return;
        }
        self.tell(job, "Finished", "good");
        if copy::remove(&job.id, Path::new(&job.repo)) {
            let text = format!("Its work is kept in {}", folders::work(&job.id).display());
            self.tell(job, &text, "you");
        }
        let tmp = folders::tmp(&job.id);
        if tmp.exists()
            && let Err(e) = fs::remove_dir_all(&tmp)
        {
            eprintln!("{} stays: {e}", tmp.display());
        }
    }

    /// Asks the user what to do. The card has no answers yet, as there is no `answer`.
    fn stuck(&mut self, job: &mut Job, ask: &str, why: &str) {
        job.status = Status::Waiting;
        job.cards += 1;
        job.card = Some(json!({
            "id": job.cards, "kind": "stuck", "ask": ask, "why": why,
            "brief": format!("### What went wrong\n\n{}", clip(why, 1500)), "options": [],
        }));
        self.tell(job, ask, "you");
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
        let view = state::view(&self.jobs, &self.running, &self.feed, &self.settings);
        let is_same = view == self.shown.0;
        if is_same && (0.0..20.0).contains(&(now() - self.shown.1)) {
            return Ok(());
        }
        if !is_same {
            json::write(&folders::home().join("events.json"), &json!(self.feed))?;
        }
        let mut state = view.clone();
        state["time"] = json!(now());
        self.shown = (view, now());
        json::write(&folders::home().join("state.json"), &state)
    }
}
