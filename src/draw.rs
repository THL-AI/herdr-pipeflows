//! The drawing of a valid pipeline: as text for `check`, and as nodes for the panel.

use crate::json::{fits, has, list, text, texts};
use crate::pipeline::{END, inputs, needs, ways};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// The nodes of INTERFACE.md.
pub fn graph(steps: &[Value]) -> Value {
    let places = layout(steps);
    let node = |(i, s): (usize, &Value)| {
        let mut node = json!({
            "id": s["id"], "title": s["title"], "kind": kind(s), "at": places[i],
            "ways": ways(steps, i), "needs": needs(s), "gives": text(s, "gives"),
        });
        for key in ["back", "pipeline", "agent"] {
            if has(s, key) {
                node[key] = s[key].clone();
            }
        }
        node
    };
    steps.iter().enumerate().map(node).collect()
}

/// The kind that is shown: an agent that talks with the user is one of its own.
fn kind(s: &Value) -> &str {
    if s["talk"] == true {
        "talk"
    } else {
        text(s, "kind")
    }
}

/// `[column, row]` of each step. The usual way is the straight one, and where branches meet again they meet on the highest.
fn layout(steps: &[Value]) -> Vec<[usize; 2]> {
    let index: HashMap<&str, usize> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| (text(s, "id"), i))
        .collect();
    let mut places = vec![[0, usize::MAX]; steps.len()];
    places[0] = [0, 0];
    let mut taken = HashSet::new();
    // Every way leads down the list, so all that leads to a step is placed before it.
    for i in 0..steps.len() {
        while !taken.insert(places[i]) {
            places[i][1] += 1;
        }
        let [column, row] = places[i];
        for (n, (_, t)) in ways(steps, i).into_iter().enumerate() {
            if let Some(&t) = index.get(t) {
                let [c, r] = places[t];
                places[t] = [c.max(column + 1), r.min(row + n)];
            }
        }
    }
    places
}

pub fn draw(p: &Value) -> String {
    let steps = list(p, "steps");
    let title = |id: &str| {
        let step = steps.iter().find(|s| s["id"] == id);
        step.map_or("the end", |s| text(s, "title"))
    };
    let mut out = vec![format!("{}: {}", text(p, "name"), text(p, "about"))];
    for (name, what) in inputs(p) {
        out.push(match name {
            "input" => format!("starts with: {what}"),
            _ => format!("starts with {name}: {what}"),
        });
    }
    if has(p, "gives") {
        out.push(format!("gives back: {}", texts(p, "gives").join(", ")));
    }
    let agent = p["agent"].as_str().unwrap_or("claude");
    let mcp = if p["mcp"] == false {
        ", without MCP servers"
    } else {
        ""
    };
    out.push(format!("agent: {agent}{mcp}"));
    if p["single"] == true {
        let asks = steps
            .iter()
            .filter(|s| ["human", "talk"].contains(&kind(s)));
        let asks: Vec<&str> = asks.map(|s| text(s, "title")).collect();
        let held = if asks.is_empty() {
            String::new()
        } else {
            format!(", also while it waits for you at {}", asks.join(", "))
        };
        out.push(format!(
            "one at a time: others wait in line until it is over{held}"
        ));
    }
    if has(p, "setup") {
        let mut does = vec![];
        if has(&p["setup"], "copy") {
            does.push(format!("copies {}", texts(&p["setup"], "copy").join(", ")));
        }
        if has(&p["setup"], "run") {
            does.push(format!("runs {}", shown(text(&p["setup"], "run"))));
        }
        out.push(format!("before the first step: {}", does.join(", then ")));
    }
    if has(p, "hook") {
        out.push(format!("starts by the hook: {}", text(p, "hook")));
    }
    out.push(String::new());
    for i in 0..steps.len() {
        out.extend(draw_step(steps, i, title));
    }
    if has(p, "on") {
        out.push(String::new());
    }
    for e in list(p, "on") {
        let when = match text(e, "when") {
            "started" => "a called pipeline starts",
            "waiting" => "something waits for you",
            "back" => "something is sent back",
            "done" => "it is finished",
            _ => "it is over, finished or cancelled",
        };
        let mut does = match e["hook"].as_str() {
            Some(hook) => format!("pulls the hook {hook}"),
            None => format!("runs: {}", start(&shown(text(e, "run")), 80)),
        };
        if has(e, "title") {
            does = format!("{}, {does}", text(e, "title"));
        }
        out.push(format!("  ◆ when {when}: {does}"));
    }
    out.push(String::new());
    out.push("○ agent   ◐ agent that talks with you   ◇ command without AI   ● waits for you   ⇉ chooses a way   ƒ another pipeline".into());
    out.join("\n")
}

fn draw_step<'a>(steps: &'a [Value], i: usize, title: impl Fn(&str) -> &'a str) -> Vec<String> {
    let s = &steps[i];
    let kind = kind(s);
    let (mark, note) = match kind {
        "talk" => ("◐", text(s, "do").to_string()),
        "agent" => ("○", text(s, "do").to_string()),
        "check" => ("◇", format!("runs: {}", shown(text(s, "run")))),
        "human" => ("●", format!("asks you: {}", text(s, "ask"))),
        "pipeline" => {
            let with = needs(s).join(", ");
            ("ƒ", format!("calls {} with {with}", text(s, "pipeline")))
        }
        _ if has(s, "run") => ("⇉", format!("runs: {}", shown(text(s, "run")))),
        _ => ("⇉", text(s, "do").to_string()),
    };
    let note = start(note.trim().lines().next().unwrap_or(""), 90);
    let line = format!("  {mark} {:<24} {note}", text(s, "title"));
    let mut out = vec![line.trim_end().to_string()];
    if has(s, "agent") {
        out.push(format!("    with {}", text(s, "agent")));
    }
    if has(s, "back") {
        let to = title(text(&s["back"], "to"));
        let max = &s["back"]["max"];
        out.push(format!(
            "  ↩ if it fails, back to {to}, at most {max}×, then it asks you"
        ));
    }
    let below = steps.get(i + 1).map_or(END, |s| text(s, "id"));
    for (word, t) in ways(steps, i) {
        let when = match (kind, word) {
            ("route", case) => case,
            (_, "") if t == below => continue,
            (_, "") => "then",
            ("human", _) => "if you say no",
            ("pipeline", _) => "if it fails or is cancelled",
            _ => "if it fails",
        };
        out.push(format!("    {when} → {}", title(t)));
    }
    out
}

fn start(text: &str, characters: usize) -> String {
    text.chars().take(characters).collect()
}

/// The first line of a command that says something, and how many more there are.
fn shown(command: &str) -> String {
    let lines: Vec<&str> = command
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let dull = |l: &str| fits(l, r"(set -|#|\w+\(\) *\{).*");
    let first = lines.iter().find(|l| !dull(l)).or(lines.first());
    let first = first.copied().unwrap_or("");
    match lines.len() {
        0 | 1 => first.to_string(),
        n => format!("{first}  (+{} lines)", n - 1),
    }
}
