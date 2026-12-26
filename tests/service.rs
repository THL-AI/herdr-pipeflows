//! What the exam does not try of the service: what a command gets and leaves, and how the service ends and comes back.

mod help;

use help::{command, folder, pipeline, run};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Service(Child);

impl Drop for Service {
    fn drop(&mut self) {
        self.end("-TERM");
    }
}

impl Service {
    fn end(&mut self, signal: &str) {
        if self.0.try_wait().unwrap().is_none() {
            let mut kill = Command::new("kill");
            kill.args([signal, &self.0.id().to_string()]);
            kill.status().unwrap();
        }
        self.0.wait().unwrap();
    }
}

fn serve(d: &Path) -> Service {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
    command
        .arg("serve")
        .env("PIPEFLOWS_HOME", d.join("home"))
        .env("CLAUDECODE", "1")
        .stderr(Stdio::null());
    Service(command.spawn().unwrap())
}

fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(20) {
        if let Some(found) = look() {
            return found;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("it did not come to this: {what}");
}

/// The job as the state shows it, as soon as it has this status.
fn job(d: &Path, id: &str, status: &str) -> Value {
    until(&format!("{id} is {status}"), || {
        let text = fs::read_to_string(d.join("home/state.json")).ok()?;
        let state: Value = serde_json::from_str(&text).expect("never half written");
        let mut jobs = state["jobs"].as_array().unwrap().iter();
        jobs.find(|j| j["id"] == id && j["status"] == status)
            .cloned()
    })
}

/// Begins a job of a pipeline with these commands. Each needs what the one before gives.
fn start(d: &Path, commands: &[&str], more: &[&str]) -> String {
    let mut p: Value = serde_json::from_str(&pipeline("p", command("true"))).unwrap();
    p["steps"] = commands
        .iter()
        .enumerate()
        .map(|(i, run)| {
            let needs = if i == 0 { "input".into() } else { format!("out-{}", i - 1) };
            json!({"id": format!("s{i}"), "title": format!("S{i}"), "kind": "check", "needs": [needs], "gives": format!("out-{i}"), "run": run})
        })
        .collect();
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let args = [&["start", "--file", "shop/.pipeflows/p.json"], more].concat();
    let (code, out, err) = run(d, &args);
    assert_eq!(code, 0, "{err}");
    out.trim().into()
}

fn printed(d: &Path, id: &str, log: &str) -> String {
    fs::read_to_string(d.join(format!("home/logs/{id}/{log}.log"))).unwrap()
}

fn is_alive(pid: &str) -> bool {
    let ps = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
    let state = String::from_utf8(ps.unwrap().stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[test]
fn a_command_gets_what_it_needs_and_leaves_nothing() {
    let d = folder("gets");
    let _service = serve(&d);
    let first = "printf 'a\\0b'; echo; pwd; echo \"$TMPDIR\"; touch \"$TMPDIR/x\"; echo \"$PIPEFLOWS_JOB ${CLAUDECODE-none}\"; cat; sleep 60 & echo $! >&2";
    let began = Instant::now();
    let id = start(&d, &[first, "echo \"$IN_OUT_0\""], &["- it's $HOME"]);
    let j = job(&d, &id, "done");
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "nobody waits for the sleep"
    );
    assert_eq!(j["title"], "- it's $HOME");
    assert_eq!(
        (&j["at"], &j["states"]),
        (&json!(2), &json!(["done", "done"]))
    );
    let home = d.join("home");
    let out = printed(&d, &id, "002-s1");
    let lines: Vec<&str> = out.lines().collect();
    let expected = [
        "exit code 0".into(),
        "ab".into(),
        home.join("work").join(&id).display().to_string(),
        home.join("tmp").join(&id).display().to_string(),
        format!("{id} none"),
    ];
    assert_eq!(lines[..5], expected);
    assert!(!is_alive(lines[5]));
    assert!(!home.join("tmp").join(&id).exists());
    assert!(!home.join("work").join(&id).exists());
}

#[test]
fn a_command_that_takes_too_long_ends_with_all_it_has_started() {
    let d = folder("long");
    fs::write(d.join("home/settings.json"), r#"{"stepMinutes": 0.005}"#).unwrap();
    let _service = serve(&d);
    let id = start(
        &d,
        &["sleep 60 & echo $!; (sleep 61 & echo $!); wait"],
        &["x"],
    );
    assert_eq!(job(&d, &id, "waiting")["states"], json!(["wait"]));
    for log in ["001-s0", "002-s0"] {
        let pids = printed(&d, &id, log);
        assert_eq!(pids.lines().count(), 2);
        assert!(!pids.lines().any(is_alive), "{pids}");
    }
}

#[test]
fn a_failure_asks_the_user_and_holds_no_place() {
    let d = folder("failure");
    let _service = serve(&d);
    let bad = start(
        &d,
        &["echo looked; echo it is red > /dev/stderr; exit 3", "true"],
        &["x"],
    );
    let good = start(&d, &["true"], &["x"]);
    job(&d, &good, "done");
    let j = job(&d, &bad, "waiting");
    assert_eq!(j["states"], json!(["wait", ""]));
    assert_eq!(j["results"][0]["text"], "S0: failed. it is red");
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["cards"].as_array().unwrap().len(), 1);
    assert_eq!(state["cards"][0]["why"], "exit code 3\nlooked\nit is red");
}

/// The same as in `the_next_step_gets_what_a_real_run_gives` of the rehearsal.
#[test]
fn a_command_without_output_and_one_ended_by_a_signal() {
    let d = folder("signal");
    let _service = serve(&d);
    let second = "[ \"$IN_OUT_0\" = 'exit code 0' ] && printf '  a\\n'";
    let third = "[ \"$IN_OUT_1\" = $'exit code 0\\n  a' ] && kill -9 $$";
    let id = start(&d, &["true", second, third], &["x"]);
    assert_eq!(job(&d, &id, "waiting")["at"], 2);
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["cards"][0]["why"], "exit code 137");
}

#[test]
fn the_service_ends_and_comes_back() {
    let d = folder("back");
    let first = start(&d, &["echo $$; [ -e ../go ] || sleep 60"], &["x"]);
    let second = start(&d, &["true"], &["x"]);
    let mut service = serve(&d);
    job(&d, &first, "working");
    assert_eq!(job(&d, &second, "queued")["note"], "waits for a free place");
    assert_eq!(run(&d, &["serve"]).0, 1, "only one runs in a folder");
    let pid_in = |log: &str| {
        until("it runs", || {
            let pid = printed(&d, &first, log);
            (!pid.is_empty()).then_some(pid)
        })
    };
    let pid = pid_in("001-s0");

    service.end("-TERM");
    assert!(!is_alive(pid.trim()), "commands do not outlive the service");
    assert_eq!(
        job(&d, &first, "queued")["results"][0]["outcome"],
        "stopped"
    );
    let mut service = serve(&d);
    job(&d, &first, "working");
    let pid = pid_in("002-s0");
    service.end("-KILL");
    // Whoever runs the service (systemd, launchd) has to do this after such an end.
    let mut kill = Command::new("kill");
    kill.args(["-KILL", "--", &format!("-{}", pid.trim())]);
    assert!(kill.status().unwrap().success());

    fs::write(d.join("home/work/go"), "").unwrap();
    let _service = serve(&d);
    job(&d, &second, "done");
    assert_eq!(job(&d, &first, "done")["states"], json!(["done"]));
}

#[test]
fn a_start_in_the_middle_and_what_start_refuses() {
    let d = folder("middle");
    let id = start(
        &d,
        &["exit 1", "echo \"$IN_OUT_0\""],
        &["--from", "s1", "--", "--it"],
    );
    let _service = serve(&d);
    let j = job(&d, &id, "done");
    assert_eq!(
        (&j["from"], &j["states"]),
        (&json!(1), &json!(["skipped", "done"]))
    );
    assert_eq!(printed(&d, &id, "001-s1"), "--it\n");

    let file = "shop/.pipeflows/p.json";
    for (args, code) in [
        (&["--set", "input=a", "b"][..], 1),
        (&["--set", "input"], 2),
        (&["a", "b"], 2),
        (&["--form", "s1"], 2),
    ] {
        let args = [&["start", "--file", file], args].concat();
        assert_eq!(run(&d, &args).0, code, "{args:?}");
    }
    let ask = json!({"kind": "human", "needs": ["input"], "ask": "Fine?"});
    fs::write(d.join(file), pipeline("p", ask)).unwrap();
    let (code, _, err) = run(&d, &["start", "--file", file, "x"]);
    assert_eq!((code, err.contains("kind human")), (1, true), "{err}");
}
