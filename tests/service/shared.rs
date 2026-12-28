//! What the tests of the service share: the service, its state, starting a job, and the stand-ins for claude and Herdr.

use crate::help::{command, pipeline, run};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Service(pub Child);

impl Drop for Service {
    fn drop(&mut self) {
        self.end("-TERM");
    }
}

impl Service {
    pub fn end(&mut self, signal: &str) {
        if self.0.try_wait().unwrap().is_none() {
            let mut kill = Command::new("kill");
            kill.args([signal, &self.0.id().to_string()]);
            kill.status().unwrap();
        }
        self.0.wait().unwrap();
    }
}

pub fn serve(d: &Path) -> Service {
    serve_with(d, &[])
}

/// The same, with more variables.
pub fn serve_with(d: &Path, more: &[(&str, &Path)]) -> Service {
    Service(serve_command(d, more).spawn().unwrap())
}

pub fn serve_command(d: &Path, more: &[(&str, &Path)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
    command
        .arg("serve")
        .envs(more.iter().copied())
        .env("PIPEFLOWS_HOME", d.join("home"))
        .env("CLAUDECODE", "1")
        // Or its cards show on the desktop of whoever runs the tests.
        .env("PIPEFLOWS_QUIET", "1")
        // A login shell that does not say its PATH. On a Mac that of the real one would come before the stand-ins of a test.
        .env("SHELL", "false")
        // Or it would look for conversations of the real user.
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("XDG_DATA_HOME")
        .stderr(Stdio::null());
    command
}

pub fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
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
pub fn job(d: &Path, id: &str, status: &str) -> Value {
    until(&format!("{id} is {status}"), || {
        let text = fs::read_to_string(d.join("home/state.json")).ok()?;
        let state: Value = serde_json::from_str(&text).expect("never half written");
        let mut jobs = state["jobs"].as_array().unwrap().iter();
        jobs.find(|j| j["id"] == id && j["status"] == status)
            .cloned()
    })
}

/// Runs a command in the folder of the user, and returns what it prints.
pub fn in_shop(d: &Path, run: &str) -> String {
    let mut bash = Command::new("bash");
    bash.args(["-ec", run]).current_dir(d.join("shop"));
    // Not a repo around the tests, should `shop` not be one.
    bash.env("GIT_CEILING_DIRECTORIES", d);
    let done = bash.output().unwrap();
    let why = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{run}: {why}");
    String::from_utf8(done.stdout).unwrap()
}

/// Makes the project a repo, which every job needs. It has no remote.
pub fn make_repo(d: &Path) {
    in_shop(
        d,
        "git init -q -b main; git config user.name t; git config user.email t@t; printf '.pipeflows\n*.ignored\n' > .gitignore; echo one > a.txt; git add .; git commit -qm one",
    );
}

/// Begins a job of a pipeline with these commands. Each needs what the one before gives.
pub fn start(d: &Path, commands: &[&str], more: &[&str]) -> String {
    start_with(d, commands, json!({}), more)
}

/// The same, with a `setup`.
pub fn start_with(d: &Path, commands: &[&str], setup: Value, more: &[&str]) -> String {
    if !d.join("shop/.git").exists() {
        make_repo(d);
    }
    let mut p: Value = serde_json::from_str(&pipeline("p", command("true"))).unwrap();
    if setup != json!({}) {
        p["setup"] = setup;
    }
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

pub fn printed(d: &Path, id: &str, log: &str) -> String {
    fs::read_to_string(d.join(format!("home/logs/{id}/{log}.log"))).unwrap()
}

/// Puts a file beside the copies of the jobs, where their commands look for it.
/// A job is shown as working a moment before the service makes that folder, so it may not be there yet.
pub fn put_beside(d: &Path, name: &str) {
    let work = d.join("home/work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join(name), "").unwrap();
}

pub fn is_alive(pid: &str) -> bool {
    let ps = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
    let state = String::from_utf8(ps.unwrap().stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// The service takes a command and writes its state, long before git gives up.
#[track_caller]
pub fn is_awake(d: &Path) {
    let began = Instant::now();
    assert_eq!(run(d, &["parallel", "3"]).0, 0);
    until("the state shows it", || {
        let state = fs::read_to_string(d.join("home/state.json")).ok()?;
        let state: Value = serde_json::from_str(&state).unwrap();
        (state["maxParallel"] == 3).then_some(())
    });
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[track_caller]
pub fn ends_in_time(service: &mut Service) {
    let began = Instant::now();
    service.end("-TERM");
    let took = began.elapsed();
    assert!(took < Duration::from_secs(15), "{took:?}");
}

/// Gives the user their rights back at the end, also when the test fails, or the folder could not be emptied for the next run.
pub struct Rights<'a>(pub &'a Path);

impl Drop for Rights<'_> {
    fn drop(&mut self) {
        let mut chmod = Command::new("chmod");
        let _ = chmod.args(["-R", "u+w"]).arg(self.0).status();
    }
}

/// Writes pipelines with one input into the project, and starts the first of them.
pub fn start_first(d: &Path, pipelines: &[(&str, Value)]) -> String {
    if !d.join("shop/.git").exists() {
        make_repo(d);
    }
    for (name, steps) in pipelines {
        let p = json!({"name": name, "about": "x", "input": "x", "steps": steps});
        let file = d.join(format!("shop/.pipeflows/{name}.json"));
        fs::write(file, p.to_string()).unwrap();
    }
    let file = format!("shop/.pipeflows/{}.json", pipelines[0].0);
    let (code, out, err) = run(d, &["start", "--file", &file, "it"]);
    assert_eq!(code, 0, "{err}");
    out.trim().into()
}

/// A step that needs the input, with what else it has.
pub fn step(id: &str, more: Value) -> Value {
    let mut step = json!({"id": id, "title": id, "kind": "check", "needs": ["input"], "gives": format!("{id}-out"), "run": "true"});
    for (key, value) in more.as_object().unwrap() {
        step[key] = value.clone();
    }
    step
}

pub fn call(pipeline: &str, more: Value) -> Value {
    let mut step = step(pipeline, more);
    let fields = step.as_object_mut().unwrap();
    fields.remove("needs");
    fields.remove("run");
    step["kind"] = json!("pipeline");
    step["pipeline"] = json!(pipeline);
    step["with"] = json!({"input": "input"});
    step
}

/// The stand-ins of the exam for claude and Herdr. `answers` is what claude does, one for each message that it gets.
pub fn serve_agents(d: &Path, answers: Value) -> Service {
    make_fakes(d, answers);
    serve_fakes(d, &[])
}

pub fn make_fakes(d: &Path, answers: Value) {
    let exam = concat!(env!("CARGO_MANIFEST_DIR"), "/exam");
    let write = "import os, sys; from fakes import FAKE, HERDR\nfor name, text in ('claude', FAKE), ('hc', HERDR):\n  open(name, 'w').write(text); os.chmod(name, 0o755)";
    let mut python = Command::new("python3");
    python.args(["-B", "-c", write]).current_dir(d);
    assert!(python.env("PYTHONPATH", exam).status().unwrap().success());
    fs::write(d.join("queue.json"), answers.to_string()).unwrap();
    let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 3}"#;
    fs::write(d.join("home/settings.json"), settings).unwrap();
}

/// A service that uses these, with more variables.
pub fn serve_fakes(d: &Path, more: &[(&str, &Path)]) -> Service {
    let pipeflows = Path::new(env!("CARGO_BIN_EXE_pipeflows"));
    let fakes: [(&str, &Path); 6] = [
        ("FAKE", d),
        ("HOME", &d.join("me")),
        ("PIPEFLOWS_HC", &d.join("hc")),
        ("PIPEFLOWS_APP", Path::new("true")),
        ("PIPEFLOWS_CLAUDE", &d.join("claude")),
        ("PIPEFLOWS_COMMAND", pipeflows),
    ];
    serve_with(d, &[&fakes, more].concat())
}

pub fn start_agent(d: &Path, inputs: &[&str]) -> String {
    make_repo(d);
    let names: Vec<String> = (0..inputs.len()).map(|i| format!("in-{i}")).collect();
    let what: serde_json::Map<_, _> = names.iter().map(|n| (n.clone(), json!("x"))).collect();
    let step = json!({"id": "a", "title": "A", "kind": "agent", "needs": names, "gives": "x", "do": "work"});
    let p = json!({"name": "p", "about": "x", "inputs": what, "steps": [step]});
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let mut args = vec![
        "start".into(),
        "--file".into(),
        "shop/.pipeflows/p.json".into(),
    ];
    for (name, text) in names.iter().zip(inputs) {
        args.extend(["--set".into(), format!("{name}={text}")]);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = run(d, &args);
    assert_eq!(code, 0, "{err}");
    out.trim().into()
}

/// What claude was told, message by message.
pub fn told(d: &Path) -> Vec<Value> {
    let calls = fs::read_to_string(d.join("calls.jsonl")).unwrap_or_default();
    let calls = calls.lines().map(serde_json::from_str);
    calls.filter_map(Result::ok).collect()
}

/// The processes of all agents that were started, in the order of their tabs.
pub fn agents(d: &Path) -> Vec<String> {
    let tabs = fs::read_dir(d.join("terms")).map_or(0, Iterator::count);
    let pid = |n| {
        let meta = fs::read_to_string(d.join(format!("terms/t{n}/meta"))).unwrap();
        let meta: Value = serde_json::from_str(&meta).unwrap();
        meta["pid"].to_string()
    };
    (1..=tabs).map(pid).collect()
}

/// Ends the agents of a test, also when it fails.
pub struct Agents<'a>(pub &'a Path);

impl Drop for Agents<'_> {
    fn drop(&mut self) {
        for pid in agents(self.0) {
            let mut kill = Command::new("kill");
            let _ = kill.args(["-KILL", &pid]).stderr(Stdio::null()).status();
        }
    }
}

/// The pipeline `outer` calls `inner`, whose only step is an agent.
pub fn write_caller(d: &Path) {
    make_repo(d);
    let inner = json!({"id": "a", "title": "A", "kind": "agent", "needs": ["input"], "gives": "x", "do": "work"});
    let call = json!({"id": "sub", "title": "Sub", "kind": "pipeline", "pipeline": "inner", "with": {"input": "input"}, "gives": "y"});
    for (name, step) in [("inner", inner), ("outer", call)] {
        let p = json!({"name": name, "about": "x", "input": "x", "steps": [step]});
        let file = d.join(format!("shop/.pipeflows/{name}.json"));
        fs::write(file, p.to_string()).unwrap();
    }
}

/// A step that an agent does.
pub fn by_agent(id: &str, gives: &str, more: Value) -> Value {
    let mut step = step(id, more);
    step.as_object_mut().unwrap().remove("run");
    step["kind"] = json!("agent");
    step["do"] = json!("work");
    step["gives"] = json!(gives);
    step
}

/// What the user reads on the card of the job.
pub fn card_text(d: &Path, id: &str) -> String {
    job(d, id, "waiting");
    let text = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&text).unwrap();
    let cards = state["cards"].as_array().unwrap();
    let card = cards.iter().find(|c| c["job"] == id).unwrap();
    card["brief"].as_str().unwrap().into()
}

pub fn is_told(d: &Path, times: usize) {
    until("the agent is told", || {
        (told(d).len() == times).then_some(())
    });
}

/// The texts of the feed with this level, the newest first.
pub fn feed(d: &Path, level: &str) -> Vec<String> {
    let text = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&text).unwrap();
    let mut feed = state["feed"].as_array().unwrap().clone();
    feed.retain(|e| e["level"] == level);
    let texts = feed.iter().map(|e| e["text"].as_str().unwrap().into());
    texts.collect()
}
