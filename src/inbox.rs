//! What the commands leave for the service. A command looks whether it makes sense and puts a file into the inbox,
//! so nothing is lost while the service is down.

use crate::command::{NEVER, as_text};
use crate::herdr::{self, Trouble};
use crate::job::{self, By, Job, now, one_line};
use crate::json::{self, list, pairs, text};
use crate::{folders, pipeline, state, tab, timers};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

pub fn send(command: &Value) -> Result<(), String> {
    let time = (now() * 1e6) as u64;
    let name = format!("{time}-{}.json", std::process::id());
    json::write(&folders::home().join("inbox").join(name), command)
}

pub fn the_job(id: &str) -> Result<Job, String> {
    let file = folders::job_file(id);
    if !json::fits(id, "[a-z0-9-]+") || !file.exists() {
        return Err(format!("there is no job {id}"));
    }
    json::read(&file).and_then(job::from_file)
}

/// Refuses in the tab of an agent what only the user may do.
pub fn only_the_user() -> Result<(), String> {
    let Ok(here) = std::env::var("HC_TERMINAL_ID") else {
        return Ok(());
    };
    let is_agent = |j: &Job| j.tabs.values().any(|t| t.address == here);
    if state::jobs().values().any(is_agent) {
        return Err(
            "Only the user does this. Hand in your result, or ask with `hand-in ... ask`.".into(),
        );
    }
    Ok(())
}

/// `pipeflows answer`.
pub fn answer(id: &str, card: &str, choice: &str, note: &str) -> Result<String, String> {
    only_the_user()?;
    let job = the_job(id)?;
    let open = job.card.filter(|c| c["id"].as_u64() == card.parse().ok());
    let open = open.ok_or("This card is already answered.")?;
    if !list(&open, "options").iter().any(|o| o["choice"] == choice) {
        return Err("Not an answer to this card.".into());
    }
    if choice == "change" && note.trim().is_empty() {
        return Err("Write the new text of the input. The card stays open.".into());
    }
    send(&json!({"cmd": "answer", "job": id, "card": open["id"], "choice": choice, "note": note}))?;
    Ok(String::new())
}

/// What `pipeflows hook` says.
pub struct Hook<'a> {
    pub name: &'a str,
    pub repo: &'a str,
    pub set: Vec<(&'a str, &'a str)>,
    pub title: &'a str,
}

/// `pipeflows hook`. Agents and commands of a job may pull one too. It fails when pipelines listen and none of them can start.
pub fn hook(o: &Hook) -> Result<String, String> {
    let repo = folders::repo_around(Path::new(o.repo))?;
    let with = o.set.iter().map(|(k, v)| (k.to_string(), v.to_string()));
    let with: BTreeMap<String, String> = with.collect();
    let listeners = job::pulled(o.name, &repo, &with, o.title, By::Hook)?;
    let job = std::env::var("PIPEFLOWS_JOB").unwrap_or_default();
    // Also when none can start, as the service tells it in the feed.
    send(
        &json!({"cmd": "hook", "hook": o.name, "repo": repo, "with": with, "title": o.title, "job": job}),
    )?;
    let (mut starting, mut others) = (vec![], vec![]);
    for (file, made) in listeners {
        let name = pipeline::name(&file);
        match made {
            Ok(_) => starting.push(name),
            Err(why) => others.push(format!("{name} did not start: {why}")),
        }
    }
    if starting.is_empty() && !others.is_empty() {
        return Err(others.join("\n"));
    }
    let names = match starting.is_empty() {
        true => "nothing".into(),
        false => starting.join(", "),
    };
    others.insert(0, format!("Pulled. Listening: {names}"));
    Ok(others.join("\n"))
}

/// `pipeflows stop`, `continue` and `parallel`.
pub fn to_all(command: &Value) -> Result<String, String> {
    only_the_user()?;
    send(command)?;
    Ok(String::new())
}

/// `pipeflows timer`.
pub fn timer(id: &str, on: bool) -> Result<String, String> {
    only_the_user()?;
    let timer = timers::find(id)?;
    send(&json!({"cmd": "timer", "key": timer["key"], "on": on}))?;
    Ok(String::new())
}

/// `pipeflows timer-save`. `instead`: the id of the timer whose place it takes.
pub fn timer_save(
    file: &Path,
    instead: Option<&str>,
    on: bool,
    timer: &str,
) -> Result<String, String> {
    only_the_user()?;
    let file = folders::whole(file)?;
    folders::repo_of(&file)?; // without one, its hook could not be pulled
    let timer = json::parse(timer).map_err(|why| format!("The timer is no JSON: {why}"))?;
    let old = instead.map(timers::find).transpose()?;
    let old = old.as_ref().map(|t| text(t, "key"));
    let folder = file.parent().unwrap_or(&file);
    let key = timers::change(folder, old, Some(&timer))?;
    folders::remember(folder)?;
    send(&json!({"cmd": "timer", "key": key, "instead": old, "on": on}))?;
    Ok(String::new())
}

/// `pipeflows timer-delete`.
pub fn timer_delete(id: &str) -> Result<String, String> {
    only_the_user()?;
    let timer = timers::find(id)?;
    let key = text(&timer, "key");
    let file = key.rsplit_once('#').map_or(key, |(file, _)| file);
    let folder = Path::new(file).parent().unwrap_or(Path::new(file));
    timers::change(folder, Some(key), None)?;
    send(&json!({"cmd": "timer", "instead": key}))?;
    Ok(String::new())
}

/// `pipeflows cancel`.
pub fn cancel(id: &str) -> Result<String, String> {
    only_the_user()?;
    // The service may not have taken the start yet. It writes the file of the job before it removes the command.
    let mut waiting = folders::files(&folders::home().join("inbox")).into_iter();
    let is_new = waiting.any(|f| json::read(&f).is_ok_and(|c| c["job"]["id"] == id));
    if !is_new && the_job(id)?.is_over() {
        return Err(format!("{id} is over already"));
    }
    send(&json!({"cmd": "cancel", "job": id}))?;
    Ok(String::new())
}

/// `pipeflows log`: a tab with what the last command prints, also while it runs.
pub fn log(id: &str) -> Result<String, String> {
    let job = the_job(id)?;
    let folder = folders::home().join("logs").join(id);
    let logs = std::fs::read_dir(folder).into_iter().flatten().flatten();
    // The names are in the order of the runs.
    let last = logs.map(|f| f.path()).max();
    let last = last.ok_or("Nothing has been printed yet.")?;
    let argv = ["tail", "-n", "+1", "-F", &last.to_string_lossy()].map(String::from);
    open_tab(&job, tab::LOG, "Output", &folders::home(), &argv)
}

/// `pipeflows try`: starts what the card asks the user to look at, in a tab of the job.
pub fn try_it(id: &str) -> Result<String, String> {
    let job = the_job(id)?;
    if job.card.as_ref().is_none_or(|card| card["try"] != true) {
        return Err("This job has no card with something to start.".into());
    }
    let command = text(&job.steps[job.at], "try");
    let after = "bash -c -- \"$0\"; echo; echo 'It has ended. You can close this tab.'; exec bash";
    let argv = ["bash", "-c", after, command].map(String::from);
    let folder = folders::work(&job.root);
    open_tab(&job, tab::TRY, "Try it", &folder, &argv)
}

/// Opens a tab of the job for the user, prints its address and tells it to the service, which closes the tab when the job ends.
/// `which` is `tab::LOG` or `tab::TRY`, and `title` is what the user reads there.
fn open_tab(
    job: &Job,
    which: &str,
    title: &str,
    folder: &Path,
    argv: &[String],
) -> Result<String, String> {
    let names = tab::names(job, which);
    let start = || herdr::start(&names.name, &names.space, &names.id, folder, argv, &NEVER);
    let address = herdr::again(start).map_err(|why| match why {
        Trouble::Away(_) => "Herdr does not answer. Try again in a moment.".into(),
        why => String::from(why),
    })?;
    send(&json!({"cmd": "tab", "job": job.id, "which": which, "address": address}))?;
    // Whoever has asked for the address need not wait for the names.
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{address}").and_then(|()| out.flush());
    let _ = herdr::name(names.space, names.title, names.id, title.into()).join();
    Ok(String::new())
}

/// The input of an agent for the step that it works on, and its job.
fn from_agent(id: &str, ticket: u64) -> Result<(Job, String), String> {
    let job = the_job(id)?;
    if !job.takes(ticket) {
        return Err("This step is over. Stop here.".into());
    }
    let mut input = vec![];
    let read = std::io::stdin().read_to_end(&mut input);
    read.map_err(|e| format!("cannot read the input: {e}"))?;
    let input = as_text(&input).trim().to_string();
    if input.is_empty() {
        return Err("The input is empty.".into());
    }
    Ok((job, input))
}

/// `pipeflows hand-in`. `case`: which way a route takes, or "".
pub fn hand_in(
    id: &str,
    ticket: u64,
    outcome: &str,
    summary: &str,
    case: &str,
) -> Result<String, String> {
    let (job, text) = from_agent(id, ticket)?;
    let step = &job.steps[job.at];
    let mut way = "";
    if step["kind"] == "route" && outcome == "done" {
        let cases: Vec<&str> = pairs(step, "to").iter().map(|(case, _)| *case).collect();
        if !cases.contains(&case) {
            return Err(format!("--case must be one of: {}", cases.join(", ")));
        }
        way = case;
    }
    send(
        &json!({"cmd": "hand-in", "job": id, "ticket": ticket, "outcome": outcome, "way": way, "summary": summary, "text": text}),
    )?;
    Ok("Handed in. Stop here.".into())
}

/// `pipeflows plan`.
pub fn plan(id: &str, ticket: u64) -> Result<String, String> {
    let plan = checklist(&from_agent(id, ticket)?.1);
    if plan.len() < 2 {
        return Err("Write at least two lines like: [ ] item".into());
    }
    send(&json!({"cmd": "plan", "job": id, "ticket": ticket, "plan": plan}))?;
    Ok("Shown. Go on.".into())
}

/// The items of a checklist, each with its mark.
fn checklist(text: &str) -> Vec<(String, String)> {
    let item = |line: &str| {
        let line = line.trim_start().trim_start_matches(['-', '*']);
        let (mark, item) = line.trim_start().strip_prefix('[')?.split_once(']')?;
        let mark = mark.to_lowercase();
        let item = one_line(item, 120);
        ([" ", ">", "x"].contains(&mark.as_str()) && !item.is_empty()).then_some((mark, item))
    };
    text.lines().filter_map(item).collect()
}

/// The parts of what an agent has handed in.
pub struct Parts {
    pub result: String,
    /// What the user reads on a card.
    pub brief: String,
    /// What the whole job is about.
    pub about: String,
}

pub fn parts(command: &Value) -> Parts {
    let mut parts = Parts {
        result: String::new(),
        brief: String::new(),
        about: String::new(),
    };
    let mut part = &mut parts.result;
    for line in text(command, "text").lines() {
        let words = line.trim_matches(['-', ' ']).to_lowercase();
        match words.as_str() {
            "for the user" if line.starts_with("---") => part = &mut parts.brief,
            "what this is about" if line.starts_with("---") => part = &mut parts.about,
            _ => {
                part.push_str(line);
                part.push('\n');
            }
        }
    }
    for part in [&mut parts.result, &mut parts.brief, &mut parts.about] {
        *part = part.trim().into();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checklist_and_the_parts_of_a_result() {
        let plan = checklist("My plan:\n- [X] one\n  [>] two \n[ ]\n[?] x\n[ ] three");
        let plan: Vec<String> = plan.iter().map(|(m, i)| format!("{m}{i}")).collect();
        assert_eq!(plan, ["xone", ">two", " three"]);

        let text = "a\n---\nb\n--- What this is about ---\nthe LED\n--- for the user ---\n- new\n";
        let parts = parts(&json!({"text": text}));
        assert_eq!(parts.result, "a\n---\nb");
        assert_eq!((&*parts.about, &*parts.brief), ("the LED", "- new"));
    }
}
