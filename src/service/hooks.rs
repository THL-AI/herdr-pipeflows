//! Hooks, the timers that pull them, and what a pipeline has in `on`.

use super::Service;
use crate::job::{By, Job, Status, now};
use crate::json::{has, text};
use crate::timers::Switch;
use crate::{command, job, json, pipeline, timers};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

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
    /// Turns a timer on or off. `instead`: the one that the user has changed into it, or has deleted when there is no `key`.
    pub(super) fn turn(&mut self, command: &Value) -> Result<(), String> {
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
    pub(super) fn pull_timers(&mut self) {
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

    /// Starts each pipeline of a project that listens to a hook. `job` has pulled it, if one has, and waits for none of them.
    /// A timer starts none whose job of an earlier time is still in line: one is enough, as it looks at the world when it begins.
    pub(super) fn pull(
        &mut self,
        hook: &str,
        repo: &str,
        with: &BTreeMap<String, String>,
        title: &str,
        by: By,
        job: Option<&Job>,
    ) {
        let in_line = if by == By::Timer {
            self.by_age(Status::InLine)
        } else {
            vec![]
        };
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
        let listeners = match job::pulled(hook, Path::new(repo), with, title, by) {
            Ok(listeners) => listeners,
            Err(why) => return say(&format!("The hook {hook} started nothing: {why}"), "back"),
        };
        if listeners.is_empty() {
            let level = if by == By::Timer { "back" } else { "plain" };
            say(&format!("The hook {hook}: nothing listens to it"), level);
        }
        let (mut jobs, mut waiting) = (vec![], vec![]);
        for (file, made) in listeners {
            if let Some(job) = in_line.iter().find(|j| j.waits_for_timer(&file, with)) {
                waiting.push(job.clone().renewed(with));
                continue;
            }
            let name = pipeline::name(&file);
            match made {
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
        for job in waiting {
            self.tell_start(&job); // it is in line no more when its pipeline is not `single` now
            self.jobs.insert(job.id.clone(), job);
        }
    }

    /// Something has happened in this job: does what its pipeline, and those that called it, have for that in `on`.
    /// `done` and `ended` are only about the job itself, as for its caller the work goes on.
    pub(super) fn event(&mut self, job: &Job, when: &str, what: &str) {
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

    /// Runs the `ended` commands of the jobs that are over, beside the work. The disk knows by now that they are over.
    pub(super) fn leave(&mut self) {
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
}
