//! Pipeline files: whether one is valid by FORMAT.md, and where its steps lead.
//! A pipeline stays the JSON of its file. All public functions but `read` want a valid one.

use crate::json::{
    self, fits, has, is_name, is_text, is_title, list, name_fits, pairs, text, texts, unknown,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const END: &str = "end";
const FORMAT: i64 = 1;
const EVENTS: [&str; 5] = ["started", "waiting", "back", "done", "ended"];
const NAME: &str = "small letters, digits and dashes";

const TOP: &[&str] = &[
    "format", "name", "about", "input", "inputs", "gives", "agent", "mcp", "setup", "single",
    "hook", "steps", "on",
];

/// The fields that a step of this kind may have, or None for an unknown kind.
#[rustfmt::skip]
fn fields(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "agent" => &["id", "title", "kind", "needs", "gives", "do", "skill", "agent", "fresh", "talk", "next", "else", "back"],
        "check" => &["id", "title", "kind", "needs", "gives", "run", "next", "else", "back"],
        "human" => &["id", "title", "kind", "needs", "gives", "ask", "try", "next", "else", "back"],
        "route" => &["id", "title", "kind", "needs", "gives", "to", "do", "run", "skill", "agent"],
        "pipeline" => &["id", "title", "kind", "with", "gives", "pipeline", "next", "else", "back"],
        _ => return None,
    })
}

/// The name of a pipeline by its file.
pub fn name(file: &Path) -> String {
    file.file_stem().unwrap_or_default().display().to_string()
}

/// Reads a pipeline and those that it calls. The error is all that is wrong, at least one line.
pub fn read(file: &Path) -> Result<Value, Vec<String>> {
    read_called(file, &[])
}

fn read_called(file: &Path, callers: &[String]) -> Result<Value, Vec<String>> {
    let p = json::read(file).map_err(|e| vec![e])?;
    let mut bad = problems(&p, &name(file));
    if bad.is_empty() {
        bad = call_problems(&p, file, callers);
    }
    if bad.is_empty() && p["mcp"] == false {
        bad.extend(not_claude(&p, file).map(|a| {
            format!("`mcp` can be turned off only for claude, and this pipeline or one that it calls also runs {a}")
        }));
    }
    if bad.is_empty() { Ok(p) } else { Err(bad) }
}

/// Whether this hook starts the pipeline with this name. Each listens to its own name, and to the one in its `hook`.
pub fn hears(p: &Value, name: &str, hook: &str) -> bool {
    name == hook || p["hook"] == hook
}

/// What a pipeline must be given: name and what it is. `input` is the short way to say that there is one.
pub fn inputs(p: &Value) -> Vec<(&str, &str)> {
    if has(p, "input") {
        return vec![("input", text(p, "input"))];
    }
    let all = pairs(p, "inputs").into_iter();
    all.map(|(name, what)| (name, what.as_str().unwrap_or("")))
        .collect()
}

/// What a step needs. A step that calls a pipeline says it by `with`.
pub fn needs(step: &Value) -> Vec<&str> {
    if step["kind"] != "pipeline" {
        return texts(step, "needs");
    }
    let mut out = vec![];
    for (_, n) in pairs(step, "with") {
        out.extend(n.as_str().filter(|n| !out.contains(n)));
    }
    out
}

/// Where a step can go on to: the word for the way, and an id or END. The first is the usual one.
pub fn ways(steps: &[Value], i: usize) -> Vec<(&str, &str)> {
    let s = &steps[i];
    if s["kind"] == "route" {
        let to = pairs(s, "to").into_iter();
        return to
            .map(|(case, t)| (case, t.as_str().unwrap_or("")))
            .collect();
    }
    let below = steps.get(i + 1).map_or(END, |s| text(s, "id"));
    let next = s["next"].as_str().unwrap_or(below);
    let mut out = vec![("", next)];
    out.extend(s["else"].as_str().map(|t| ("else", t)));
    out
}

/// The steps that surely come from step i on, whichever way a route takes. That one may fail is not looked at.
pub fn certain(steps: &[Value], i: usize) -> Vec<usize> {
    // Of each step what comes from it on, the last step first: ways lead only down.
    let mut from: Vec<HashSet<usize>> = vec![HashSet::new(); steps.len()];
    for n in (i..steps.len()).rev() {
        let mut ways = ways(steps, n);
        if steps[n]["kind"] != "route" {
            ways.truncate(1);
        }
        let after = |(_, t): &(&str, &str)| {
            let to = steps.iter().position(|s| s["id"] == *t);
            to.map_or(HashSet::new(), |t| from[t].clone()) // nothing comes after the end
        };
        let all = ways.iter().map(after);
        let mut sure = all.reduce(|a, b| &a & &b).unwrap_or_default();
        sure.insert(n);
        from[n] = sure;
    }
    let mut out: Vec<usize> = from[i].iter().copied().collect();
    out.sort_unstable();
    out
}

/// Whether a result stays when a job goes back to the step with the index `to`: when no step after that one gave it.
/// A step that has not run may give the same name as an earlier one, so it counts which step `giver` was, by its id.
/// Without a known one the names have to tell: it stays when a step up to `to` gives it, or none after.
pub fn stays(steps: &[Value], to: usize, name: &str, giver: Option<&String>) -> bool {
    let giver = giver.and_then(|id| steps.iter().position(|s| text(s, "id") == id));
    let gives = |s: &Value| text(s, "gives") == name;
    match giver {
        Some(i) => i <= to,
        None => steps[..=to].iter().any(gives) || !steps[to + 1..].iter().any(gives),
    }
}

/// Whether an agent does this step, and not a command or the user.
pub fn is_by_agent(step: &Value) -> bool {
    step["kind"] == "agent" || step["kind"] == "route" && !has(step, "run")
}

/// The programs of all agents that a pipeline starts itself, each once.
pub fn agents(p: &Value) -> Vec<&str> {
    let of_all = p["agent"].as_str().unwrap_or("claude");
    let mut out = vec![];
    for s in list(p, "steps") {
        if is_by_agent(s) {
            let command = s["agent"].as_str().unwrap_or(of_all);
            let program = command.split(' ').next().unwrap_or(command);
            if !out.contains(&program) {
                out.push(program);
            }
        }
    }
    out
}

/// An agent that has no switch for MCP servers, in this pipeline or in one that it calls.
fn not_claude(p: &Value, file: &Path) -> Option<String> {
    if let Some(other) = agents(p).into_iter().find(|a| *a != "claude") {
        return Some(other.into());
    }
    list(p, "steps")
        .iter()
        .filter(|s| s["kind"] == "pipeline")
        .find_map(|s| {
            let file = file.with_file_name(format!("{}.json", text(s, "pipeline")));
            not_claude(&json::read(&file).ok()?, &file)
        })
}

fn unknown_fields(names: &[&str]) -> String {
    let names = names.join(", ");
    format!(
        "unknown fields: {names} (a mistake, or this computer needs a newer version of pipeflows)"
    )
}

/// What is wrong in the file itself. What it calls is not looked at.
fn problems(p: &Value, name: &str) -> Vec<String> {
    let one = |why: &str| vec![why.to_string()];
    if !p.is_object() {
        return one("the file must hold one object");
    }
    if name == "timers" {
        return one("a pipeline cannot be called timers: timers.json is the list of the timers");
    }
    // First of all, as a later format may have other rules for everything below.
    if has(p, "format") {
        match p["format"].as_i64() {
            Some(FORMAT) => {}
            Some(n) if n > FORMAT => {
                return vec![format!(
                    "this file has the format {n}, and this computer knows only {FORMAT}. Update pipeflows here"
                )];
            }
            _ => return one("`format` must be a number from 1; without it, it is 1"),
        }
    }
    if has(p, "timer") {
        return one(
            "`timer` is not a part of a pipeline. Give it a `hook`, and put a timer that pulls it into timers.json beside it",
        );
    }

    let mut bad = vec![];
    if p["name"] != name || !name_fits(name) {
        bad.push(format!("`name` must equal the file name: {NAME}"));
    }
    if !is_text(&p["about"]) {
        bad.push("`about` is missing".into());
    }
    let what = pairs(p, "inputs");
    if has(p, "input") && has(p, "inputs") {
        bad.push("either `input` or `inputs`, not both".into());
    } else if has(p, "inputs") {
        if what.is_empty() || !what.iter().all(|(k, v)| name_fits(k) && is_text(v)) {
            bad.push(format!(
                "`inputs` must map a name to what it is; a name is {NAME}"
            ));
        }
    } else if !is_text(&p["input"]) {
        bad.push("`input` is missing".into());
    }
    let extra = unknown(p, TOP);
    if !extra.is_empty() {
        bad.push(unknown_fields(&extra));
    }
    if has(p, "agent") && !is_agent(&p["agent"]) {
        bad.push(
            "`agent` must be the command that starts an agent, such as claude or codex".into(),
        );
    }
    for flag in ["mcp", "single"] {
        if has(p, flag) && !p[flag].is_boolean() {
            bad.push(format!("`{flag}` must be true or false"));
        }
    }
    if has(p, "hook") && !is_name(&p["hook"]) {
        bad.push(format!(
            "`hook` must be the name of the hook that starts it: {NAME}"
        ));
    }
    if has(p, "setup") {
        bad.extend(setup_problems(&p["setup"]));
    }
    let steps = list(p, "steps");
    if steps.is_empty() {
        bad.push("`steps` must be a list with at least one step".into());
    }
    for (i, s) in steps.iter().enumerate() {
        let at = place(steps, i);
        let wrong = step_problems(p, i);
        bad.extend(wrong.iter().map(|b| format!("{at}: {b}")));
        if !s.is_object() {
            return bad;
        }
    }
    // The ways can be followed only when each step is right by itself.
    if bad.is_empty() {
        bad = flow_problems(p);
        bad.extend(event_problems(p));
    }
    bad
}

/// How a message names a step.
fn place(steps: &[Value], i: usize) -> String {
    match steps[i]["id"].as_str() {
        Some(id) => format!("step {} ({id})", i + 1),
        None => format!("step {}", i + 1),
    }
}

fn is_agent(x: &Value) -> bool {
    x.as_str()
        .is_some_and(|x| fits(x, "[A-Za-z0-9_./+-]+( [A-Za-z0-9_./:=@+-]+)*"))
}

fn setup_problems(s: &Value) -> Vec<String> {
    if !(has(s, "copy") || has(s, "run")) || !unknown(s, &["copy", "run"]).is_empty() {
        return vec!["`setup` must have `copy`, `run` or both".into()];
    }
    let mut bad = vec![];
    let is_path = |x: &Value| {
        x.as_str().is_some_and(|x| {
            !x.trim_matches(['/', '.', ' ']).is_empty()
                && !x.starts_with(['/', '~'])
                && !x
                    .split('/')
                    .any(|part| ["..", "**", ".git"].contains(&part))
        })
    };
    let copy = list(s, "copy");
    if has(s, "copy") && (copy.is_empty() || !copy.iter().all(is_path)) {
        bad.push("`setup`: `copy` must be a list of files in the project, such as .env or apps/*/.env, without `..`, `**` and `.git`".into());
    }
    if has(s, "run") && !is_text(&s["run"]) {
        bad.push("`setup`: `run` must be a command".into());
    }
    bad
}

/// What is wrong in step i by itself.
fn step_problems(p: &Value, i: usize) -> Vec<String> {
    let steps = list(p, "steps");
    let s = &steps[i];
    if !s.is_object() {
        return vec!["must be an object".into()];
    }
    let mut bad = vec![];
    let earlier: Vec<&str> = steps[..i].iter().map(|s| text(s, "id")).collect();
    let id = text(s, "id");
    if !name_fits(id) || id == END || earlier.contains(&id) {
        bad.push(format!("`id` must be unique, not `{END}`: {NAME}"));
    }
    if !is_title(&s["title"]) {
        bad.push("`title` must be 1 to 24 characters".into());
    }
    let kind = text(s, "kind");
    let Some(allowed) = fields(kind) else {
        bad.push("`kind` must be one of agent, check, human, route, pipeline".into());
        return bad;
    };
    let extra = unknown(s, allowed);
    if !extra.is_empty() {
        bad.push(unknown_fields(&extra));
    }

    let must = match kind {
        "agent" => "do",
        "check" => "run",
        "human" => "ask",
        "pipeline" => "pipeline",
        _ => "to",
    };
    if kind == "route" {
        let is_case = |k: &str| !k.is_empty() && k.trim() == k && !k.contains(['\'', '\r', '\n']);
        let to = pairs(s, "to");
        if to.len() < 2 || !to.iter().all(|(k, v)| is_case(k) && is_text(v)) {
            bad.push(format!(
                "`to` must map at least two cases to the ids of later steps or `{END}`; a case is one line without `'`"
            ));
        }
        if has(s, "do") && has(s, "run") {
            bad.push("either `do`, an agent decides, or `run`, a command prints the case".into());
        }
        if has(s, "agent") && has(s, "run") {
            bad.push("a command decides here, so there is no `agent`".into());
        }
    } else if !is_text(&s[must]) {
        bad.push(format!("a step of the kind {kind} needs `{must}`"));
    }
    for key in ["do", "run", "try"] {
        if key != must && has(s, key) && !is_text(&s[key]) {
            bad.push(format!("`{key}` must be a text"));
        }
    }
    if has(s, "skill")
        && !s["skill"]
            .as_str()
            .is_some_and(|x| fits(x, "[A-Za-z0-9_.:-]+"))
    {
        bad.push("`skill` must be the name of a skill".into());
    }
    if has(s, "agent") && !is_agent(&s["agent"]) {
        bad.push(
            "`agent` must be the command that starts an agent, such as claude --model sonnet"
                .into(),
        );
    }
    for flag in ["fresh", "talk"] {
        if has(s, flag) && !s[flag].is_boolean() {
            bad.push(format!("`{flag}` must be true or false"));
        }
    }
    for way in ["next", "else"] {
        if has(s, way) && !is_text(&s[way]) {
            bad.push(format!("`{way}` must be the id of a later step or `{END}`"));
        }
    }

    if kind == "pipeline" {
        let with = pairs(s, "with");
        if with.is_empty() || !with.iter().all(|(_, n)| is_name(n)) {
            bad.push("`with` must map each input of the pipeline to an input of this one or what earlier steps give".into());
        }
    } else if list(s, "needs").is_empty() || !list(s, "needs").iter().all(is_name) {
        bad.push("`needs` must name inputs or what earlier steps give".into());
    }
    if (kind != "route" || has(s, "gives")) && !is_name(&s["gives"]) {
        bad.push(format!(
            "`gives` must be a short name for the result: {NAME}"
        ));
    } else if inputs(p).iter().any(|(name, _)| s["gives"] == *name) {
        bad.push("`gives` has the name of an input".into());
    }
    if has(s, "back") {
        let back = &s["back"];
        if !back.is_object() || !unknown(back, &["to", "max"]).is_empty() {
            bad.push("`back` holds `to` and `max`".into());
        } else if !back["to"].as_str().is_some_and(|to| earlier.contains(&to)) {
            bad.push("`back.to` must be an earlier step".into());
        } else if !back["max"].as_i64().is_some_and(|n| (1..=10).contains(&n)) {
            bad.push("`back.max` must be 1 to 10; after that the user is asked".into());
        }
        if has(s, "else") {
            bad.push("either `back` or `else`, not both".into());
        }
    }
    bad
}

/// What is wrong in the ways between the steps, each of which is right by itself.
fn flow_problems(p: &Value) -> Vec<String> {
    let steps = list(p, "steps");
    let mut bad = vec![];
    let index: HashMap<&str, usize> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| (text(s, "id"), i))
        .collect();
    let mut entered = HashMap::new(); // the steps that are a way of a route or an else, and of which one
    for (i, s) in steps.iter().enumerate() {
        let at = place(steps, i);
        for (word, t) in ways(steps, i) {
            if t != END && index.get(t).is_none_or(|t| *t <= i) {
                bad.push(format!(
                    "{at}: `{t}` must be a later step or `{END}`; only `back` leads to an earlier one"
                ));
            }
            if s["kind"] == "route" || word == "else" {
                entered.insert(t, format!("{at}, {word}"));
            }
        }
    }
    if !bad.is_empty() {
        return bad;
    }

    // before[i]: the steps on all ways that lead to step i. Ways lead only down, so one pass is enough.
    let mut before: Vec<HashSet<usize>> = vec![HashSet::new(); steps.len()];
    for i in 0..steps.len() {
        for (_, t) in ways(steps, i) {
            if let Some(&t) = index.get(t) {
                let mut more = before[i].clone();
                more.insert(i);
                before[t].extend(more);
            }
        }
    }
    let inputs: Vec<&str> = inputs(p).iter().map(|(name, _)| *name).collect();
    for (i, s) in steps.iter().enumerate() {
        let at = place(steps, i);
        if i > 0 && !before[i].contains(&0) {
            bad.push(format!("{at}: nothing leads to it"));
        }
        if s["kind"] != "route"
            && !has(s, "next")
            && let Some(below) = steps.get(i + 1).map(|s| text(s, "id"))
            && let Some(way) = entered.get(below)
        {
            bad.push(format!(
                "{at}: say `next`. Without it, it runs into `{below}`, which is a way of {way}"
            ));
        }
        for n in needs(s) {
            if !inputs.contains(&n) && !before[i].iter().any(|b| steps[*b]["gives"] == n) {
                bad.push(format!(
                    "{at}: needs `{n}`, but no earlier step gives it on a way that leads here"
                ));
            }
        }
        if let Some(to) = s["back"]["to"].as_str()
            && !before[i].contains(&index[to])
        {
            bad.push(format!(
                "{at}: `back.to` must be an earlier step on a way that leads here"
            ));
        }
        if i > 0
            && s["kind"] == "human"
            && !has(s, "try")
            && steps[i - 1]["talk"] == true
            && needs(s).iter().all(|n| steps[i - 1]["gives"] == *n)
        {
            bad.push(format!("{at}: asks for the same OK twice: the conversation before it already ends with the user's yes"));
        }
    }
    let gives = list(p, "gives");
    let given = |g: &Value| is_name(g) && steps.iter().any(|s| s["gives"] == *g);
    if has(p, "gives") && (gives.is_empty() || !gives.iter().all(given)) {
        bad.push("`gives` must list what steps of this pipeline give".into());
    }
    bad
}

fn event_problems(p: &Value) -> Vec<String> {
    if !has(p, "on") {
        return vec![];
    }
    if list(p, "on").is_empty() {
        return vec!["`on` must be a list with at least one entry".into()];
    }
    let is_known = |n: &Value| {
        is_name(n)
            && (inputs(p).iter().any(|(name, _)| n == name)
                || list(p, "steps").iter().any(|s| s["gives"] == *n))
    };
    let events = EVENTS.join(", ");
    let mut bad = vec![];
    for (i, e) in list(p, "on").iter().enumerate() {
        let at = format!("on {}", i + 1);
        let is_event = EVENTS.contains(&text(e, "when"));
        if has(e, "hook") {
            let with = pairs(e, "with");
            if !is_event || !unknown(e, &["when", "title", "hook", "with"]).is_empty() {
                bad.push(format!(
                    "{at}: a hook holds `when` ({events}), `hook` and maybe `with` and `title`"
                ));
            }
            if !is_name(&e["hook"]) {
                bad.push(format!("{at}: `hook` must be a name: {NAME}"));
            }
            if has(e, "with") && !e["with"].is_object()
                || !with.iter().all(|(k, n)| name_fits(k) && is_known(n))
            {
                bad.push(format!("{at}: `with` must map each parameter of the hook to an input or to what steps give"));
            }
            if has(e, "title") && !is_title(&e["title"]) {
                bad.push(format!("{at}: `title` must be 1 to 24 characters"));
            }
            continue;
        }
        if !is_event || !unknown(e, &["when", "title", "needs", "run"]).is_empty() {
            bad.push(format!("{at}: holds `when` ({events}), `title`, `run` and maybe `needs`, or `hook` in place of `run`"));
        }
        if !is_title(&e["title"]) || !is_text(&e["run"]) {
            bad.push(format!(
                "{at}: needs a `title` of at most 24 characters and a command in `run`"
            ));
        }
        if has(e, "needs") && !e["needs"].is_array() || !list(e, "needs").iter().all(is_known) {
            bad.push(format!("{at}: `needs` must name inputs or what steps give"));
        }
    }
    bad
}

/// The pipelines it calls: there, valid, called with what they need, and not in a circle.
fn call_problems(p: &Value, file: &Path, callers: &[String]) -> Vec<String> {
    let mut above = callers.to_vec();
    above.push(name(file));
    let mut bad = vec![];
    for s in list(p, "steps").iter().filter(|s| s["kind"] == "pipeline") {
        let called = text(s, "pipeline");
        let at = format!("`{}` calls `{called}`", text(s, "id"));
        let target = file.with_file_name(format!("{called}.json"));
        if !name_fits(called) || !target.exists() {
            bad.push(format!(
                "{at}, but there is no such pipeline in this folder"
            ));
            continue;
        }
        if above.iter().any(|a| a == called) {
            let circle = above.join(" → ");
            bad.push(format!(
                "{at}, which leads back to itself: {circle} → {called}"
            ));
            continue;
        }
        match read_called(&target, &above) {
            Err(wrong) => bad.push(format!("{at}, which is not valid: {}", wrong[0])),
            Ok(q) => {
                let wants: Vec<&str> = inputs(&q).iter().map(|(name, _)| *name).collect();
                let with = pairs(s, "with");
                if with.len() != wants.len() || !with.iter().all(|(k, _)| wants.contains(k)) {
                    bad.push(format!(
                        "{at}: `with` must give exactly {}",
                        wants.join(", ")
                    ));
                }
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw;
    use serde_json::json;

    /// Calls `change` with a copy of the value for every place in it, and with the pointer to that place.
    fn everywhere(whole: &Value, at: String, change: &mut impl FnMut(Value, &str)) {
        change(whole.clone(), &at);
        let part = whole.pointer(&at).unwrap();
        let keys: Vec<String> = match part {
            Value::Object(o) => o.keys().cloned().collect(),
            Value::Array(a) => (0..a.len()).map(|i| i.to_string()).collect(),
            _ => vec![],
        };
        for key in keys {
            everywhere(whole, format!("{at}/{key}"), change);
        }
    }

    /// One broken file must not hide all the others in the panel, so nothing in it may cause a panic.
    #[test]
    fn junk_anywhere_does_no_harm() {
        let good = json::parse(include_str!("../format/valid/feature.json")).unwrap();
        assert_eq!(problems(&good, "feature"), [""; 0]);
        let junk = [
            json!(null),
            json!(5),
            json!(true),
            json!(""),
            json!("a b"),
            json!([]),
            json!({}),
            json!([[]]),
            json!([{}]),
            json!(["x", 5]),
            json!({"a": {}}),
            json!("end"),
            json!("build"),
        ];
        let mut refused = 0;
        everywhere(&good, String::new(), &mut |p, at| {
            for x in &junk {
                let mut p = p.clone();
                *p.pointer_mut(at).unwrap() = x.clone();
                if problems(&p, "feature").is_empty() {
                    draw::draw(&p);
                    draw::graph(list(&p, "steps"));
                } else {
                    refused += 1;
                }
            }
        });
        assert!(refused > 1000);
    }

    #[test]
    fn titles_of_events_are_at_most_24_characters_with_their_spaces() {
        let mut p = json::parse(include_str!("../format/valid/feature.json")).unwrap();
        p["on"][0]["title"] = json!(format!("x{}", " ".repeat(24)));
        assert_eq!(problems(&p, "feature").len(), 1);
    }
}
