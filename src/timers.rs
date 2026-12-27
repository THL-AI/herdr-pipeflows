//! `timers.json`: the list of the timers of a project, which of them are on here, and when they are due.

use crate::folders;
use crate::job::now;
use crate::json::{self, fits, has, is_name, is_text, list, pairs, text, unknown};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

/// The times of day in `at`, the earliest first.
fn times(t: &Value) -> Vec<&str> {
    let mut times = json::texts(t, "at");
    times.extend(t["at"].as_str());
    times.sort();
    times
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
    let mut times = times(t);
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

/// Whether a timer is on here. The file cannot say it, as it may come with the project.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Switch {
    pub on: bool,
    /// When it last pulled.
    pub last: Option<f64>,
    /// Its next time is the first one after this.
    pub since: f64,
}

fn switches_file() -> PathBuf {
    folders::home().join("timers.json")
}

/// The timers that were turned on or off here, by key.
pub fn switches() -> Result<BTreeMap<String, Switch>, String> {
    let all = json::read_or(&switches_file(), json!({}))?;
    serde_json::from_value(all).map_err(|e| format!("{}: {e}", switches_file().display()))
}

pub fn keep(switches: &BTreeMap<String, Switch>) -> Result<(), String> {
    json::write(&switches_file(), &json!(switches))
}

/// A short id that holds all that the timer says, so a changed one is a new one. It is the same after every update: FNV-1a.
fn id(timer: &Value) -> String {
    let mut timer = timer.clone();
    timer.sort_all_objects();
    let hash = timer.to_string().bytes().fold(0x811c_9dc5_u32, |hash, b| {
        (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:08x}")
}

fn key(folder: &Path, timer: &Value) -> String {
    format!("{}#{}", folder.join(FILE).display(), id(timer))
}

/// Every timer of every known project, as in the timetable of the state but for what is only known here.
/// A list with a mistake is one entry that says so.
pub fn all() -> Result<Vec<Value>, String> {
    let mut out = vec![];
    for folder in folders::known()? {
        let folder = Path::new(&folder);
        let Some((project, Some(repo))) = folders::project(folder) else {
            continue;
        };
        if !Path::new(&repo).is_dir() {
            continue;
        }
        match read(folder) {
            Err(bad) => {
                let key = folder.join(FILE).display().to_string();
                out.push(json!({"project": project, "repo": repo, "key": key, "error": bad[0]}));
            }
            Ok(timers) => out.extend(timers.iter().map(|t| {
                let mut entry = json!({"project": project, "repo": repo, "key": key(folder, t), "id": id(t), "when": words(t)});
                for (name, value) in t.as_object().into_iter().flatten() {
                    entry[name] = value.clone();
                }
                entry
            })),
        }
    }
    Ok(out)
}

/// The timer with this `id` or `key`.
pub fn find(id: &str) -> Result<Value, String> {
    let mut found = all()?;
    found.retain(|t| !has(t, "error") && (t["id"] == id || t["key"] == id));
    if found.len() > 1 {
        let keys: Vec<&str> = found.iter().map(|t| text(t, "key")).collect();
        let keys = keys.join("\n");
        return Err(format!("Several projects have it. Say which:\n{keys}"));
    }
    found.pop().ok_or(
        "There is no such timer; it may have been changed. `pipeflows timers` shows them all."
            .into(),
    )
}

/// Puts a timer into the list of a folder, at its end or in the place of the one with the key `old`. Without a new one the old
/// one is only taken out. Returns the key of the new one.
pub fn change(folder: &Path, old: Option<&str>, new: Option<&Value>) -> Result<String, String> {
    let wrong = |bad: Vec<String>| format!("{FILE}: {}", bad[0]);
    let mut all = read(folder).map_err(wrong)?;
    if let Some(bad) = new.and_then(|t| problems(t).into_iter().next()) {
        return Err(bad);
    }
    let mut at = all.len();
    if let Some(old) = old {
        let place = all.iter().position(|t| key(folder, t) == old);
        at = place.ok_or("The timer to replace is not in this list.")?;
        all.remove(at);
    }
    if let Some(new) = new {
        if all.contains(new) {
            return Err("There is such a timer already.".into());
        }
        all.insert(at, new.clone());
    }
    json::write(&folder.join(FILE), &json!(all))?;
    Ok(new.map(|t| key(folder, t)).unwrap_or_default())
}

/// `pipeflows timers`.
pub fn for_people() -> Result<String, String> {
    let switches = switches()?;
    let line = |t: &Value| {
        let [project, error, id, when, hook] =
            ["project", "error", "id", "when", "hook"].map(|k| text(t, k));
        if !error.is_empty() {
            return format!("{project}: {FILE}: {error}");
        }
        let is_on = switches.get(text(t, "key")).is_some_and(|s| s.on);
        let on = if is_on { "on " } else { "off" };
        format!("{id}  {on}  {project}  {when}  → {hook}")
    };
    let lines: Vec<String> = all()?.iter().map(line).collect();
    if lines.is_empty() {
        return Ok("No timers.".into());
    }
    Ok(lines.join("\n"))
}

/// The folders of the projects that are open in the window. None: nobody says it, so all count as open.
pub fn open_projects() -> Option<Vec<PathBuf>> {
    let file = folders::home().join("open.json");
    if !file.exists() {
        return None;
    }
    // One that cannot be read opens nothing: better silent than work that nobody wants.
    let all = json::read(&file).unwrap_or_default();
    let all = all.as_array().into_iter().flatten();
    let all = all.filter_map(|f| Path::new(f.as_str()?).canonicalize().ok());
    Some(all.collect())
}

pub fn is_open(repo: &str, open: Option<&[PathBuf]>) -> bool {
    let repo = Path::new(repo).canonicalize();
    open.is_none_or(|open| repo.is_ok_and(|repo| open.contains(&repo)))
}

/// A timer as the state shows it.
pub fn row(timer: &Value, switch: Option<&Switch>, now: f64) -> Value {
    let mut row = timer.clone();
    row["on"] = json!(switch.is_some_and(|s| s.on));
    row["last"] = json!(switch.and_then(|s| s.last));
    row["next"] = json!(switch.and_then(|s| next(timer, s, now)));
    row
}

/// When a timer is due. None: it is off. A time that has passed: it is overdue.
pub fn next(timer: &Value, switch: &Switch, now: f64) -> Option<f64> {
    switch.on.then(|| next_time(timer, switch.since, now))?
}

/// `since` for a timer that is turned on now: one with `every` begins at once, one with `at` at its next time.
pub fn begin(timer: &Value, now: f64) -> f64 {
    now - period(timer).unwrap_or(0.0)
}

/// The seconds of `every`.
fn period(timer: &Value) -> Option<f64> {
    let every = text(timer, "every");
    let (n, unit) = every.split_at_checked(every.len().checked_sub(1)?)?;
    let n: f64 = n.parse().ok()?;
    Some(n * if unit == "h" { 3600.0 } else { 60.0 })
}

fn next_time(timer: &Value, since: f64, now: f64) -> Option<f64> {
    if let Some(period) = period(timer) {
        let due = since + period;
        let [begin, end] = json::texts(timer, "between")[..] else {
            return Some(due);
        };
        let moment = due.max(now);
        let local = local(moment);
        let clock = format!("{:02}:{:02}", local.tm_hour, local.tm_min);
        let clock = clock.as_str();
        let is_within = if begin < end {
            begin <= clock && clock < end
        } else {
            begin <= clock || clock < end // over midnight
        };
        if is_within {
            return Some(due);
        }
        let mut opens = (0..2).map(|days| at(&local, days, begin).0);
        return opens.find(|opens| *opens > moment);
    }
    let days = json::texts(timer, "days");
    let since_day = local(since);
    let times = times(timer);
    // A week later is the same day again, at a time that may have been over on the first one.
    let all = (0..8).flat_map(|day| times.iter().map(move |time| at(&since_day, day, time)));
    let mut fitting = all.filter(|(_, day)| days.is_empty() || days.contains(day));
    fitting
        .find(|(then, _)| *then > since)
        .map(|(then, _)| then)
}

/// A moment by the clock of the computer.
fn local(time: f64) -> libc::tm {
    let time = time as libc::time_t;
    // SAFETY: `tm` is plain data, and both pointers are valid during the call.
    unsafe {
        let mut out: libc::tm = std::mem::zeroed();
        libc::tzset(); // the user may have travelled since the service began
        libc::localtime_r(&time, &mut out);
        out
    }
}

/// So many days after this day at a time like 09:00: when that is, and the day of the week.
fn at(day: &libc::tm, days: i32, time: &str) -> (f64, &'static str) {
    let (hour, minute) = time.split_once(':').unwrap_or_default();
    let mut out = *day;
    out.tm_mday += days;
    out.tm_hour = hour.parse().unwrap_or(0);
    out.tm_min = minute.parse().unwrap_or(0);
    out.tm_sec = 0;
    out.tm_isdst = -1; // whether it is summer time then is for mktime to say
    // SAFETY: the pointer is valid during the call, which also brings the 32nd of a month into order.
    let then = unsafe { libc::mktime(&mut out) };
    (then as f64, DAYS[(out.tm_wday as usize + 6) % 7])
}

/// The date for the title of a job.
pub fn today() -> String {
    let today = local(now());
    format!("{:02}.{:02}", today.tm_mday, today.tm_mon + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A time in December 2026, where the 23rd is a Wednesday.
    fn on(day: i32, time: &str) -> f64 {
        let mut first = local(0.0);
        (first.tm_year, first.tm_mon, first.tm_mday) = (126, 11, 1);
        at(&first, day - 1, time).0
    }

    #[test]
    fn the_next_time_of_the_clock() {
        let once = json!({"at": "09:00"});
        let twice = json!({"at": ["18:00", "13:00"], "days": ["wed", "fri"]});
        let weekly = json!({"at": "09:00", "days": ["wed"]});
        for (timer, since, due) in [
            (&once, on(23, "08:00"), on(23, "09:00")),
            (&once, on(23, "09:00"), on(24, "09:00")),
            (&once, on(31, "09:00"), on(32, "09:00")),
            (&twice, on(23, "08:00"), on(23, "13:00")),
            (&twice, on(23, "13:00"), on(23, "18:00")),
            (&twice, on(23, "18:00"), on(25, "13:00")),
            (&weekly, on(23, "10:00"), on(30, "09:00")),
        ] {
            // However late it is now, it is the first one that was missed.
            let next = next_time(timer, since, on(40, "00:00"));
            assert_eq!(next, Some(due), "{timer} {since}");
        }
    }

    #[test]
    fn every_so_often_but_only_in_its_hours() {
        let always = json!({"every": "30m"});
        assert_eq!(next_time(&always, 1000.0, 9000.0), Some(2800.0));
        assert_eq!(begin(&always, 9000.0), 7200.0);
        let day = json!({"every": "20m", "between": ["09:00", "19:00"]});
        let night = json!({"every": "1h", "between": ["22:00", "06:00"]});
        for (timer, since, now, due) in [
            (&day, on(23, "10:00"), on(23, "10:05"), on(23, "10:20")),
            (&day, on(23, "10:00"), on(23, "12:00"), on(23, "10:20")), // overdue, so now
            (&day, on(23, "18:45"), on(23, "18:50"), on(24, "09:00")),
            (&day, on(23, "18:39"), on(23, "18:50"), on(23, "18:59")),
            (&day, on(23, "15:00"), on(23, "21:00"), on(24, "09:00")), // missed, but its hours are over
            (&day, on(22, "15:00"), on(23, "07:00"), on(23, "09:00")),
            (&night, on(23, "23:30"), on(23, "23:40"), on(24, "00:30")),
            (&night, on(24, "05:30"), on(24, "05:40"), on(24, "22:00")),
            (&night, on(23, "12:00"), on(24, "12:00"), on(24, "22:00")),
        ] {
            assert_eq!(next_time(timer, since, now), Some(due), "{timer} {since}");
        }
    }

    #[test]
    fn the_id_is_about_what_the_timer_says() {
        let one = json!({"every": "5m", "hook": "a", "with": {"x": "1", "y": "2"}});
        let same = json!({"with": {"y": "2", "x": "1"}, "hook": "a", "every": "5m"});
        assert_eq!(id(&one), id(&same));
        // It must never change, or an update would turn all timers off.
        assert_eq!(id(&json!({"every": "5m", "hook": "a"})), "c4c9cc68");
    }
}
