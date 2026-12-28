//! The way of a job from step to step: what a result, a failure, a "no" and a cancel lead to, as FORMAT.md says.

use super::Service;
use crate::command::Answer;
use crate::job::{Job, Outcome, Refusal, Run, Status, clip, now, one_line};
use crate::json::{has, text, texts};
use crate::{folders, job, notice, pipeline};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

pub(super) fn option(choice: &str, label: &str) -> Value {
    json!({"choice": choice, "label": label})
}

/// One that takes a text.
fn with_note(choice: &str, label: &str) -> Value {
    json!({"choice": choice, "label": label, "note": true})
}

impl Service {
    /// Starts the pipelines that are called, and goes on with the caller when one is over.
    pub(super) fn calls(&mut self) {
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
                        start: child.start().unwrap_or(child.since),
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
    pub(super) fn ask(&mut self) {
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

    /// Moves a job on whose step has ended so.
    pub(super) fn over(&mut self, job: &mut Job, answer: Answer) {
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
    pub(super) fn answer(&mut self, job: &mut Job, option: &Value, note: &str) {
        let step = job.steps[job.at].clone();
        let and = |before: &str| {
            if note.is_empty() {
                String::new()
            } else {
                format!("{before}{note}")
            }
        };
        let input = job.typed_input().filter(|_| option["choice"] == "change");
        let input = input.map(String::from);
        let said = match &input {
            Some(name) => format!("You changed “{name}” to: {}", one_line(note, 200)),
            None => format!("You: {}{}", text(option, "label"), and(". ")),
        };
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
                // `again`, `change` or `reply`: the step runs once more. A word from the user is a new beginning.
                job.rounds.remove(text(&step, "id"));
                job.errors = 0;
                job.interrupted = false;
                job.reply = if note.is_empty() {
                    "Try again.".into()
                } else {
                    note.into()
                };
                if let Some(name) = input {
                    job.change_input(&name, note);
                    job.reply.clear(); // it is no word to an agent
                }
                job.arrive();
            }
        }
    }

    /// Cancels a job with all that it calls. It is over when its step has stopped, as that works in the copy of the project.
    pub(super) fn cancel(&mut self, mut job: Job, note: &str) {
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
    pub(super) fn end_cancelled(&mut self) {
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
        let short = one_line(short, 200);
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
        let has_begun = job.start().is_some();
        job.never_began = !has_begun;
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
        // Only an agent reads a note.
        let mut again = if job.steps[job.at]["kind"] == "pipeline" {
            option("again", "Start it again")
        } else if job.is_by_agent() {
            with_note("again", "Try again")
        } else {
            option("again", "Try again")
        };
        again["primary"] = json!(true);
        let mut options = vec![again];
        if let Some(name) = job.typed_input() {
            options.push(with_note("change", &format!("Change “{name}”")));
        }
        let said = ("What went wrong", &*clip(why, 1500));
        self.card(job, "stuck", ask, why, options, said);
    }

    /// Makes the job wait for the user. Each card also offers to cancel. `said` is the main part of what they read, with its heading.
    /// The state puts the rest around it, as git may say only later how much has changed.
    pub(super) fn card(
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
}
