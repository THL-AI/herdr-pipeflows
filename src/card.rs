//! The text of a card: enough to decide by it alone, on a phone, by somebody who has forgotten the job and sees no code.
//! What the job is about and what was done is written by its agents. What happened on the way and what each answer does
//! is taken from the job and its pipeline, so nobody can get it wrong.

use crate::job::{Job, clip, one_line};
use crate::json::{has, text};
use crate::pipeline::{END, ways};
use serde_json::Value;
use std::collections::BTreeMap;

type Jobs = BTreeMap<String, Job>;

/// The whole card but its question. `said` is its main part, with its heading.
pub fn brief(jobs: &Jobs, job: &Job, options: &[Value], said: (&str, &str)) -> String {
    let answers = options.iter().map(|o| {
        let does = does(jobs, job, text(o, "choice"));
        format!("- **{}**: {does}", text(o, "label"))
    });
    let answers: Vec<String> = answers.collect();
    let parts = [
        ("What this is about", about(job.top(jobs))),
        (said.0, said.1.into()),
        ("What happened until now", until_now(jobs, job)),
        ("What your answer does", answers.join("\n")),
    ];
    let parts = parts.iter().filter(|(_, words)| !words.is_empty());
    let parts: Vec<String> = parts
        .map(|(t, words)| format!("### {t}\n\n{words}"))
        .collect();
    // A bold line right after a list would belong to the last point of it.
    let mut out = parts.join("\n\n").replace("\n**", "\n\n**");
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out
}

/// In the words of an agent, or else what the job was started with.
fn about(top: &Job) -> String {
    if !top.about.is_empty() {
        return top.about.clone();
    }
    let is_made = |name: &str| top.steps.iter().any(|s| text(s, "gives") == name);
    let given = top.results.iter().filter(|(name, _)| !is_made(name));
    let given: Vec<&str> = given.map(|(_, text)| text.trim()).collect();
    let given = given.join("\n").trim().to_string();
    if top.title.contains(&given) {
        return top.title.clone();
    }
    let quote: Vec<String> = clip(&given, 600)
        .lines()
        .map(|l| format!("> {l}"))
        .collect();
    format!(
        "{}\n\nIt was started with:\n\n{}",
        top.title,
        quote.join("\n")
    )
}

/// What happened in this pipeline and in those that called it.
fn until_now(jobs: &Jobs, job: &Job) -> String {
    let mut line = vec![job];
    while let Some(caller) = line[0].caller(jobs) {
        line.insert(0, caller);
    }
    let (mut ran, mut back) = (vec![], vec![]);
    for job in line {
        for s in &job.steps {
            let is_passed = job.passed.contains_key(text(s, "id"));
            if s["kind"] != "human" && is_passed && !job.has_failed(s) {
                ran.push(format!("✓ {}", text(s, "title")));
            }
        }
        // After the last round it goes back nowhere: the user is asked.
        for r in job.returns.iter().filter(|r| r["to"].is_string()) {
            let who = if r["by_user"] == true {
                "You"
            } else {
                title(job, text(r, "from"))
            };
            let (to, why) = (title(job, text(r, "to")), text(r, "why"));
            back.push(format!("- ↩ {who} sent it back to “{to}”: {why}"));
        }
    }
    let mut out = vec![];
    if !ran.is_empty() {
        out.push(format!("- {}", ran.join(" · ")));
    }
    if back.len() > 4 {
        out.push("- …".into());
        back.drain(..back.len() - 4);
    }
    out.extend(back);
    let files = &job.top(jobs).files;
    if !files.is_empty() {
        out.push(format!("- {files}"));
    }
    out.join("\n")
}

fn title<'a>(job: &'a Job, id: &str) -> &'a str {
    let step = job.steps.iter().find(|s| s["id"] == id);
    step.map_or("", |s| text(s, "title"))
}

fn does(jobs: &Jobs, job: &Job, choice: &str) -> String {
    let step = &job.steps[job.at];
    let title_of_it = text(step, "title");
    match choice {
        "yes" | "on" => path(jobs, job, ways(&job.steps, job.at)[0].1),
        "no" => {
            // Without a way of its own the no goes up to a caller that has one.
            let has_way = has(step, "back") || has(step, "else");
            let above = if has_way { None } else { job.way_above(jobs) };
            let to = above.unwrap_or(job);
            let step = &to.steps[to.at];
            if has(step, "back") {
                let to = title(to, text(&step["back"], "to"));
                return format!("back to “{to}” with your reason, and then on from there");
            }
            if !has(step, "else") {
                return without(jobs, job);
            }
            let path = path(jobs, to, text(step, "else"));
            match above {
                Some(_) => format!("{} ends here. Then: {path}", job.pipeline),
                None => path,
            }
        }
        "again" if job.is_by_agent() => {
            format!("“{title_of_it}” is tried again, with what you write, if you write anything")
        }
        "again" => format!("“{title_of_it}” is tried again"),
        "change" => {
            let name = job.typed_input().unwrap_or_default();
            let value = job.results.get(name).map_or("", String::as_str);
            let mut short = one_line(value, 200);
            if value.trim().chars().count() > 200 {
                short += " …";
            }
            format!(
                "“{title_of_it}” is tried again with what you write as “{name}”, and all later steps get that too. Now it is: {short}"
            )
        }
        "reply" => format!("“{title_of_it}” goes on with your answer"),
        "go" => {
            format!(
                "“{title_of_it}” works on, and you are asked again if it takes as long once more"
            )
        }
        // `cancel`
        _ => without(jobs, job),
    }
}

/// What comes when this job is cancelled, or ends with a no that nobody has a way for.
fn without(jobs: &Jobs, job: &Job) -> String {
    let Some(caller) = job.caller(jobs) else {
        return "the job ends here. Nothing that was done is undone".into();
    };
    let (name, step) = (&job.pipeline, &caller.steps[caller.at]);
    if has(step, "else") {
        let path = path(jobs, caller, text(step, "else"));
        return format!("{name} ends here. Then: {path}");
    }
    let title = text(step, "title");
    format!("{name} ends here, and you are asked whether to go on without “{title}”")
}

/// The names of the steps from `to` on, as far as it is sure and the user is not asked again.
fn path<'a>(jobs: &'a Jobs, mut job: &'a Job, mut to: &'a str) -> String {
    const MOST: usize = 6;
    let mut names: Vec<String> = vec![];
    let last = loop {
        if to == END {
            let Some(caller) = job.caller(jobs) else {
                break "the job is finished".into();
            };
            job = caller;
            to = ways(&job.steps, job.at)[0].1;
            continue;
        }
        let at = job.steps.iter().position(|s| s["id"] == to);
        let at = at.expect("a valid pipeline leads to steps of its own");
        let (step, title) = (&job.steps[at], text(&job.steps[at], "title"));
        if step["kind"] == "human" {
            break format!("you are asked again: {title}");
        }
        if step["talk"] == true {
            break format!("a talk with you: {title}");
        }
        if names.len() == MOST {
            break "…".into();
        }
        names.push(title.into());
        if step["kind"] == "route" {
            break "the rest depends on that".into();
        }
        to = ways(&job.steps, at)[0].1;
    };
    names.push(last);
    names.join(" → ")
}
