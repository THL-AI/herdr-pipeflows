//! `timers.json`: the list of the timers of a project.

use crate::json::{self, fits, has, is_name, is_text, list, pairs, text, unknown};
use serde_json::Value;
use std::path::Path;

pub const FILE: &str = "timers.json";
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// The timers in a folder of pipelines, or all that is wrong with them. Without the file there are none.
pub fn read(folder: &Path) -> Result<Vec<Value>, Vec<String>> {
    let file = folder.join(FILE);
    if !file.exists() {
        return Ok(vec![]);
    }
    let Value::Array(all) = json::read(&file).map_err(|e| vec![e])? else {
        return Err(vec!["the file must hold a list".into()]);
    };
    let mut bad = vec![];
    for (i, timer) in all.iter().enumerate() {
        let i = i + 1;
        bad.extend(problems(timer).iter().map(|b| format!("timer {i}: {b}")));
        if all[..i - 1].contains(timer) {
            bad.push(format!("timer {i}: there is the same one above it"));
        }
    }
    if bad.is_empty() { Ok(all) } else { Err(bad) }
}

fn problems(t: &Value) -> Vec<String> {
    let known = ["every", "between", "at", "days", "hook", "with"];
    if !t.is_object() || !unknown(t, &known).is_empty() {
        return vec!["holds `every` and maybe `between`, or `at` and maybe `days`, and `hook` and maybe `with`".into()];
    }
    let mut bad = vec![];
    if has(t, "every") == has(t, "at") {
        bad.push("needs either `every` or `at`".into());
    }
    if has(t, "every") && !fits(text(t, "every"), "[1-9][0-9]{0,3}[mh]") {
        bad.push("`every` must look like 30m or 2h".into());
    }
    let is_time = |x: &Value| {
        x.as_str()
            .is_some_and(|x| fits(x, "([01][0-9]|2[0-3]):[0-5][0-9]"))
    };
    let two_times = list(t, "between").len() == 2 && each_once(&t["between"], is_time);
    if has(t, "between") && (!has(t, "every") || !two_times) {
        bad.push(
            r#"`between` goes with `every` and holds two different times: ["09:00", "19:00"]"#
                .into(),
        );
    }
    if has(t, "at") && !is_time(&t["at"]) && !each_once(&t["at"], is_time) {
        bad.push(
            r#"`at` must look like "09:00", or ["13:00", "18:00"] for several times a day"#.into(),
        );
    }
    let is_day = |x: &Value| x.as_str().is_some_and(|x| DAYS.contains(&x));
    if has(t, "days") && (!has(t, "at") || !each_once(&t["days"], is_day)) {
        let days = DAYS.join(", ");
        bad.push(format!("`days` goes with `at` and lists some of {days}"));
    }
    if !is_name(&t["hook"]) {
        bad.push(
            "`hook` must be the name of the hook it pulls: small letters, digits and dashes".into(),
        );
    }
    let with = pairs(t, "with");
    if has(t, "with") && !t["with"].is_object()
        || !with.iter().all(|(k, v)| json::name_fits(k) && is_text(v))
    {
        bad.push("`with` must map the name of each parameter of the hook to a text".into());
    }
    bad
}

/// A list with at least one entry, all of them right, and none of them twice.
fn each_once(x: &Value, right: impl Fn(&Value) -> bool) -> bool {
    x.as_array().is_some_and(|all| {
        !all.is_empty()
            && all
                .iter()
                .enumerate()
                .all(|(i, x)| right(x) && !all[..i].contains(x))
    })
}

/// When a valid timer pulls, for people.
pub fn words(t: &Value) -> String {
    let every = text(t, "every");
    let hours = match json::texts(t, "between")[..] {
        [begin, end] => format!(", {begin} to {end}"),
        _ => String::new(),
    };
    if let Some(n) = every.strip_suffix('m') {
        return format!("every {n} min{hours}");
    }
    if let Some(n) = every.strip_suffix('h') {
        return format!("every {n} h{hours}");
    }
    let mut times: Vec<&str> = list(t, "at").iter().filter_map(Value::as_str).collect();
    times.extend(t["at"].as_str());
    times.sort();
    let last = times.pop().unwrap_or("");
    let times = if times.is_empty() {
        last.to_string()
    } else {
        format!("{} and {last}", times.join(", "))
    };
    let days = json::texts(t, "days").join(", ");
    let days = if days.is_empty() { "every day" } else { &days };
    format!("{days} at {times}")
}
