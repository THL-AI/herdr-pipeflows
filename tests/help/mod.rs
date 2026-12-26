//! What the tests of the commands and of the service share.

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// An empty folder for one test, with a data folder `home` and a project `shop`.
pub fn folder(test: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("home/private/work")).unwrap();
    fs::create_dir_all(d.join("shop/.pipeflows")).unwrap();
    d.canonicalize().unwrap()
}

/// The exit code, and what was printed on both.
pub fn run(d: &Path, args: &[&str]) -> (i32, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_pipeflows"))
        .args(args)
        .current_dir(d)
        .env("PIPEFLOWS_HOME", d.join("home"))
        // The tests may run in the tab of an agent.
        .env_remove("HC_TERMINAL_ID")
        .output()
        .unwrap();
    let text = |x: Vec<u8>| String::from_utf8(x).unwrap();
    (
        done.status.code().unwrap(),
        text(done.stdout),
        text(done.stderr),
    )
}

pub fn pipeline(name: &str, step: Value) -> String {
    let mut s = json!({"id": "a", "title": "A", "gives": "x"});
    for (key, value) in step.as_object().unwrap() {
        s[key] = value.clone();
    }
    json!({"name": name, "about": "x", "input": "x", "steps": [s]}).to_string()
}

pub fn command(run: &str) -> Value {
    json!({"kind": "check", "needs": ["input"], "run": run})
}
