//! `settings.json`: the numbers that the user can set.

use crate::{folders, json};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The numbers of INTERFACE.md, "Settings".
#[derive(Clone, Copy)]
pub struct Settings {
    pub max_parallel: u64,
    pub step_minutes: f64,
    pub silent_minutes: f64,
    pub quiet_seconds: f64,
    pub poll_seconds: f64,
    pub limit_minutes: f64,
}

pub fn file() -> PathBuf {
    folders::home().join("settings.json")
}

pub fn read() -> Result<Settings, String> {
    let file = file();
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
