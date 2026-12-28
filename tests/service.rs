//! What the exam does not try of the service: what a command gets and leaves, and how the service ends and comes back.

mod help;

use help::{command, folder, pipeline, run};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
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
    serve_with(d, &[])
}

/// The same, with more variables.
fn serve_with(d: &Path, more: &[(&str, &Path)]) -> Service {
    Service(serve_command(d, more).spawn().unwrap())
}

fn serve_command(d: &Path, more: &[(&str, &Path)]) -> Command {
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

fn until<T>(what: &str, look: impl FnMut() -> Option<T>) -> T {
    until_within(20, what, look)
}

/// The same, for what may take longer than the usual.
fn until_within<T>(seconds: u64, what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(seconds) {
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

/// Runs a command in the folder of the user, and returns what it prints.
fn in_shop(d: &Path, run: &str) -> String {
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
fn make_repo(d: &Path) {
    in_shop(
        d,
        "git init -q -b main; git config user.name t; git config user.email t@t; printf '.pipeflows\n*.ignored\n' > .gitignore; echo one > a.txt; git add .; git commit -qm one",
    );
}

/// Begins a job of a pipeline with these commands. Each needs what the one before gives.
fn start(d: &Path, commands: &[&str], more: &[&str]) -> String {
    start_with(d, commands, json!({}), more)
}

/// The same, with a `setup`.
fn start_with(d: &Path, commands: &[&str], setup: Value, more: &[&str]) -> String {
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

fn printed(d: &Path, id: &str, log: &str) -> String {
    fs::read_to_string(d.join(format!("home/logs/{id}/{log}.log"))).unwrap()
}

/// Puts a file beside the copies of the jobs, where their commands look for it.
/// A job is shown as working a moment before the service makes that folder, so it may not be there yet.
fn put_beside(d: &Path, name: &str) {
    let work = d.join("home/work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join(name), "").unwrap();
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
    fs::write(d.join("home/settings.json"), r#"{"stepMinutes": 0.02}"#).unwrap();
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
            // The log is made only after the job is shown as working.
            let log = d.join(format!("home/logs/{first}/{log}.log"));
            fs::read_to_string(log).ok().filter(|t| t.ends_with('\n'))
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

    put_beside(&d, "go");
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
}

/// The line in the feed about work that is kept.
fn kept(d: &Path, id: &str) -> bool {
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    let mut feed = state["feed"].as_array().unwrap().iter();
    let is_said = feed.any(|e| {
        e["job"] == id
            && e["text"]
                .as_str()
                .unwrap()
                .starts_with("Its work is kept in")
    });
    assert_eq!(is_said, d.join("home/work").join(id).exists(), "{id}");
    is_said
}

#[test]
fn work_that_is_on_no_branch_is_kept() {
    let d = folder("kept");
    make_repo(&d);
    // The user has work of their own, and does not want to see new files.
    in_shop(
        &d,
        "git config status.showUntrackedFiles no; git checkout -qb mine; echo mine > a.txt; echo x > new",
    );
    let before = in_shop(
        &d,
        "git status -b --porcelain -uall; git rev-parse HEAD; cat a.txt",
    );
    let _service = serve(&d);
    for (run, is_kept) in [
        ("cat a.txt; echo x > x.ignored", false),
        (
            "git checkout -qb side; echo x > a.txt; git commit -qam x",
            false,
        ),
        ("echo x > other", true),
        ("echo x > a.txt", true),
        ("echo x > a.txt; git commit -qam x", true),
    ] {
        let id = start(&d, &[run], &["x"]);
        job(&d, &id, "done");
        assert_eq!(kept(&d, &id), is_kept, "{run}");
        assert!(!d.join("home/tmp").join(&id).exists());
        if run.starts_with("cat") {
            assert_eq!(printed(&d, &id, "001-s0"), "one\n");
        }
    }
    let after = in_shop(
        &d,
        "git status -b --porcelain -uall; git rev-parse HEAD; cat a.txt",
    );
    assert_eq!(before, after);
    assert_eq!(in_shop(&d, "git show side:a.txt"), "x\n");
}

/// So a hook or an alias of git starts the service.
#[test]
fn a_git_that_points_to_the_project_does_no_harm() {
    let d = folder("pointed");
    make_repo(&d);
    let look = "git status -b --porcelain -uall; git rev-parse HEAD; cksum .git/index";
    let before = in_shop(&d, look);
    let git = d.join("shop/.git");
    let _service = serve_with(
        &d,
        &[("GIT_DIR", &git), ("GIT_INDEX_FILE", &git.join("index"))],
    );
    for (run, is_kept) in [
        ("git add .; git rev-parse --show-toplevel", false),
        ("git commit -q --allow-empty -m x", true),
    ] {
        let id = start_with(&d, &[run], json!({"run": "git status"}), &["x"]);
        job(&d, &id, "done");
        assert_eq!(kept(&d, &id), is_kept, "{run}");
        assert_eq!(in_shop(&d, look), before, "{run}");
        if !is_kept {
            let work = d.join("home/work").join(&id);
            assert!(printed(&d, &id, "001-s0").ends_with(&format!("{}\n", work.display())));
        }
    }
}

#[test]
fn a_copy_that_was_cut_short_is_made_anew() {
    let d = folder("short");
    let id = start(&d, &["cat a.txt; git status --short"], &["x"]);
    let work = d.join("home/work").join(&id);
    // As a computer without power leaves it: git knows the copy and holds it locked, and files are missing.
    let work = work.display();
    in_shop(
        &d,
        &format!("git worktree add -q --lock --detach {work}; rm {work}/a.txt"),
    );
    let _service = serve(&d);
    job(&d, &id, "done");
    assert_eq!(printed(&d, &id, "001-s0"), "one\n");
    assert!(!kept(&d, &id));
    assert_eq!(in_shop(&d, "git worktree list").lines().count(), 1);
}

#[test]
fn a_service_that_is_killed_while_a_job_ends_loses_no_work() {
    for is_kept in [true, false] {
        let d = folder(&format!("ends-{is_kept}"));
        let run =
            "ls; until [ -e ../go ]; do sleep 0.05; done; [ ! -e ../keep ] || echo x > work.txt";
        if is_kept {
            put_beside(&d, "keep");
        }
        let id = start(&d, &[run], &["x"]);
        let mut service = serve(&d);
        job(&d, &id, "working");
        let file = d.join(format!("home/jobs/{id}.json"));
        let working = fs::read_to_string(&file).unwrap();
        put_beside(&d, "go");
        job(&d, &id, "done");
        assert_eq!(kept(&d, &id), is_kept);
        service.end("-TERM");

        // As if it was killed before it could write that the job is done.
        fs::write(&file, working).unwrap();
        let work = d.join("home/work").join(&id);
        if !is_kept {
            // And in the middle of removing the copy.
            let work = work.display();
            in_shop(
                &d,
                &format!(
                    "git worktree add -q --detach {work}.old/1; rm {work}.old/1/a.txt; echo '[]' > {work}.json"
                ),
            );
        }
        fs::remove_file(d.join("home/logs").join(&id).join("001-s0.log")).unwrap();
        let _service = serve(&d);
        until("the step has run again", || {
            let text = fs::read_to_string(&file).unwrap();
            text.contains("\"done\"").then_some(())
        });
        job(&d, &id, "done");
        let there = if is_kept {
            "a.txt\nwork.txt\n"
        } else {
            "a.txt\n"
        };
        assert_eq!(printed(&d, &id, "001-s0"), there);
        assert_eq!(kept(&d, &id), is_kept);
        assert_eq!(work.join("work.txt").exists(), is_kept);
        let copies = in_shop(&d, "git worktree list").lines().count();
        assert_eq!(copies, 1 + usize::from(is_kept));
        assert!(!d.join(format!("home/work/{id}.old")).exists());
    }
}

/// A service whose git hangs in `diff`, `status`, `remove` (of a worktree) or `make` (before it makes one) while there is a file `hang-diff` and so on.
/// It makes a file `hangs-diff` then. `remove` deletes a file of the copy before that.
fn serve_with_slow_git(d: &Path) -> Service {
    serve_with(d, &[("PATH", &slow_git(d))])
}

/// Makes that git. Returns the PATH where it comes first.
fn slow_git(d: &Path) -> PathBuf {
    let real = in_shop(d, "command -v git");
    let script = format!(
        r#"#!/bin/bash
        case "$1 $2" in "diff --shortstat") it=diff;; "status --porcelain") it=status;; "rev-parse --git-common-dir") it=make;; "worktree remove") it=remove;; esac
        if [ -e "{d}/hang-$it" ]; then
          [ $it != remove ] || rm "${{@: -1}}/a.txt"
          touch "{d}/hangs-$it"
          while [ -e "{d}/hang-$it" ]; do sleep 0.05; done
        fi
        exec {real}"#,
        d = d.display(),
        real = format_args!("{} \"$@\"", real.trim()),
    );
    put_git(d, &script)
}

/// Makes this script the git of a service. Returns the PATH where it comes first.
fn put_git(d: &Path, script: &str) -> PathBuf {
    let bin = d.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("git"), script).unwrap();
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()).into()
}

/// The service takes a command and writes its state, long before git gives up.
#[track_caller]
fn is_awake(d: &Path) {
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
fn ends_in_time(service: &mut Service) {
    let began = Instant::now();
    service.end("-TERM");
    let took = began.elapsed();
    assert!(took < Duration::from_secs(15), "{took:?}");
}

#[test]
fn a_git_that_hangs_at_the_end_of_a_run_holds_up_nothing() {
    let d = folder("slow-run");
    make_repo(&d);
    fs::write(d.join("hang-diff"), "").unwrap();
    let mut service = serve_with_slow_git(&d);
    let wait = "until [ -e ../go ]; do sleep 0.05; done";
    let id = start(&d, &["true", wait], &["x"]);
    until("git hangs", || d.join("hangs-diff").exists().then_some(()));
    is_awake(&d);
    until("the job goes on", || {
        (job(&d, &id, "working")["at"] == 1).then_some(())
    });
    ends_in_time(&mut service);
}

#[test]
fn a_git_that_hangs_at_the_end_of_a_job_holds_up_nothing() {
    let d = folder("slow-job");
    make_repo(&d);
    fs::write(d.join("hang-status"), "").unwrap();
    let mut service = serve_with_slow_git(&d);
    let id = start(&d, &["true"], &["x"]);
    until("git hangs", || {
        d.join("hangs-status").exists().then_some(())
    });
    is_awake(&d);
    let other = start(&d, &["true"], &["x"]);
    until("another job runs", || {
        d.join(format!("home/logs/{other}/001-s0.log"))
            .exists()
            .then_some(())
    });
    ends_in_time(&mut service);
    assert_eq!(
        job(&d, &id, "working")["note"],
        "clears up its copy of the project"
    );

    // The next service goes on with that, and does not run the step again.
    fs::remove_file(d.join("hang-status")).unwrap();
    let _service = serve(&d);
    let j = job(&d, &id, "done");
    assert_eq!(j["results"].as_array().unwrap().len(), 1);
    assert!(!kept(&d, &id));
}

/// Git lets nobody check out a branch that is still checked out in the copy of another job.
#[test]
fn what_a_hook_starts_waits_until_the_copy_of_the_job_before_it_is_cleared_up() {
    let d = folder("slow-next");
    make_repo(&d);
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 2}"#).unwrap();
    let write = |name: &str, steps: Value, more: Value| {
        let mut p = json!({"name": name, "about": "x", "input": "x", "steps": steps});
        for (key, value) in more.as_object().unwrap() {
            p[key] = value.clone();
        }
        let file = format!("shop/.pipeflows/{name}.json");
        fs::write(d.join(file), p.to_string()).unwrap();
    };
    let begin = |name: &str| {
        let file = format!("shop/.pipeflows/{name}.json");
        let (code, id, err) = run(&d, &["start", "--file", &file, "feat-1"]);
        assert_eq!(code, 0, "{err}");
        id.trim().to_string()
    };
    let commit = "git checkout -q -b \"$IN_INPUT\"; echo two > a.txt; git commit -qam two";
    let next = json!({"on": [{"when": "done", "hook": "next", "with": {"input": "input"}}]});
    write("first", json!([step("a", json!({"run": commit}))]), next);
    // Whatever its first step is: a command, a question to the user or a call.
    let run_it = "git checkout -q \"$IN_INPUT\" && cat a.txt";
    let ask = json!({"id": "ask", "title": "Ask", "kind": "human", "needs": ["input"], "gives": "ask-out", "ask": "Go on?"});
    let listens = || json!({"hook": "next"});
    write(
        "next",
        json!([step("a", json!({"run": run_it}))]),
        json!({}),
    );
    write("asks", json!([ask]), listens());
    write("calls", json!([call("other", json!({}))]), listens());
    write("other", json!([step("a", json!({}))]), json!({}));

    let state = || -> Value {
        let text = fs::read_to_string(d.join("home/state.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let of = |name: &str| {
        let state = state();
        let mut jobs = state["jobs"].as_array().unwrap().iter();
        jobs.find(|j| j["pipeline"] == name && j["title"] == "feat-1")
            .cloned()
    };
    let all_wait = || {
        for name in ["next", "asks", "calls"] {
            let j = of(name).unwrap();
            let expected = (
                &json!("queued"),
                &json!("waits until the copy of feat-1 is cleared up"),
            );
            assert_eq!((&j["status"], &j["note"]), expected, "{name}");
            assert_eq!(j["children"], json!({}), "{name}");
        }
        assert_eq!(state()["cards"], json!([]));
    };

    fs::write(d.join("hang-remove"), "").unwrap();
    // Hooks are only for the projects that it knows.
    let (code, _, err) = run(&d, &["check", "shop/.pipeflows/first.json"]);
    assert_eq!(code, 0, "{err}");
    let mut service = serve_with_slow_git(&d);
    let first = begin("first");
    until("git hangs", || {
        d.join("hangs-remove").exists().then_some(())
    });
    is_awake(&d);
    all_wait();
    // They take no place, and nobody else waits.
    write(
        "free",
        json!([step("a", json!({"run": "touch ../free"}))]),
        json!({}),
    );
    begin("free");
    until("another job runs", || {
        d.join("home/work/free").exists().then_some(())
    });
    all_wait();

    // The next service knows it too.
    ends_in_time(&mut service);
    fs::remove_file(d.join("hangs-remove")).unwrap();
    let _service = serve_with_slow_git(&d);
    is_awake(&d);
    std::thread::sleep(Duration::from_secs(1));
    all_wait();
    assert_eq!(
        job(&d, &first, "working")["note"],
        "clears up its copy of the project"
    );

    fs::remove_file(d.join("hang-remove")).unwrap();
    job(&d, &first, "done");
    for (name, status) in [("next", "done"), ("asks", "waiting"), ("calls", "done")] {
        let j = until(&format!("{name} is {status}"), || {
            of(name).filter(|j| j["status"] == status)
        });
        if name == "next" {
            assert_eq!(printed(&d, j["id"].as_str().unwrap(), "001-a"), "two\n");
        }
    }
}

/// The same when an agent pulls the hook, in the job that the user started or in a called pipeline.
#[test]
fn what_an_agent_starts_by_a_hook_waits_for_the_copy_too() {
    for first in ["work", "outer"] {
        let d = folder(&format!("slow-next-{first}"));
        let _agents = Agents(&d);
        make_repo(&d);
        let pull = format!(
            "git checkout -q -b feat && echo two > a.txt && git commit -qam two && {} hook next --set input=feat",
            env!("CARGO_BIN_EXE_pipeflows")
        );
        make_fakes(&d, json!([{"sh": pull}]));
        let write = |name: &str, step: Value| {
            let p = json!({"name": name, "about": "x", "input": "x", "steps": [step]});
            let file = d.join(format!("shop/.pipeflows/{name}.json"));
            fs::write(file, p.to_string()).unwrap();
        };
        write("work", by_agent("a", "x", json!({})));
        write("outer", call("work", json!({})));
        let run_it = "git checkout -q \"$IN_INPUT\" && cat a.txt";
        write("next", step("a", json!({"run": run_it})));
        // Hooks are only for the projects that it knows.
        let (code, _, err) = run(&d, &["check", "shop/.pipeflows/work.json"]);
        assert_eq!(code, 0, "{err}");
        fs::write(d.join("hang-remove"), "").unwrap();
        let _service = serve_fakes(&d, &[("PATH", &slow_git(&d))]);
        let file = format!("shop/.pipeflows/{first}.json");
        let (code, id, err) = run(&d, &["start", "--file", &file, "it"]);
        assert_eq!(code, 0, "{err}");
        let id = id.trim();
        until("git hangs", || {
            d.join("hangs-remove").exists().then_some(())
        });
        is_awake(&d); // there is a free place now

        let text = fs::read_to_string(d.join("home/state.json")).unwrap();
        let state: Value = serde_json::from_str(&text).unwrap();
        let find = |list: &str, key: &str, value: &str| {
            let mut all = state[list].as_array().unwrap().iter();
            let found = all.find(|x| x[key] == value).cloned();
            found.unwrap_or_else(|| panic!("no {value} in {text}"))
        };
        let next = find("jobs", "pipeline", "next");
        let expected = (
            &json!("queued"),
            &json!("waits until the copy of it is cleared up"),
        );
        assert_eq!((&next["status"], &next["note"]), expected);
        assert_eq!(state["cards"], json!([]));
        // The feed names the job of the agent, not the one that called it.
        let agent = find("jobs", "pipeline", "work");
        assert_eq!(agent["id"] == id, first == "work");
        let pulled = find("feed", "text", "The hook next starts next");
        assert_eq!(
            (&pulled["job"], &pulled["title"]),
            (&agent["id"], &agent["title"])
        );

        fs::remove_file(d.join("hang-remove")).unwrap();
        let next = next["id"].as_str().unwrap();
        job(&d, next, "done");
        assert_eq!(printed(&d, next, "001-a"), "two\n");
    }
}

#[test]
fn a_git_that_hangs_before_a_step_can_be_stopped() {
    let d = folder("slow-make");
    make_repo(&d);
    fs::write(d.join("hang-make"), "").unwrap();
    let mut service = serve_with_slow_git(&d);
    let id = start(&d, &["true"], &["x"]);
    until("git hangs", || d.join("hangs-make").exists().then_some(()));
    ends_in_time(&mut service);

    fs::write(d.join("home/settings.json"), r#"{"stepMinutes": 0.02}"#).unwrap();
    let _service = serve_with_slow_git(&d);
    let j = job(&d, &id, "waiting");
    let why = j["results"][1]["text"].as_str().unwrap();
    assert!(why.starts_with("git rev-parse in ") && why.ends_with("no answer in 1.2 s"));
}

#[test]
fn a_copy_that_git_does_not_clear_up_in_time() {
    let d = folder("slow-end");
    make_repo(&d);
    // Git gets three seconds.
    fs::write(d.join("home/settings.json"), r#"{"stepMinutes": 0.05}"#).unwrap();
    let _service = serve_with_slow_git(&d);
    let copies = || in_shop(&d, "git worktree list").lines().count();

    fs::write(d.join("hang-status"), "").unwrap();
    let id = start(&d, &["true"], &["x"]);
    job(&d, &id, "done");
    assert!(kept(&d, &id));
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    assert!(state.contains(&format!("{id}, as git did not answer in time")));
    assert!(d.join("home/work").join(&id).join("a.txt").exists());
    assert_eq!(copies(), 2);
    fs::remove_file(d.join("hang-status")).unwrap();

    // One that was stopped halfway is not called whole.
    fs::write(d.join("hang-remove"), "").unwrap();
    let id = start(&d, &["true"], &["x"]);
    job(&d, &id, "done");
    assert!(d.join("hangs-remove").exists());
    assert!(!kept(&d, &id));
    let old = d.join(format!("home/work/{id}.old"));
    assert!(old.join("1/.git").exists() && !old.join("1/a.txt").exists());
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    let said = format!(
        "Leftovers that could not be deleted are in {}.",
        old.display()
    );
    assert!(state.contains(&said));
}

/// Git reads what it knows of all worktrees before it moves or removes one, and gives up when one of them goes meanwhile.
#[test]
fn a_copy_goes_while_git_removes_another_one() {
    let d = folder("both-go");
    make_repo(&d);
    let real = in_shop(&d, "command -v git");
    // Each of the two fails once, in the words of git when that happens.
    let script = format!(
        r#"#!/bin/bash
        if [[ "$1 $2" =~ ^worktree\ (move|remove)$ ]] && mkdir "{d}/failed-$2"; then
          echo "fatal: failed to read .git/worktrees/2/commondir: No such file or directory" >&2
          exit 128
        fi
        exec {real} "$@""#,
        d = d.display(),
        real = real.trim(),
    );
    let path = put_git(&d, &script);
    let _service = serve_with(&d, &[("PATH", &path)]);
    let id = start(&d, &["true"], &["x"]);
    job(&d, &id, "done");
    assert!(d.join("failed-move").exists() && d.join("failed-remove").exists());
    assert_eq!(in_shop(&d, "git worktree list").lines().count(), 1);
    assert!(!kept(&d, &id) && !d.join(format!("home/work/{id}.old")).exists());
}

#[test]
fn a_card_says_how_much_has_changed() {
    let d = folder("counted");
    let _service = serve(&d);
    let id = start(&d, &["echo x > a.txt; exit 1"], &["x"]);
    until("the card says it", || {
        card_text(&d, &id).contains("1 file changed").then_some(())
    });
}

/// Gives the user their rights back at the end, also when the test fails, or the folder could not be emptied for the next run.
struct Rights<'a>(&'a Path);

impl Drop for Rights<'_> {
    fn drop(&mut self) {
        let mut chmod = Command::new("chmod");
        let _ = chmod.args(["-R", "u+w"]).arg(self.0).status();
    }
}

#[test]
fn leftovers_that_cannot_be_deleted_are_told_and_stop_no_new_copy() {
    let d = folder("leftovers");
    let _rights = Rights(&d);
    let read_only = "mkdir -p mod.ignored/a; echo x > mod.ignored/a/f; chmod 555 mod.ignored/a";
    let run = format!("ls; until [ -e ../go ]; do sleep 0.05; done; {read_only}");
    let id = start(&d, &[&run], &["x"]);
    let file = d.join(format!("home/jobs/{id}.json"));
    let old = d.join(format!("home/work/{id}.old"));
    let mut service = serve(&d);
    job(&d, &id, "working");
    let working = fs::read_to_string(&file).unwrap();
    put_beside(&d, "go");
    // The second time as if the service was killed before it could write that the job is done.
    for times in 1..=2 {
        job(&d, &id, "done");
        assert!(!kept(&d, &id));
        let left = old.join(format!("{times}/mod.ignored/a"));
        if times == 1 && !left.exists() {
            let mut user = Command::new("id");
            let user = user.arg("-u").output().unwrap().stdout;
            assert_eq!(user, b"0\n", "only root can delete it");
            return;
        }
        assert!(left.join("f").exists());
        let state = fs::read_to_string(d.join("home/state.json")).unwrap();
        let said = format!(
            "Leftovers that could not be deleted are in {}.",
            old.display()
        );
        assert_eq!(state.matches(&said).count(), times);
        service.end("-TERM");
        assert_eq!(in_shop(&d, "git worktree list").lines().count(), 1);
        if times == 1 {
            fs::write(&file, &working).unwrap();
            fs::remove_file(d.join("home/logs").join(&id).join("001-s0.log")).unwrap();
            service = serve(&d);
            until("the step has run again", || {
                let text = fs::read_to_string(&file).unwrap();
                (!text.contains("\"working\"") && text.contains("\"done\"")).then_some(())
            });
        }
    }
    assert_eq!(printed(&d, &id, "001-s0"), "a.txt\n");
}

/// Gives the project a remote, `d/remote`, and fetches from it once.
fn make_remote(d: &Path) {
    make_repo(d);
    in_shop(
        d,
        "git clone -q --bare . ../remote; git remote add origin ../remote; git fetch -q; git remote set-head origin --auto > /dev/null",
    );
}

#[test]
fn a_remote_that_hangs_holds_up_nobody_else() {
    let d = folder("hangs");
    make_remote(&d);
    in_shop(
        &d,
        "git config remote.origin.uploadpack \"echo x >> '$PWD/../fetches'; sleep 60; false\"",
    );
    let fetches = || {
        let text = fs::read_to_string(d.join("fetches")).unwrap_or_default();
        text.lines().count()
    };
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 2}"#).unwrap();
    let hanging = start(&d, &["true"], &["x"]);
    let mut service = serve(&d);
    until("it fetches", || (fetches() == 1).then_some(()));
    // Another project, without a remote.
    in_shop(
        &d,
        "mkdir ../other; cp -R .pipeflows ../other; cd ../other; git init -q; git config user.name t; git config user.email t@t; git commit -q --allow-empty -m one",
    );
    let (code, out, err) = run(&d, &["start", "--file", "other/.pipeflows/p.json", "x"]);
    assert_eq!(code, 0, "{err}");
    job(&d, out.trim(), "done");
    job(&d, &hanging, "working");
    assert_eq!(fetches(), 1);
    service.end("-TERM");

    // Once for each run of the step, and then the user is asked.
    fs::write(d.join("home/settings.json"), r#"{"stepMinutes": 0.02}"#).unwrap();
    let _service = serve(&d);
    job(&d, &hanging, "waiting");
    assert_eq!(fetches(), 3);
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    assert!(state.contains("git fetch: It was stopped after 0.02 minutes"));
}

#[test]
fn a_job_that_waits_for_the_fetch_of_another_one_can_be_cancelled() {
    let d = folder("fetch-line");
    make_remote(&d);
    in_shop(
        &d,
        "touch ../hang; git config remote.origin.uploadpack \"echo x >> '$PWD/../fetches'; while [ -e '$PWD/../hang' ]; do sleep 0.05; done; git-upload-pack\"",
    );
    let fetches = || {
        let text = fs::read_to_string(d.join("fetches")).unwrap_or_default();
        text.lines().count()
    };
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 2}"#).unwrap();
    let first = start(&d, &["true"], &["x"]);
    let _service = serve(&d);
    until("the first one fetches", || (fetches() == 1).then_some(()));
    let second = start(&d, &["true"], &["x"]);
    let log = d.join(format!("home/logs/{second}/001-s0.log"));
    until("the second one begins", || log.exists().then_some(()));
    std::thread::sleep(Duration::from_millis(500)); // it asks git which repo it is, and then waits
    assert_eq!(fetches(), 1);

    let began = Instant::now();
    assert_eq!(run(&d, &["cancel", &second]).0, 0);
    job(&d, &second, "cancelled");
    let took = began.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    job(&d, &first, "working");
    fs::remove_file(d.join("hang")).unwrap();
    let j = job(&d, &first, "done");
    assert_eq!(j["results"].as_array().unwrap().len(), 1);
    assert_eq!(fetches(), 1);
}

#[test]
fn a_job_that_waits_to_fetch_again_can_be_stopped() {
    let d = folder("locked-stop");
    make_remote(&d);
    in_shop(
        &d,
        "git commit -q --allow-empty -m two; git -C ../remote fetch -q ../shop main:main; touch .git/refs/remotes/origin/main.lock",
    );
    let id = start(&d, &["true"], &["x"]);
    let _service = serve(&d);
    until("the fourth try fails, and it waits for 4 s", || {
        let log = d.join(format!("home/logs/{id}/001-s0.log"));
        let text = fs::read_to_string(log).ok()?;
        (text.matches("cannot lock ref").count() == 4).then_some(())
    });
    let began = Instant::now();
    assert_eq!(run(&d, &["stop"]).0, 0);
    until("its run is over", || {
        let j = job(&d, &id, "stopped");
        (j["results"][0]["outcome"] == "stopped").then_some(())
    });
    let took = began.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn a_fetch_that_is_locked_out_is_tried_again() {
    let d = folder("locked");
    make_remote(&d);
    in_shop(
        &d,
        "git commit -q --allow-empty -m two; git -C ../remote fetch -q ../shop main:main; touch .git/refs/remotes/origin/main.lock",
    );
    let id = start(&d, &["git log -1 --format=%s"], &["x"]);
    let _service = serve(&d);
    until("git says so", || {
        let log = d.join(format!("home/logs/{id}/001-s0.log"));
        let text = fs::read_to_string(log).ok()?;
        text.contains("lock").then_some(())
    });
    fs::remove_file(d.join("shop/.git/refs/remotes/origin/main.lock")).unwrap();
    let j = job(&d, &id, "done");
    assert_eq!(j["results"].as_array().unwrap().len(), 1);
    assert!(printed(&d, &id, "001-s0").ends_with("two\n"));
}

#[test]
fn a_copy_is_made_while_git_removes_the_last_other_one() {
    let d = folder("last-copy");
    make_repo(&d);
    // For git this is as if the folder went away right after it had looked.
    in_shop(&d, "ln -s nowhere .git/worktrees");
    let id = start(&d, &["true"], &["x"]);
    let _service = serve(&d);
    until("git says so", || {
        let log = d.join(format!("home/logs/{id}/001-s0.log"));
        let text = fs::read_to_string(log).ok()?;
        text.contains("No such file or directory").then_some(())
    });
    fs::remove_file(d.join("shop/.git/worktrees")).unwrap();
    let j = job(&d, &id, "done");
    assert_eq!(j["results"].as_array().unwrap().len(), 1);
}

#[test]
fn what_setup_brings_and_refuses() {
    let d = folder("setup");
    make_repo(&d);
    in_shop(
        &d,
        "mkdir -p deps.ignored/bin; echo tool > deps.ignored/tool; ln -s ../tool deps.ignored/bin/tool; touch -d 2020-01-01 deps.ignored/tool 2> /dev/null || touch -t 202001010000 deps.ignored/tool",
    );
    let setup = json!({"copy": ["deps.*"], "run": "echo installing; echo ran >> runs.ignored"});
    let look = "cat runs.ignored deps.ignored/bin/tool; readlink deps.ignored/bin/tool; [ deps.ignored/tool -ot a.txt ] && echo old; echo ran-by-a-step >> deps.ignored/tool";
    let mut service = serve(&d);
    let id = start_with(
        &d,
        &[
            look,
            "cat deps.ignored/tool; until [ -e ../go ]; do sleep 0.05; done",
            "cat runs.ignored; echo \"$IN_OUT_1\"",
        ],
        setup,
        &["x"],
    );
    until("the second step runs", || {
        let log = d.join(format!("home/logs/{id}/002-s1.log"));
        fs::read_to_string(log).ok().filter(|t| !t.is_empty())
    });
    // Another service goes on in the same copy.
    service.end("-TERM");
    put_beside(&d, "go");
    let _service = serve(&d);
    job(&d, &id, "done");
    assert_eq!(
        printed(&d, &id, "001-s0"),
        "installing\nran\ntool\n../tool\nold\n"
    );
    assert_eq!(
        printed(&d, &id, "004-s2"),
        "ran\nexit code 0\ntool\nran-by-a-step\n"
    );

    // The copy has it already, but the format wants an error.
    let id = start_with(&d, &["true"], json!({"copy": ["a.txt"]}), &["x"]);
    let j = job(&d, &id, "waiting");
    assert_eq!(j["results"][1]["outcome"], "error");
    assert!(
        j["results"][1]["text"]
            .as_str()
            .unwrap()
            .contains("does not ignore a.txt")
    );
}

#[test]
fn a_long_error_is_one_line_in_the_results_and_whole_on_the_card() {
    let d = folder("long-error");
    make_repo(&d);
    let _service = serve(&d);
    let file = "apps/a-long-name-of-a-folder/with-another-one-in-it/.env";
    in_shop(&d, &format!("mkdir -p $(dirname {file}); touch {file}"));
    let id = start_with(&d, &["true"], json!({"copy": [file]}), &["x"]);
    let j = job(&d, &id, "waiting");
    let error = format!(
        "setup: git does not ignore {file}, so a step could commit it. Put it in .gitignore, or in .git/info/exclude"
    );
    assert!(error.len() > 150);
    assert_eq!(j["results"][1]["text"], error[..150]);
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state["cards"][0]["why"], error);
}

#[test]
fn a_called_pipeline_works_in_the_copy_of_its_caller() {
    let d = folder("calls");
    make_repo(&d);
    let write = |name: &str, setup: &str, steps: Value| {
        let p = json!({"name": name, "about": "x", "input": "x", "setup": {"run": setup}, "steps": steps});
        fs::write(
            d.join(format!("shop/.pipeflows/{name}.json")),
            p.to_string(),
        )
        .unwrap();
    };
    let step = |id: &str, needs: &str, run: &str| json!({"id": id, "title": id, "kind": "check", "needs": [needs], "gives": format!("{id}-out"), "run": run});
    let call = json!({"id": "sub", "title": "Sub", "kind": "pipeline", "pipeline": "inner", "with": {"input": "input"}, "gives": "subbed"});
    let mut look = step(
        "look",
        "input",
        "cat setup.ignored; pwd; echo \"$IN_INPUT $TMPDIR\"; exit 1",
    );
    look["else"] = json!("end");
    write(
        "outer",
        "echo outer >> setup.ignored",
        json!([call, step("last", "subbed", "echo \"$IN_SUBBED\"")]),
    );
    write(
        "inner",
        "echo inner >> setup.ignored",
        json!([look, step("never", "input", "true")]),
    );
    let _service = serve(&d);
    let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    let j = job(&d, id, "done");
    let inner = job(&d, j["children"]["sub"].as_str().unwrap(), "done");
    assert_eq!(
        (&inner["parent"], &inner["space"]),
        (&json!(id), &j["space"])
    );
    assert_eq!(
        (&inner["states"], &inner["line"], &inner["at"]),
        (&json!(["failed", ""]), &json!([0]), &json!(2))
    );
    assert_eq!(
        (&j["states"], &j["child"]),
        (&json!(["done", "done"]), &Value::Null)
    );
    let home = d.join("home").display().to_string();
    let expected = format!(
        "The pipeline `inner` is done.\n\n## look-out\n\nexit code 1\nouter\ninner\n{home}/work/{id}\nit {home}/tmp/{id}\n"
    );
    assert_eq!(printed(&d, id, "002-last"), expected);
    let (_, out, _) = run(&d, &["past", "shop", "1"]);
    let past: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (past["jobs"].as_array().unwrap().len(), &past["more"]),
        (2, &json!(false))
    );

    // One that waits below makes its caller wait too, and the card says whose it is.
    write("inner", "true", json!([step("look", "input", "exit 1")]));
    let (_, out, _) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    let id = out.trim();
    let j = job(&d, id, "waiting");
    assert_eq!(
        (&j["states"], &j["child"]),
        (&json!(["wait", ""]), &j["children"]["sub"])
    );
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    let card = &state["cards"][0];
    assert_eq!((&card["root"], &card["job"]), (&json!(id), &j["child"]));
    assert_eq!(card["work"], format!("{home}/work/{id}"));
    let brief = card["brief"].as_str().unwrap();
    let cancel =
        "- **Cancel inner**: inner ends here, and you are asked whether to go on without “Sub”";
    assert!(brief.ends_with(cancel), "{brief}");
}

/// Writes pipelines with one input into the project, and starts the first of them.
fn start_first(d: &Path, pipelines: &[(&str, Value)]) -> String {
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
fn step(id: &str, more: Value) -> Value {
    let mut step = json!({"id": id, "title": id, "kind": "check", "needs": ["input"], "gives": format!("{id}-out"), "run": "true"});
    for (key, value) in more.as_object().unwrap() {
        step[key] = value.clone();
    }
    step
}

fn call(pipeline: &str, more: Value) -> Value {
    let mut step = step(pipeline, more);
    let fields = step.as_object_mut().unwrap();
    fields.remove("needs");
    fields.remove("run");
    step["kind"] = json!("pipeline");
    step["pipeline"] = json!(pipeline);
    step["with"] = json!({"input": "input"});
    step
}

/// The one between has no way for it, so it goes on to the one that called that.
#[test]
fn a_failure_goes_up_to_the_first_that_has_a_way() {
    let d = folder("up");
    let _service = serve(&d);
    let low = json!([step("look", json!({"run": "echo it is red; exit 1"}))]);
    let middle = json!([call("low", json!({})), step("never", json!({}))]);
    let last = step(
        "last",
        json!({"needs": ["middle-out"], "run": "echo \"$IN_MIDDLE_OUT\""}),
    );
    let by_else = json!([
        call("middle", json!({"else": "last", "next": "last"})),
        last
    ]);
    let below = [("middle", middle), ("low", low)];
    let id = start_first(&d, &[&[("top", by_else)], &below[..]].concat());
    let j = job(&d, &id, "done");
    assert_eq!(j["passed"], json!({"middle": "else", "last": ""}));
    assert!(printed(&d, &id, "002-last").contains("it is red"));
    let middle = job(&d, j["children"]["middle"].as_str().unwrap(), "done");
    assert_eq!(
        (&middle["states"], &middle["note"]),
        (&json!(["failed", ""]), &json!("finished: it failed"))
    );

    let back = json!({"back": {"to": "make", "max": 1}});
    let by_back = json!([step("make", json!({})), call("middle", back)]);
    let id = start_first(&d, &[("top", by_back)]);
    let j = job(&d, &id, "waiting");
    assert_eq!(
        (&j["tries"], &j["child"]),
        (&json!({"middle": 2}), &Value::Null)
    );
    assert_eq!(j["loop"]["why"], "look: failed. it is red");
}

/// A "no" and a "try again" start the count anew that is compared with `max`. What the state shows goes on.
#[test]
fn a_no_in_a_called_pipeline_does_not_count_towards_max() {
    let d = folder("no-is-no-round");
    let _service = serve(&d);
    let mut ask = step("ask", json!({"kind": "human", "ask": "Good?"}));
    ask.as_object_mut().unwrap().remove("run");
    let look = step("look", json!({"run": "exit 1"}));
    let back = json!({"back": {"to": "make", "max": 1}});
    let id = start_first(
        &d,
        &[
            ("top", json!([step("make", json!({})), call("sub", back)])),
            ("sub", json!([ask, look])),
        ],
    );
    let mut answered = Value::Null;
    // Waits for the next card, looks at its job and at the number of times shown, and answers it.
    let mut pick = |question: &str, times: u64, choice: &str| {
        let (card, j) = until(question, || {
            let state = fs::read_to_string(d.join("home/state.json")).ok()?;
            let state: Value = serde_json::from_str(&state).unwrap();
            let card = state["cards"].get(0)?.clone();
            let mut jobs = state["jobs"].as_array().unwrap().iter();
            let j = jobs.find(|j| j["id"] == *id)?.clone();
            (json!([card["job"], card["id"]]) != answered).then_some((card, j))
        });
        assert_eq!(card["ask"], question);
        if times == 0 {
            assert_eq!((&j["tries"], &j["loop"]), (&json!({}), &Value::Null));
        } else {
            assert_eq!(j["tries"], json!({"sub": times}));
            assert_eq!(j["loop"]["times"], times);
        }
        answered = json!([card["job"], card["id"]]);
        let of = card["job"].as_str().unwrap();
        let (code, _, err) = run(&d, &["answer", of, &card["id"].to_string(), choice]);
        assert_eq!(code, 0, "{err}");
    };
    pick("Good?", 0, "no");
    pick("Good?", 1, "yes");
    // The first failure went back by itself, the second one asks.
    pick("Good?", 2, "yes");
    pick("sub failed 2 times. Try once more?", 3, "again");
    pick("Good?", 3, "yes");
    pick("Good?", 4, "yes");
    pick("sub failed 2 times. Try once more?", 5, "cancel");
}

/// `back` marks only a step that was not reached again since it has sent back, whatever happened to its counts.
#[test]
fn a_step_is_marked_until_it_is_reached_again() {
    let d = folder("marks");
    let _service = serve(&d);
    let wait = "until [ -e ../go ]; do sleep 0.02; done; rm ../go";
    let review = json!({"run": "[ -e ../good ]", "back": {"to": "make", "max": 1}});
    let mut ok = step(
        "ok",
        json!({"kind": "human", "ask": "Good?", "back": {"to": "make", "max": 1}}),
    );
    ok.as_object_mut().unwrap().remove("run");
    let make = step("make", json!({"run": wait}));
    let id = start_first(&d, &[("p", json!([make, step("review", review), ok]))]);
    let work = d.join("home/work");
    let go = || put_beside(&d, "go");
    // Waits until `make` runs after so many returns.
    let marks = |returns: u64| {
        until(&format!("make runs after {returns} returns"), || {
            let j = job(&d, &id, "working");
            let tries = j["tries"].as_object().unwrap().values();
            let sum: u64 = tries.map(|n| n.as_u64().unwrap()).sum();
            (j["at"] == 0 && sum == returns).then(|| j["states"].clone())
        })
    };
    let answer = |question: &str, choice: &str| {
        let card = until(question, || {
            let state = fs::read_to_string(d.join("home/state.json")).ok()?;
            let state: Value = serde_json::from_str(&state).unwrap();
            let card = state["cards"].get(0)?.clone();
            (card["ask"] == question).then_some(card)
        });
        let (code, _, err) = run(&d, &["answer", &id, &card["id"].to_string(), choice]);
        assert_eq!(code, 0, "{err}");
    };
    assert_eq!(marks(0), json!(["run", "", ""]));
    go();
    assert_eq!(marks(1), json!(["run", "back", ""]));
    put_beside(&d, "good");
    go();
    answer("Good?", "no");
    // `review` was reached again and has passed.
    assert_eq!(marks(2), json!(["run", "", "back"]));
    fs::remove_file(work.join("good")).unwrap();
    go();
    // `ok` was not reached since the "no".
    assert_eq!(marks(3), json!(["run", "back", "back"]));
    go();
    let question = "review failed 2 times. Try once more?";
    job(&d, &id, "waiting");
    put_beside(&d, "good");
    answer(question, "again");
    answer("Good?", "no");
    assert_eq!(marks(5), json!(["run", "", "back"]));
}

/// A case may be called like the way of a failure, and a job may go back to before the step where it was started.
#[test]
fn a_case_called_else_and_a_way_back_before_the_start() {
    let d = folder("case-else");
    let _service = serve(&d);
    let mut route = step(
        "sort",
        json!({"kind": "route", "run": "echo else", "to": {"x": "end", "else": "last"}}),
    );
    route.as_object_mut().unwrap().remove("gives");
    let id = start_first(&d, &[("p", json!([route, step("last", json!({}))]))]);
    let j = job(&d, &id, "done");
    assert_eq!(
        (&j["states"], &j["passed"]["sort"]),
        (&json!(["done", "done"]), &json!("else"))
    );

    let make = step(
        "make",
        json!({"run": "touch made.ignored; until [ -e ../go ]; do sleep 0.05; done"}),
    );
    let look = step(
        "look",
        json!({"run": "[ -e made.ignored ]", "back": {"to": "make", "max": 1}}),
    );
    start_first(&d, &[("q", json!([make, look]))]);
    let q = [
        "start",
        "--file",
        "shop/.pipeflows/q.json",
        "--from",
        "look",
        "it",
    ];
    let id = run(&d, &q).1;
    // The first `q` has the only place.
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 2}"#).unwrap();
    drop(_service);
    let _service = serve(&d);
    let j = until("it is before its start", || {
        let j = job(&d, id.trim(), "working");
        (j["at"] == 0).then_some(j)
    });
    assert_eq!(
        (&j["states"], &j["line"]),
        (&json!(["run", "back"]), &json!([0, 1]))
    );
    put_beside(&d, "go");
    assert_eq!(
        job(&d, id.trim(), "done")["states"],
        json!(["done", "done"])
    );
}

/// Several steps may give the same name, and what goes is only what a step after the target has given.
#[test]
fn going_back_leaves_what_no_later_step_gave() {
    let d = folder("back-keeps");
    let _service = serve(&d);
    let write = step("write", json!({"gives": "change", "run": "echo written"}));
    let show = json!({"needs": ["change"], "run": "echo \"<$IN_CHANGE>\""});
    let once = "[ -e looked.ignored ] || { touch looked.ignored; exit 1; }";
    let look = |to: &str| step("look", json!({"run": once, "back": {"to": to, "max": 1}}));
    let fix = json!({"gives": "change", "run": "echo fixed"});

    // `fix` is a way that the job never takes.
    let test = step("test", json!({"else": "fix", "next": "end"}));
    let steps = json!([
        write,
        step("docs", show.clone()),
        look("docs"),
        test,
        step("fix", fix.clone())
    ]);
    let id = start_first(&d, &[("p", steps)]);
    let j = job(&d, &id, "done");
    assert_eq!(j["passed"].get("fix"), None);
    for log in ["002-docs", "004-docs"] {
        assert!(printed(&d, &id, log).contains("written"), "{log}");
    }

    // `extra` is before the step that sends back, but the route has left it out.
    let route = |run: &str| {
        let to = json!({"big": "extra", "small": "use"});
        let mut route = step("sort", json!({"kind": "route", "run": run, "to": to}));
        route.as_object_mut().unwrap().remove("gives");
        route
    };
    let mut extra = step("extra", fix);
    extra["next"] = json!("use");
    let with = |run: &str| {
        let used = step("use", show.clone());
        json!([write, route(run), extra, used, look("sort")])
    };
    let id = start_first(&d, &[("q", with("echo small"))]);
    job(&d, &id, "done");
    for log in ["003-use", "006-use"] {
        assert!(printed(&d, &id, log).contains("written"), "{log}");
    }

    // Now `extra` has run the first time, and what it gave goes.
    let big_once = "if [ -e looked.ignored ]; then echo small; else echo big; fi";
    let id = start_first(&d, &[("r", with(big_once))]);
    job(&d, &id, "done");
    assert!(printed(&d, &id, "004-use").contains("fixed"));
    assert!(printed(&d, &id, "007-use").contains("<>"));
}

/// It works in the copy of the project, which goes with the job.
#[test]
fn a_cancel_waits_until_the_command_of_a_called_pipeline_has_ended() {
    let d = folder("cancel-command");
    let _service = serve(&d);
    let slow = "trap 'sleep 0.5; pwd; exit' TERM; echo $$; while :; do sleep 0.05; done";
    let low = json!([step("slow", json!({"run": slow}))]);
    let id = start_first(
        &d,
        &[("top", json!([call("low", json!({}))])), ("low", low)],
    );
    let child = until("it calls", || {
        let child = job(&d, &id, "working")["child"].clone();
        child.as_str().map(String::from)
    });
    let log = d.join(format!("home/logs/{child}/001-slow.log"));
    let pid = until("it runs", || {
        fs::read_to_string(&log).ok().filter(|t| t.ends_with('\n'))
    });
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    let j = job(&d, &id, "cancelled");
    assert_eq!(j["states"], json!(["cancelled"]));
    let work = d.join("home/work").join(&id);
    assert!(printed(&d, &child, "001-slow").contains(&work.display().to_string()));
    assert!(!is_alive(pid.trim()) && !work.exists());
    assert_eq!(
        job(&d, &child, "cancelled")["results"][0]["outcome"],
        "stopped"
    );
    assert_eq!(run(&d, &["cancel", &id]).0, 1, "it is over");
}

/// The stand-ins of the exam for claude and Herdr. `answers` is what claude does, one for each message that it gets.
fn serve_agents(d: &Path, answers: Value) -> Service {
    make_fakes(d, answers);
    serve_fakes(d, &[])
}

fn make_fakes(d: &Path, answers: Value) {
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
fn serve_fakes(d: &Path, more: &[(&str, &Path)]) -> Service {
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

fn start_agent(d: &Path, inputs: &[&str]) -> String {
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
fn told(d: &Path) -> Vec<Value> {
    let calls = fs::read_to_string(d.join("calls.jsonl")).unwrap_or_default();
    let calls = calls.lines().map(serde_json::from_str);
    calls.filter_map(Result::ok).collect()
}

/// The processes of all agents that were started, in the order of their tabs.
fn agents(d: &Path) -> Vec<String> {
    let tabs = fs::read_dir(d.join("terms")).map_or(0, Iterator::count);
    let pid = |n| {
        let meta = fs::read_to_string(d.join(format!("terms/t{n}/meta"))).unwrap();
        let meta: Value = serde_json::from_str(&meta).unwrap();
        meta["pid"].to_string()
    };
    (1..=tabs).map(pid).collect()
}

/// Ends the agents of a test, also when it fails.
struct Agents<'a>(&'a Path);

impl Drop for Agents<'_> {
    fn drop(&mut self) {
        for pid in agents(self.0) {
            let mut kill = Command::new("kill");
            let _ = kill.args(["-KILL", &pid]).stderr(Stdio::null()).status();
        }
    }
}

#[test]
fn an_agent_that_a_crash_left_behind_is_replaced_and_not_doubled() {
    let d = folder("doubled");
    let _agents = Agents(&d);
    let mut service = serve_agents(&d, json!([{"sleep": 30}, {}]));
    let id = start_agent(&d, &["it"]);
    until("the agent is at work", || {
        (told(&d).len() == 1).then_some(())
    });
    until("its tab is known", || {
        job(&d, &id, "working")["terms"][0].as_str().map(|_| ())
    });
    service.end("-KILL");
    // As if it was killed before it could write down the tab.
    let file = d.join(format!("home/jobs/{id}.json"));
    let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    saved["tabs"] = json!({});
    fs::write(&file, saved.to_string()).unwrap();
    let _service = serve_fakes(&d, &[]);
    job(&d, &id, "done");
    let agents = agents(&d);
    assert_eq!((told(&d).len(), agents.len()), (2, 2));
    assert!(!agents.iter().any(|pid| is_alive(pid)));
}

#[test]
fn an_agent_that_is_gone_right_after_its_result_is_done() {
    let d = folder("gone");
    let _agents = Agents(&d);
    let bin = env!("CARGO_BIN_EXE_pipeflows");
    let hand_in = format!(
        "set -- $(grep -o 'hand-in p-[0-9a-f]* [0-9]*' \"$FAKE/calls.jsonl\" | tail -1); sleep 0.5; echo fine | '{bin}' hand-in $2 $3 done 'It works'; kill -9 $PPID"
    );
    let _service = serve_agents(&d, json!([{"sh": hand_in}]));
    let id = start_agent(&d, &["it"]);
    let j = job(&d, &id, "done");
    let expected = json!([{"step": "A", "outcome": "done", "text": "It works"}]);
    assert_eq!((&j["results"], told(&d).len()), (&expected, 1));
}

#[test]
fn a_cancel_ends_the_agent_and_only_the_user_can_do_it() {
    let d = folder("cancel");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([{"blocked": "may I?", "sleep": 30}]));
    let id = start_agent(&d, &["it"]);
    job(&d, &id, "waiting");
    let answer = |here: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
        command.args(["answer", &id, "1", "cancel"]);
        command
            .env("PIPEFLOWS_HOME", d.join("home"))
            .env("HC_TERMINAL_ID", here);
        command.stderr(Stdio::null()).status().unwrap().success()
    };
    assert!(!answer("t1"), "that is the tab of the agent");
    assert!(answer("t2"));
    let j = job(&d, &id, "cancelled");
    assert_eq!(
        (&j["states"], &j["terms"]),
        (&json!(["cancelled"]), &json!([null]))
    );
    assert!(!is_alive(&agents(&d)[0]));
    assert!(!d.join("home/work").join(&id).exists() && !d.join("home/tmp").join(&id).exists());
    assert_eq!(run(&d, &["hand-in", &id, "2", "done", "late"]).0, 1);
}

/// The pipeline `outer` calls `inner`, whose only step is an agent.
fn write_caller(d: &Path) {
    make_repo(d);
    let inner = json!({"id": "a", "title": "A", "kind": "agent", "needs": ["input"], "gives": "x", "do": "work"});
    let call = json!({"id": "sub", "title": "Sub", "kind": "pipeline", "pipeline": "inner", "with": {"input": "input"}, "gives": "y"});
    for (name, step) in [("inner", inner), ("outer", call)] {
        let p = json!({"name": name, "about": "x", "input": "x", "steps": [step]});
        let file = d.join(format!("shop/.pipeflows/{name}.json"));
        fs::write(file, p.to_string()).unwrap();
    }
}

/// The caller goes on in the same copy, so the agent must not work there any more. `can_interrupt`: whether Herdr does that.
fn cancel_below(test: &str, can_interrupt: bool) {
    let d = folder(test);
    let _agents = Agents(&d);
    write_caller(&d);
    // Left alone, the first one writes into the copy while the second one is there.
    let answers = json!([{"sleep": 5, "sh": "touch \"$FAKE/went-on\""}, {"sleep": 6}]);
    let mut service = serve_agents(&d, answers);
    service.end("-TERM");
    let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 30, "stepMinutes": 0.02}"#;
    fs::write(d.join("home/settings.json"), settings).unwrap();
    if !can_interrupt {
        let hc = fs::read_to_string(d.join("hc")).unwrap();
        let broken = hc.replace("(me / \"interrupt\").touch()", "sys.exit(\"no\")");
        assert_ne!(hc, broken);
        fs::write(d.join("hc"), broken).unwrap();
    }
    let _service = serve_fakes(&d, &[]);
    let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    let first = job(&d, id, "waiting")["child"].clone();
    let first = first.as_str().unwrap();
    assert_eq!(run(&d, &["answer", first, "1", "cancel"]).0, 0);
    job(&d, first, "cancelled");
    until("the caller asks", || {
        (job(&d, id, "waiting")["child"] == Value::Null).then_some(())
    });
    assert_eq!(run(&d, &["answer", id, "1", "again"]).0, 0);
    job(&d, id, "done");
    let calls = told(&d);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["cwd"], calls[1]["cwd"]);
    assert!(!d.join("went-on").exists(), "two agents were in one copy");
}

/// The reason goes down to the agent, and what that gives comes back up.
#[test]
fn work_that_a_called_pipeline_did_is_sent_back_into_it() {
    let d = folder("back-into");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([{"text": "bad"}, {"text": "good"}]));
    let agent = json!([{"id": "a", "title": "A", "kind": "agent", "needs": ["input"], "gives": "x", "do": "work"}]);
    let look = step(
        "look",
        json!({"needs": ["low-out"], "run": "echo looked; echo \"$IN_LOW_OUT\" | grep good", "back": {"to": "low", "max": 1}}),
    );
    let id = start_first(
        &d,
        &[
            ("top", json!([call("low", json!({})), look])),
            ("low", agent),
        ],
    );
    job(&d, &id, "done");
    let calls = told(&d);
    assert_eq!(calls.len(), 2);
    let prompt = calls[1]["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("# Why it was sent back\n\nexit code 1\nlooked"),
        "{prompt}"
    );
}

/// A step that an agent does.
fn by_agent(id: &str, gives: &str, more: Value) -> Value {
    let mut step = step(id, more);
    step.as_object_mut().unwrap().remove("run");
    step["kind"] = json!("agent");
    step["do"] = json!("work");
    step["gives"] = json!(gives);
    step
}

fn ask_about_draft() -> Value {
    json!({"id": "ok", "title": "ok", "kind": "human", "needs": ["draft"], "gives": "yes", "ask": "Fine?"})
}

/// What the user reads on the card of the job.
fn card_text(d: &Path, id: &str) -> String {
    job(d, id, "waiting");
    let text = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&text).unwrap();
    let cards = state["cards"].as_array().unwrap();
    let card = cards.iter().find(|c| c["job"] == id).unwrap();
    card["brief"].as_str().unwrap().into()
}

const LAST_TIME: &str = "# What this step gave last time";

#[test]
fn two_agents_that_give_the_same_name_are_told_apart() {
    let d = folder("same-name-agents");
    let _agents = Agents(&d);
    let answers = json!([
        {"text": "one", "brief": "first brief"},
        {"text": "two", "brief": "second brief"},
        {"outcome": "failed", "text": "bad"},
        {"text": "three", "brief": "third brief"},
        {},
    ]);
    let _service = serve_agents(&d, answers);
    let look = json!({"needs": ["draft"], "back": {"to": "polish", "max": 1}});
    let steps = json!([
        by_agent("write", "draft", json!({})),
        by_agent("polish", "draft", json!({"fresh": true})),
        by_agent("look", "seen", look),
        ask_about_draft(),
    ]);
    let id = start_first(&d, &[("p", steps)]);
    let card = card_text(&d, &id);
    assert!(card.contains("**polish**\n\nthird brief"), "{card}");
    for old in ["**write**", "first brief", "second brief"] {
        assert!(!card.contains(old), "{old} in {card}");
    }
    let calls = told(&d);
    let prompt = |n: usize| calls[n]["prompt"].as_str().unwrap();
    assert!(!prompt(1).contains(LAST_TIME), "{}", prompt(1));
    let own = format!("{LAST_TIME}\n\ntwo");
    assert!(prompt(3).contains(&own), "{}", prompt(3));
}

#[test]
fn a_command_that_gives_the_same_name_takes_the_brief_of_the_agent_away() {
    let d = folder("same-name-check");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([{"text": "one", "brief": "first brief"}]));
    let format = step("format", json!({"gives": "draft", "run": "echo formatted"}));
    let steps = json!([
        by_agent("write", "draft", json!({})),
        format,
        ask_about_draft()
    ]);
    let id = start_first(&d, &[("p", steps)]);
    let card = card_text(&d, &id);
    assert!(card.contains("formatted"), "{card}");
    assert!(!card.contains("first brief"), "{card}");
}

/// What it says about its failure is not about the result that stays.
#[test]
fn a_failure_leaves_the_brief_of_an_earlier_step_with_the_same_name() {
    let d = folder("same-name-failure");
    let _agents = Agents(&d);
    let answers = json!([
        {"text": "one", "brief": "first brief"},
        {"text": "seen"},
        {"outcome": "failed", "text": "bad", "brief": "it failed"},
        {"text": "seen"},
    ]);
    let _service = serve_agents(&d, answers);
    // The second time the route leaves `polish` out.
    let run = "if [ -e sorted.ignored ]; then echo small; else touch sorted.ignored; echo big; fi";
    let mut sort = step(
        "sort",
        json!({"kind": "route", "run": run, "to": {"big": "polish", "small": "ok"}}),
    );
    sort.as_object_mut().unwrap().remove("gives");
    let steps = json!([
        by_agent("write", "draft", json!({})),
        by_agent("read", "seen", json!({})),
        sort,
        by_agent(
            "polish",
            "draft",
            json!({"next": "ok", "back": {"to": "read", "max": 1}})
        ),
        ask_about_draft(),
    ]);
    let id = start_first(&d, &[("p", steps)]);
    let card = card_text(&d, &id);
    assert!(card.contains("**write**\n\nfirst brief"), "{card}");
    assert!(!card.contains("it failed"), "{card}");
}

/// The service is killed between the cancel and its work. The caller goes on, so the agent has to be stopped all the same.
#[test]
fn a_cancel_of_a_called_pipeline_outlives_the_service() {
    let d = folder("cancel-below-down");
    let _agents = Agents(&d);
    write_caller(&d);
    let answers = json!([{"sleep": 5, "sh": "touch \"$FAKE/went-on\""}]);
    let mut service = serve_agents(&d, answers);
    let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    is_told(&d, 1);
    let child = until("the tab of the agent is known", || {
        let child = job(&d, id, "working")["child"].clone();
        let child = child.as_str()?.to_string();
        job(&d, &child, "working")["terms"][0].as_str()?;
        Some(child)
    });
    service.end("-KILL");
    // As the service leaves it right after it has taken the cancel.
    let file = d.join(format!("home/jobs/{child}.json"));
    let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    saved["refused"] = json!({"why": "x", "short": "x", "by_user": true});
    fs::write(&file, saved.to_string()).unwrap();
    let _service = serve_fakes(&d, &[]);
    job(&d, &child, "cancelled");
    job(&d, id, "waiting");
    std::thread::sleep(Duration::from_secs(6));
    assert!(!d.join("went-on").exists(), "it worked on");
}

#[test]
fn a_cancel_of_a_called_pipeline_stops_its_agent() {
    cancel_below("cancel-below", true);
}

#[test]
fn an_agent_that_cannot_be_interrupted_is_ended() {
    cancel_below("cancel-below-kill", false);
}

#[test]
fn work_that_is_too_long_for_an_argument_comes_in_a_file() {
    let d = folder("words");
    let _agents = Agents(&d);
    let _service = serve_agents(
        &d,
        json!([{"sh": "cp \"$TMPDIR\"/*.md \"$FAKE/work.tmp\"; mv \"$FAKE/work.tmp\" \"$FAKE/work.md\""}]),
    );
    let long = "é".repeat(30_000);
    // Without its way to hand in, which stands in the file, the stand-in cannot go on.
    start_agent(&d, &[&long, &long]);
    let prompt = until("it is told", || {
        told(&d).first().map(|c| c["prompt"].clone())
    });
    assert!(
        prompt
            .as_str()
            .unwrap()
            .ends_with(".md and do what it says."),
        "{prompt}"
    );
    let work = until("it is copied", || {
        fs::read_to_string(d.join("work.md")).ok()
    });
    assert_eq!(work.matches(&long).count(), 2);
    assert!(work.contains(" hand-in p-"));
}

#[test]
fn the_limit_outlives_the_service() {
    let d = folder("limit");
    let _agents = Agents(&d);
    let mut service = serve_agents(&d, json!([{"limit": 1}, {}]));
    let id = start_agent(&d, &["it"]);
    until("it waits", || {
        let j = job(&d, &id, "queued");
        (j["note"] == "waits for the limit").then_some(())
    });
    service.end("-TERM");
    let _service = serve_fakes(&d, &[]);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(job(&d, &id, "queued")["note"], "waits for the limit");
    assert_eq!(told(&d).len(), 1);
}

fn is_told(d: &Path, times: usize) {
    until("the agent is told", || {
        (told(d).len() == times).then_some(())
    });
}

#[test]
fn a_stopped_agent_goes_on_in_its_conversation_and_stopped_outlives_the_service() {
    for is_down in [false, true] {
        let d = folder(&format!("halt-{is_down}"));
        let _agents = Agents(&d);
        let sleeps = json!({"sleep": 30, "sh": "touch \"$FAKE/went-on\""});
        let mut service = serve_agents(&d, json!([sleeps, {}]));
        let id = start_agent(&d, &["it"]);
        is_told(&d, 1);
        until("its tab is known", || {
            job(&d, &id, "working")["terms"][0].as_str().map(|_| ())
        });
        if is_down {
            service.end("-KILL");
        }
        assert_eq!(run(&d, &["stop"]).0, 0);
        if !is_down {
            assert_eq!(job(&d, &id, "stopped")["note"], "stopped by you");
            service.end("-TERM");
        }
        let _service = serve_fakes(&d, &[]);
        let j = job(&d, &id, "stopped");
        assert_eq!(j["results"][0]["outcome"], "stopped");
        let new = start(&d, &["true"], &["x"]);
        job(&d, &new, "stopped");
        std::thread::sleep(Duration::from_millis(1500));
        job(&d, &new, "stopped");
        assert_eq!(told(&d).len(), 1);
        assert!(is_alive(&agents(&d)[0]), "it stays in its tab");

        assert_eq!(run(&d, &["continue"]).0, 0);
        job(&d, &id, "done");
        job(&d, &new, "done");
        let calls = told(&d);
        assert_eq!(calls.len(), 2);
        assert_eq!(
            (&calls[0]["session"], &calls[0]["term"]),
            (&calls[1]["session"], &calls[1]["term"])
        );
        let prompt = calls[1]["prompt"].as_str().unwrap();
        assert!(prompt.starts_with("You were interrupted."), "{prompt}");
        assert!(!d.join("went-on").exists());
    }
}

#[test]
fn a_cancel_takes_all_that_the_job_calls_with_it() {
    let d = folder("cancel-all");
    let _agents = Agents(&d);
    write_caller(&d);
    let _service = serve_agents(&d, json!([{"sleep": 30}]));
    let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    is_told(&d, 1);
    let child = job(&d, id, "working")["child"].clone();
    assert_eq!(run(&d, &["cancel", id]).0, 0);
    let j = job(&d, id, "cancelled");
    assert_eq!(j["states"], json!(["cancelled"]));
    job(&d, child.as_str().unwrap(), "cancelled");
    assert!(!is_alive(&agents(&d)[0]));
    assert!(!d.join("home/work").join(id).exists() && !d.join("home/tmp").join(id).exists());
    let (code, _, err) = run(&d, &["cancel", id]);
    assert_eq!((code, err.contains("is over already")), (1, true), "{err}");
}

#[test]
fn a_command_that_is_cancelled_is_over_first_and_its_log_is_closed() {
    let d = folder("log");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([]));
    let slow = "trap 'sleep 1; echo x > \"$PWD/../late\"; exit' TERM; echo begins; sleep 60 & wait";
    let id = start(&d, &[slow], &["x"]);
    until("it prints", || {
        let log = d.join(format!("home/logs/{id}/001-s0.log"));
        fs::read_to_string(log).ok().filter(|t| t == "begins\n")
    });
    let mut log = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
    log.args(["log", &id]).env("PIPEFLOWS_HOME", d.join("home"));
    log.env("FAKE", &d).env("PIPEFLOWS_HC", d.join("hc"));
    let out = log.env("PIPEFLOWS_APP", "true").output().unwrap();
    assert_eq!(out.stdout, b"t1\n");
    until("the tab shows it", || {
        let screen = fs::read_to_string(d.join("terms/t1/screen")).unwrap();
        (screen == "begins\n").then_some(())
    });
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    job(&d, &id, "cancelled");
    assert!(d.join("home/work/late").exists(), "it could clean up");
    assert!(!is_alive(&agents(&d)[0]));
}

#[test]
fn log_and_try_wait_while_herdr_is_away() {
    let d = folder("away");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([]));
    make_repo(&d);
    let steps = json!([
        {"id": "a", "title": "A", "kind": "check", "needs": ["input"], "gives": "a-out", "run": "echo looks"},
        {"id": "ok", "title": "Ok", "kind": "human", "needs": ["a-out"], "gives": "ok-out", "ask": "Fine?", "try": "sleep 60"},
    ]);
    let p = json!({"name": "p", "about": "x", "input": "x", "steps": steps});
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/p.json", "x"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    let space = job(&d, id, "waiting")["space"].clone();
    let away = |seconds: f64| {
        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
        let end = now.as_secs_f64() + seconds;
        fs::write(d.join("lost"), end.to_string()).unwrap();
    };
    let open = |what: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
        command
            .args([what, id])
            .env("PIPEFLOWS_HOME", d.join("home"));
        command.env("FAKE", &d).env("PIPEFLOWS_HC", d.join("hc"));
        command.env("PIPEFLOWS_APP", "true");
        command.output().unwrap()
    };

    for (what, address, tab) in [("log", "t1", "+log"), ("try", "t2", "Try")] {
        away(2.0);
        let done = open(what);
        let err = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{what}: {err}");
        assert_eq!(done.stdout, format!("{address}\n").as_bytes());
        let meta = fs::read_to_string(d.join(format!("terms/{address}/meta"))).unwrap();
        let meta: Value = serde_json::from_str(&meta).unwrap();
        let space = format!("herdr.space={}", space.as_str().unwrap());
        let labels = json!([space, format!("herdr.tab=pl-{id}-{tab}")]);
        assert_eq!(meta["labels"], labels);
    }

    away(60.0);
    std::thread::scope(|scope| {
        for what in ["log", "try"] {
            scope.spawn(move || {
                let done = open(what);
                assert_eq!(done.status.code(), Some(1), "{what}");
                let err = String::from_utf8_lossy(&done.stderr);
                assert_eq!(err, "Herdr does not answer. Try again in a moment.\n");
            });
        }
    });

    // The service knows both tabs.
    away(0.0);
    assert_eq!(run(&d, &["cancel", id]).0, 0);
    job(&d, id, "cancelled");
    until("the tabs are closed", || {
        (!agents(&d).iter().any(|pid| is_alive(pid))).then_some(())
    });
}

/// The texts of the feed with this level, the newest first.
fn feed(d: &Path, level: &str) -> Vec<String> {
    let text = fs::read_to_string(d.join("home/state.json")).unwrap();
    let state: Value = serde_json::from_str(&text).unwrap();
    let mut feed = state["feed"].as_array().unwrap().clone();
    feed.retain(|e| e["level"] == level);
    let texts = feed.iter().map(|e| e["text"].as_str().unwrap().into());
    texts.collect()
}

#[test]
fn a_single_pipeline_is_free_after_the_last_commands_of_a_cancelled_job() {
    let d = folder("single");
    make_repo(&d);
    // The first time the last command takes too long for this service.
    let down = "echo \"$EVENT_TEXT $EVENT_PIPELINE $IN_INPUT\" >> ended; [ -e again ] || { touch again; sleep 50; }; [ ! -e hold ] || until [ -e go ]; do sleep 0.05; done";
    let p = json!({"name": "one", "about": "x", "input": "x", "single": true,
        "steps": [step("a", json!({"run": "[ \"$IN_INPUT\" != first ] || sleep 50"}))],
        "on": [{"when": "ended", "title": "Down", "needs": ["input"], "run": down},
               {"when": "ended", "title": "Bad", "run": "echo oh no; false"}]});
    fs::write(d.join("shop/.pipeflows/one.json"), p.to_string()).unwrap();
    fs::write(d.join("shop/hold"), "").unwrap();
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 3}"#).unwrap();
    let start = |input: &str| {
        let file = "shop/.pipeflows/one.json";
        let (code, out, err) = run(&d, &["start", "--file", file, input]);
        assert_eq!(code, 0, "{err}");
        out.trim().to_string()
    };
    let mut service = serve(&d);
    let first = start("first");
    job(&d, &first, "working");
    let second = start("second");
    let j = job(&d, &second, "queued");
    assert_eq!(j["note"], "waits for one, in use by first");

    assert_eq!(run(&d, &["cancel", &first]).0, 0);
    job(&d, &first, "cancelled");
    let ended = |lines: &str| {
        until(lines, || {
            let text = fs::read_to_string(d.join("shop/ended")).ok()?;
            (text == lines).then_some(())
        });
    };
    ended("cancelled one first\n");
    let began = Instant::now();
    service.end("-TERM");
    assert!(began.elapsed() < Duration::from_secs(20));
    let _service = serve(&d);
    ended("cancelled one first\ncancelled one first\n");
    std::thread::sleep(Duration::from_secs(1));
    let j = job(&d, &second, "queued");
    assert_eq!(j["note"], "waits for one, in use by first");
    fs::write(d.join("shop/go"), "").unwrap();
    job(&d, &second, "done");
    ended("cancelled one first\ncancelled one first\ndone one second\n");
    until("both have told how it went", || {
        let is = |level: &str, text: &str| feed(&d, level) == vec![text; 2];
        let done = feed(&d, "plain")
            .iter()
            .filter(|t| *t == "Down: done")
            .count();
        (is("back", "Bad: failed. oh no") && done == 2).then_some(())
    });
}

/// A laptop may be closed for a weekend just when a job ends.
#[test]
fn a_job_that_ended_long_ago_is_cleared_up_before_it_is_forgotten() {
    let d = folder("weekend");
    make_repo(&d);
    let on = json!([{"when": "ended", "title": "Down", "run": "echo \"$PIPEFLOWS_JOB\" >> ended"}]);
    for (name, steps) in [
        ("outer", json!([call("inner", json!({}))])),
        ("inner", json!([step("a", json!({}))])),
    ] {
        let p = json!({"name": name, "about": "x", "input": "x", "steps": steps, "on": on});
        let file = d.join(format!("shop/.pipeflows/{name}.json"));
        fs::write(file, p.to_string()).unwrap();
    }
    let ended = || fs::read_to_string(d.join("shop/ended")).unwrap_or_default();
    let file = |id: &str| d.join(format!("home/jobs/{id}.json"));
    let read = |id: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(file(id)).unwrap()).unwrap()
    };
    let is_through = |id: &str| {
        let job = read(id);
        job["is_leaving"] == false && job["is_clearing"] == false
    };

    // Each is a job with the one that it called.
    let mut service = serve(&d);
    let jobs = [(); 3].map(|()| {
        let args = ["start", "--file", "shop/.pipeflows/outer.json", "it"];
        let (code, out, err) = run(&d, &args);
        assert_eq!(code, 0, "{err}");
        let id = out.trim().to_string();
        let called = job(&d, &id, "done")["children"]["inner"].clone();
        let called = called.as_str().unwrap().to_string();
        until("nothing is left to do", || {
            (is_through(&id) && is_through(&called)).then_some(())
        });
        [id, called]
    });
    service.end("-TERM");
    fs::remove_file(d.join("shop/ended")).unwrap();

    // As if the service had ended before it could do all of this, two days ago.
    let make_old = |id: &str, is_leaving: bool, is_clearing: bool| {
        let mut job = read(id);
        job["since"] = json!(job["since"].as_f64().unwrap() - 2.0 * 86_400.0);
        job["is_leaving"] = json!(is_leaving);
        job["is_clearing"] = json!(is_clearing);
        fs::write(file(id), job.to_string()).unwrap();
    };
    let [[whole, in_whole], [part, in_part], [nothing, in_nothing]] = &jobs;
    make_old(whole, true, true);
    make_old(in_whole, true, false);
    make_old(part, false, false);
    make_old(in_part, true, false); // only the called one has something left
    make_old(nothing, false, false);
    make_old(in_nothing, false, false);
    let work = d.join("home/work").join(whole);
    in_shop(
        &d,
        &format!("git worktree add -q --detach {}", work.display()),
    );

    // The second service finds nothing to do.
    for _ in 0..2 {
        fs::remove_file(d.join("home/state.json")).unwrap(); // that of the service before
        let mut service = serve(&d);
        until("all is done", || {
            jobs.iter().flatten().all(|id| is_through(id)).then_some(())
        });
        until("the state has none of them", || {
            let state = fs::read_to_string(d.join("home/state.json")).ok()?;
            let state: Value = serde_json::from_str(&state).unwrap();
            (state["jobs"] == json!([])).then_some(())
        });
        service.end("-TERM");
        assert!(!work.exists());
        assert_eq!(in_shop(&d, "git worktree list").lines().count(), 1);
        let ended = ended();
        let mut ended: Vec<&str> = ended.lines().collect();
        ended.sort_unstable();
        let mut expected = [whole, in_whole, in_part];
        expected.sort_unstable();
        assert_eq!(ended, expected);
    }
    let (_, out, _) = run(&d, &["past", "shop", "5"]);
    let past: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(past["jobs"].as_array().unwrap().len(), 6);
}

#[test]
fn what_is_said_while_the_service_is_down_is_kept() {
    let d = folder("down");
    fs::write(d.join("home/settings.json"), r#"{"stepMinutes": 7}"#).unwrap();
    let id = start(&d, &["touch ../ran"], &["x"]);
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    assert_eq!(run(&d, &["parallel", "3"]).0, 0);
    let mut service = serve(&d);
    job(&d, &id, "cancelled");
    assert!(!d.join("home/work/ran").exists());
    service.end("-TERM");
    let text = fs::read_to_string(d.join("home/settings.json")).unwrap();
    let settings: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(settings, json!({"stepMinutes": 7, "maxParallel": 3}));
}

/// What the feed says to the user, the newest first: the job, its title and project, and the text.
fn told_you(d: &Path) -> Vec<[String; 4]> {
    let state = fs::read_to_string(d.join("home/state.json")).unwrap_or("{}".into());
    let state: Value = serde_json::from_str(&state).unwrap();
    let feed = state["feed"].as_array().into_iter().flatten();
    feed.filter(|e| e["level"] == "you")
        .map(|e| ["job", "title", "project", "text"].map(|k| e[k].as_str().unwrap_or("").into()))
        .collect()
}

#[test]
fn a_job_whose_file_cannot_be_read_is_told_and_its_file_stays() {
    let d = folder("unread-job");
    let good = start(&d, &["true"], &["x"]);
    let old = include_str!("job-0.1.0.json").replace("\"waits\"", "\"weights\"");
    let files = [("no-field", &*old), ("no-json", "{")];
    let path = |id: &str| d.join(format!("home/jobs/{id}.json"));
    fs::create_dir_all(d.join("home/jobs")).unwrap();
    for (id, text) in files {
        fs::write(path(id), text).unwrap();
    }
    let _service = serve(&d);
    job(&d, &good, "done");
    let told = told_you(&d);
    assert_eq!(told.len(), 2, "{told:?}");
    for (id, title, project, why) in [
        ("no-field", "Make it blue", "shop", "missing field `waits`"),
        ("no-json", "", "", "EOF"),
    ] {
        let mut lines = told.iter();
        let line = lines.find(|line| line[0] == id).unwrap();
        assert_eq!((&*line[1], &*line[2]), (title, project));
        let path = path(id).display().to_string();
        assert!(line[3].contains(&path) && line[3].contains(why), "{line:?}");
    }
    for (id, text) in files {
        assert_eq!(fs::read_to_string(path(id)).unwrap(), text);
    }
}

/// Its caller would start it anew under the same id, over the file.
#[test]
fn a_called_job_whose_file_cannot_be_read_is_not_written_over() {
    let d = folder("unread-child");
    let _agents = Agents(&d);
    write_caller(&d);
    let mut service = serve_agents(&d, json!([{"sleep": 30}, {}]));
    let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    is_told(&d, 1);
    let child = job(&d, id, "working")["child"].clone();
    service.end("-TERM");
    let file = d.join(format!("home/jobs/{}.json", child.as_str().unwrap()));
    fs::write(&file, "{}").unwrap();

    let _service = serve_fakes(&d, &[]);
    job(&d, id, "waiting");
    assert_eq!(run(&d, &["answer", id, "1", "again"]).0, 0);
    assert_ne!(job(&d, id, "done")["children"]["sub"], child);
    assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
}

#[test]
fn a_start_that_cannot_be_read_is_told_and_kept() {
    let d = folder("unread-start");
    let id = start(&d, &["true"], &["Make it blue"]);
    let inbox = d.join("home/inbox");
    let start = fs::read_dir(&inbox).unwrap().next().unwrap().unwrap();
    let old = fs::read_to_string(start.path()).unwrap();
    let old = old.replace("\"waits\"", "\"weights\"");
    fs::remove_file(start.path()).unwrap();
    let files = [("1.json", &*old), ("2.json", "{")];
    for (name, text) in files {
        fs::write(inbox.join(name), text).unwrap();
    }
    // One that is no start is not kept.
    fs::write(inbox.join("3.json"), r#"{"cmd": "cancel", "job": "gone"}"#).unwrap();
    let _service = serve(&d);
    until("the inbox is empty", || {
        fs::read_dir(&inbox).unwrap().next().is_none().then_some(())
    });
    let told = told_you(&d);
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[0][..3], ["", "", ""]);
    assert_eq!(told[1][..3], [&*id, "Make it blue", "shop"]);
    assert!(told[1][3].contains("missing field `waits`"), "{told:?}");
    let kept = d.join("home/unread");
    assert_eq!(fs::read_dir(&kept).unwrap().count(), 2);
    for ((name, text), line) in files.iter().zip(told.iter().rev()) {
        let kept = kept.join(name);
        assert_eq!(&fs::read_to_string(&kept).unwrap(), text);
        assert!(line[3].contains(&kept.display().to_string()), "{line:?}");
    }
}

/// A service whose Herdr hangs in `read` or `kill` while there is a file `hang-read` or `hang-kill`. Then its process is in a file `hangs-read`.
fn serve_with_slow_herdr(d: &Path, answers: Value) -> Service {
    let mut service = serve_agents(d, answers);
    service.end("-TERM");
    let hc = fs::read_to_string(d.join("hc")).unwrap();
    let hang = "\nwhile (d.parent / f'hang-{a[0]}').exists(): (d.parent / f'hangs-{a[0]}').write_text(f'{os.getpid()}\\n'); time.sleep(0.05)\nlost = ";
    let slow = hc.replacen("\nlost = ", hang, 1);
    assert_ne!(hc, slow);
    fs::write(d.join("hc"), slow).unwrap();
    serve_fakes(d, &[])
}

/// Waits until Herdr hangs, and returns its process. That one outlives the service.
#[track_caller]
fn herdr_hangs(d: &Path, what: &str) -> String {
    until("Herdr hangs", || {
        let pid = fs::read_to_string(d.join(format!("hangs-{what}"))).ok()?;
        pid.strip_suffix('\n').map(String::from)
    })
}

fn kill(pid: &str) {
    let mut kill = Command::new("kill");
    assert!(kill.args(["-KILL", pid]).status().unwrap().success());
}

/// What an agent does to work until there is a file `go`.
const UNTIL_GO: &str = "until [ -e \"$FAKE/go\" ]; do sleep 0.05; done";

/// Another job runs from its start to its last step.
#[track_caller]
fn another_job_runs(d: &Path) {
    let other = start(d, &["true"], &["x"]);
    let log = d.join(format!("home/logs/{other}/001-s0.log"));
    until("another job runs", || log.exists().then_some(()));
}

#[test]
fn a_herdr_that_hangs_at_the_end_of_a_run_holds_up_nothing() {
    let d = folder("herdr-run");
    let _agents = Agents(&d);
    fs::write(d.join("hang-read"), "").unwrap();
    let answers =
        json!([{"sh": "echo first words", "outcome": "ask"}, {"sh": "echo second words"}]);
    let mut service = serve_with_slow_herdr(&d, answers);
    let id = start_agent(&d, &["it"]);
    herdr_hangs(&d, "read");
    is_awake(&d);
    // The next run is in the same tab, so it waits until the screen of this one was read.
    job(&d, &id, "waiting");
    assert_eq!(run(&d, &["answer", &id, "1", "reply", "yes"]).0, 0);
    job(&d, &id, "queued");
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(told(&d).len(), 1);
    fs::remove_file(d.join("hang-read")).unwrap();
    job(&d, &id, "done");
    let first = printed(&d, &id, "001-a");
    assert!(
        first.contains("first words") && !first.contains("second words"),
        "{first}"
    );
    // Its tab was closed only after this one was read.
    assert!(printed(&d, &id, "002-a").contains("second words"));

    // One that never answers holds up neither the job nor the end of the service.
    fs::write(d.join("queue.json"), r#"[{"outcome": "ask"}]"#).unwrap();
    fs::write(d.join("hang-read"), "").unwrap();
    fs::remove_file(d.join("hangs-read")).unwrap();
    let (code, _, err) = run(
        &d,
        &[
            "start",
            "--file",
            "shop/.pipeflows/p.json",
            "--set",
            "in-0=x",
        ],
    );
    assert_eq!(code, 0, "{err}");
    herdr_hangs(&d, "read");
    ends_in_time(&mut service);
    fs::remove_file(d.join("hang-read")).unwrap();
}

#[test]
fn a_herdr_that_hangs_at_the_end_of_a_job_holds_up_nothing() {
    let d = folder("herdr-job");
    let _agents = Agents(&d);
    let mut service = serve_with_slow_herdr(&d, json!([{"sh": UNTIL_GO}]));
    let id = start_agent(&d, &["it"]);
    is_told(&d, 1);
    fs::write(d.join("hang-kill"), "").unwrap();
    fs::write(d.join("go"), "").unwrap();
    let herdr = herdr_hangs(&d, "kill");
    is_awake(&d);
    another_job_runs(&d);
    let folders = ["tmp", "work"].map(|f| d.join("home").join(f).join(&id));
    let waits = || {
        job(&d, &id, "working");
        assert!(is_alive(&agents(&d)[0]));
        assert!(folders.iter().all(|f| f.exists()), "the agent is in them");
    };
    waits();
    service.end("-KILL");
    kill(&herdr);

    // The next service closes the tab, and only then the job is done.
    for old in ["hangs-kill", "home/state.json"] {
        fs::remove_file(d.join(old)).unwrap();
    }
    let _service = serve_fakes(&d, &[]);
    herdr_hangs(&d, "kill");
    waits();
    fs::remove_file(d.join("hang-kill")).unwrap();
    let j = job(&d, &id, "done");
    assert_eq!(j["results"].as_array().unwrap().len(), 1);
    assert!(!is_alive(&agents(&d)[0]));
    assert!(!folders.iter().any(|f| f.exists()));
    assert!(!feed(&d, "you").iter().any(|t| t.starts_with("Herdr")));
}

#[test]
fn a_herdr_that_is_away_at_the_end_of_a_job_is_told() {
    let d = folder("herdr-away");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([{"sh": UNTIL_GO}]));
    let id = start_agent(&d, &["it"]);
    is_told(&d, 1);
    until("its tab is known", || {
        job(&d, &id, "working")["terms"][0].as_str().map(|_| ())
    });
    fs::write(d.join("lost"), "9e9").unwrap();
    fs::write(d.join("go"), "").unwrap();
    until("it is cleared up", || {
        (job(&d, &id, "working")["note"] == "clears up its copy of the project").then_some(())
    });
    is_awake(&d);
    another_job_runs(&d);
    job(&d, &id, "working");
    job(&d, &id, "done");
    let said = "Herdr does not answer, so tabs of its agents may still be open";
    assert_eq!(feed(&d, "you"), [said]);
    for folder in ["tmp", "work"] {
        assert!(!d.join("home").join(folder).join(&id).exists());
    }
}

/// A service whose Herdr says no to `kill` while there is a file `refuse-kill`, and so on. That no is not JSON.
fn serve_with_refusing_herdr(d: &Path, answers: Value, settings: &str) -> Service {
    make_fakes(d, answers);
    fs::write(d.join("home/settings.json"), settings).unwrap();
    let hc = fs::read_to_string(d.join("hc")).unwrap();
    let refuse =
        "\nif (d.parent / f'refuse-{a[0]}').exists(): sys.exit(f'no {a[0]}\\nfor you')\nlost = ";
    let refusing = hc.replacen("\nlost = ", refuse, 1);
    assert_ne!(hc, refusing);
    fs::write(d.join("hc"), refusing).unwrap();
    serve_fakes(d, &[])
}

#[test]
fn an_agent_that_herdr_refuses_to_end_is_told() {
    let d = folder("herdr-refuses-kill");
    let _agents = Agents(&d);
    let settings = r#"{"pollSeconds": 0.03}"#;
    let _service = serve_with_refusing_herdr(&d, json!([{"sleep": 60}]), settings);
    let id = start_agent(&d, &["it"]);
    is_told(&d, 1);
    until("its tab is known", || {
        job(&d, &id, "working")["terms"][0].as_str().map(|_| ())
    });
    for what in ["interrupt", "kill"] {
        fs::write(d.join(format!("refuse-{what}")), "").unwrap();
    }
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    job(&d, &id, "cancelled");
    assert!(is_alive(&agents(&d)[0]));
    let why = format!(
        "Herdr reports an error ({} kill: no kill for you)",
        d.join("hc").display()
    );
    let told = feed(&d, "you");
    for may_be in [
        "A may still be at work",
        "tabs of its agents may still be open",
    ] {
        assert!(told.contains(&format!("{why}, so {may_be}")), "{told:?}");
    }
    assert!(!told.iter().any(|t| t.contains("does not answer")));
}

#[test]
fn what_herdr_refuses_while_an_agent_is_watched_is_shown() {
    for what in ["read", "send"] {
        let d = folder(&format!("herdr-refuses-{what}"));
        let _agents = Agents(&d);
        let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 0.1, "silentMinutes": 0.05}"#;
        let answers = json!([{"sh": UNTIL_GO, "forget": 1}, {}]);
        let _service = serve_with_refusing_herdr(&d, answers, settings);
        let id = start_agent(&d, &["it"]);
        until("its tab is known", || {
            job(&d, &id, "working")["terms"][0].as_str().map(|_| ())
        });
        let asks = |ask: &str| {
            until(ask, || {
                let text = fs::read_to_string(d.join("home/state.json")).unwrap();
                let state: Value = serde_json::from_str(&text).unwrap();
                let card = &state["cards"][0];
                (card["ask"] == ask).then(|| card["brief"].as_str().unwrap().to_string())
            })
        };
        fs::write(d.join("lost"), "9e9").unwrap();
        asks("Herdr does not answer. A may still be at work");

        // It answers again, and the agent has to be reminded.
        fs::write(d.join(format!("refuse-{what}")), "").unwrap();
        fs::write(d.join("go"), "").unwrap();
        fs::remove_file(d.join("lost")).unwrap();
        let hc = d.join("hc").display().to_string();
        let why = format!("Herdr reports an error ({hc} {what}: no {what} for you)");
        let brief = asks(&format!("{why}. A may still be at work"));
        assert!(
            brief.contains("It was at: Herdr reports an error"),
            "{brief}"
        );
        assert_eq!(told(&d).len(), 1);

        // The agent was not given up.
        fs::remove_file(d.join(format!("refuse-{what}"))).unwrap();
        job(&d, &id, "done");
        assert_eq!(agents(&d).len(), 1);
    }
}

/// A service whose Herdr does what it is asked, but hangs before it says so, while there is a file `hang-send` and so on.
/// Then there is a file `hangs-send`. All that it was asked is in the file `asked`.
fn serve_with_late_herdr(d: &Path, answers: Value, settings: &str) -> Service {
    make_fakes(d, answers);
    fs::write(d.join("home/settings.json"), settings).unwrap();
    let hc = fs::read_to_string(d.join("hc")).unwrap();
    let hang = r#"
open(d.parent / 'asked', 'a').write(a[0] + '\n')
def hang():
    while (d.parent / f'hang-{a[0]}').exists(): (d.parent / f'hangs-{a[0]}').touch(); time.sleep(0.05)
import atexit; atexit.register(hang)
lost = "#;
    let late = hc.replacen("\nlost = ", hang, 1);
    assert_ne!(hc, late);
    fs::write(d.join("hc"), late).unwrap();
    serve_fakes(d, &[])
}

/// The job is halted long before the call to Herdr would give up. Longer than two seconds, as a busy computer is slow.
#[track_caller]
fn is_soon(d: &Path, id: &str, status: &str) {
    let began = Instant::now();
    job(d, id, status);
    let took = began.elapsed();
    assert!(took < Duration::from_secs(8), "{status} after {took:?}");
}

fn was_interrupted(d: &Path) -> bool {
    let asked = fs::read_to_string(d.join("asked")).unwrap();
    asked.lines().any(|what| what == "interrupt")
}

/// The text has arrived, but only Herdr knows it. `is_first`: it is the work of the run, and not a reminder.
fn halt_while_a_send_hangs(is_first: bool, halt: &str, status: &str) {
    let d = folder(&format!("herdr-send-{is_first}-{halt}"));
    let _agents = Agents(&d);
    let before = if is_first {
        json!({"outcome": "ask"})
    } else {
        json!({"forget": 1})
    };
    let goes_on = json!({"sleep": 4, "sh": "touch \"$FAKE/went-on\""});
    fs::write(d.join("hang-send"), "").unwrap();
    // The service looks for a result every half second. The first message must not become a reminder until then.
    let quiet = if is_first { 5.0 } else { 0.3 };
    let settings = json!({"pollSeconds": 0.03, "quietSeconds": quiet}).to_string();
    let _service = serve_with_late_herdr(&d, json!([before, goes_on, {}]), &settings);
    let id = start_agent(&d, &["it"]);
    if is_first {
        job(&d, &id, "waiting");
        assert_eq!(run(&d, &["answer", &id, "1", "reply", "yes"]).0, 0);
    }
    is_told(&d, 2);
    assert!(d.join("hangs-send").exists() && !was_interrupted(&d));

    let args = if halt == "stop" {
        vec!["stop"]
    } else {
        vec![halt, &id]
    };
    assert_eq!(run(&d, &args).0, 0);
    is_soon(&d, &id, status);
    assert!(was_interrupted(&d));
    if halt == "stop" {
        std::thread::sleep(Duration::from_secs(5));
        assert!(!d.join("went-on").exists(), "it worked on");
        assert!(is_alive(&agents(&d)[0]), "it stays in its tab");
        fs::remove_file(d.join("hang-send")).unwrap();
        assert_eq!(run(&d, &["continue"]).0, 0);
        job(&d, &id, "done");
        assert_eq!((told(&d).len(), agents(&d).len()), (3, 1));
    }
}

#[test]
fn a_cancel_while_herdr_hangs_with_the_first_message() {
    halt_while_a_send_hangs(true, "cancel", "cancelled");
}

#[test]
fn a_cancel_while_herdr_hangs_with_a_reminder() {
    halt_while_a_send_hangs(false, "cancel", "cancelled");
}

#[test]
fn a_stop_while_herdr_hangs_with_the_first_message() {
    halt_while_a_send_hangs(true, "stop", "stopped");
}

#[test]
fn a_stop_while_herdr_hangs_with_a_reminder() {
    halt_while_a_send_hangs(false, "stop", "stopped");
}

#[test]
fn a_cancel_while_herdr_hangs_with_a_look_or_a_new_tab() {
    for what in ["get", "read", "run"] {
        let d = folder(&format!("herdr-hangs-{what}"));
        let _agents = Agents(&d);
        fs::write(d.join(format!("hang-{what}")), "").unwrap();
        let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 0.1}"#;
        let _service = serve_with_late_herdr(&d, json!([{"forget": 1}]), settings);
        let id = start_agent(&d, &["it"]);
        until("Herdr hangs", || {
            d.join(format!("hangs-{what}")).exists().then_some(())
        });
        assert_eq!(run(&d, &["cancel", &id]).0, 0);
        is_soon(&d, &id, "cancelled");
        assert!(!is_alive(&agents(&d)[0]), "{what}");
    }
}

/// When only the service ends, nobody interrupts the agent, and the next service gives it its work.
#[test]
fn a_service_that_ends_while_herdr_hangs_with_the_first_message() {
    let d = folder("herdr-send-end");
    let _agents = Agents(&d);
    fs::write(d.join("hang-send"), "").unwrap();
    let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 5}"#;
    let answers = json!([{"outcome": "ask"}, {"sleep": 1, "forget": 1}, {}]);
    let mut service = serve_with_late_herdr(&d, answers, settings);
    let id = start_agent(&d, &["it"]);
    job(&d, &id, "waiting");
    assert_eq!(run(&d, &["answer", &id, "1", "reply", "yes"]).0, 0);
    is_told(&d, 2);
    let began = Instant::now();
    service.end("-TERM");
    assert!(began.elapsed() < Duration::from_secs(8));
    assert!(!was_interrupted(&d));

    fs::remove_file(d.join("hang-send")).unwrap();
    let _service = serve_fakes(&d, &[]);
    job(&d, &id, "done");
    let calls = told(&d);
    assert_eq!((calls.len(), agents(&d).len()), (3, 1));
    let prompt = calls[2]["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("The user answered:\n\nyes"), "{prompt}");
    assert!(!was_interrupted(&d));
}

#[test]
fn a_big_tmpdir_holds_up_nothing() {
    let d = folder("big");
    let _service = serve(&d);
    let many = "cd \"$TMPDIR\"; seq 100000 | xargs touch";
    let id = start(&d, &[many], &["x"]);
    // How long so many files take is up to the disk, and to who else uses it. Only the service must be quick meanwhile.
    let patient = 180;
    until_within(patient, "it is cleared up", || {
        (job(&d, &id, "working")["note"] == "clears up its copy of the project").then_some(())
    });
    let tmp = d.join("home/tmp").join(&id);
    assert!(tmp.exists(), "the state says it before all is deleted");
    is_awake(&d);
    until_within(patient, "its temporary files are deleted", || {
        (!tmp.exists()).then_some(())
    });
    job(&d, &id, "done");
    assert!(!tmp.exists());
}

#[test]
fn a_tmpdir_that_cannot_be_deleted_is_told() {
    let d = folder("tmpdir");
    let _rights = Rights(&d);
    let _service = serve(&d);
    let id = start(
        &d,
        &["mkdir \"$TMPDIR/a\"; echo x > \"$TMPDIR/a/f\"; chmod 555 \"$TMPDIR/a\""],
        &["x"],
    );
    job(&d, &id, "done");
    let tmp = d.join("home/tmp").join(&id);
    if !tmp.exists() {
        return; // only root can delete it
    }
    let said = format!(
        "Its temporary files in {} could not be deleted. ",
        tmp.display()
    );
    let told = feed(&d, "you");
    assert!(told.len() == 1 && told[0].starts_with(&said), "{told:?}");
    assert!(!d.join("home/work").join(&id).exists());
}

/// Herdr took so long to open it that the job was over meanwhile.
#[test]
fn the_tab_of_a_try_that_came_too_late_is_closed_beside_the_work() {
    let d = folder("late-try");
    let _agents = Agents(&d);
    let mut service = serve_with_slow_herdr(&d, json!([]));
    let id = start(&d, &["true"], &["x"]);
    job(&d, &id, "done");
    let mut open = Command::new(d.join("hc"));
    open.args(["run", "--name", "late", "--cwd", "/", "--", "sleep", "60"]);
    assert!(open.env("FAKE", &d).output().unwrap().status.success());
    fs::write(d.join("hang-kill"), "").unwrap();
    let late = json!({"cmd": "tab", "job": id, "which": "Try", "address": "t1"});
    let file = d.join("home/inbox/1.json");
    fs::write(&file, late.to_string()).unwrap();
    let herdr = herdr_hangs(&d, "kill");
    is_awake(&d);
    job(&d, &id, "done");
    ends_in_time(&mut service);
    kill(&herdr);

    assert!(is_alive(&agents(&d)[0]));
    fs::remove_file(d.join("hang-kill")).unwrap();
    let _service = serve_fakes(&d, &[]);
    until("the next service closes it", || {
        (!is_alive(&agents(&d)[0]) && !file.exists()).then_some(())
    });
}

#[test]
fn a_talk_can_be_stopped_and_cancelled() {
    for is_down in [false, true] {
        let d = folder(&format!("halt-talk-{is_down}"));
        let _agents = Agents(&d);
        let mut service = serve_agents(&d, json!([{"forget": 1}, {"forget": 1}]));
        make_repo(&d);
        let step = json!({"id": "a", "title": "A", "kind": "agent", "talk": true, "needs": ["input"], "gives": "x", "do": "x"});
        let p = json!({"name": "p", "about": "x", "input": "x", "steps": [step]});
        fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
        let (code, out, err) = run(&d, &["start", "--file", "shop/.pipeflows/p.json", "it"]);
        assert_eq!(code, 0, "{err}");
        let id = out.trim();
        is_told(&d, 1);
        until("its tab is known", || {
            job(&d, id, "waiting")["terms"][0].as_str().map(|_| ())
        });
        if is_down {
            service.end("-KILL");
        }
        assert_eq!(run(&d, &["stop"]).0, 0);
        let _service = is_down.then(|| serve_fakes(&d, &[]));
        job(&d, id, "stopped");
        let cards = || {
            let state = fs::read_to_string(d.join("home/state.json")).unwrap();
            let state: Value = serde_json::from_str(&state).unwrap();
            state["cards"].as_array().unwrap().clone()
        };
        assert!(cards().is_empty());

        assert_eq!(run(&d, &["continue"]).0, 0);
        is_told(&d, 2);
        job(&d, id, "waiting");
        assert_eq!(cards()[0]["kind"], "talk");
        let calls = told(&d);
        assert_eq!(calls[0]["session"], calls[1]["session"]);
        let prompt = calls[1]["prompt"].as_str().unwrap();
        assert!(prompt.starts_with("You were interrupted."), "{prompt}");
        assert!(prompt.contains("only after a yes"), "{prompt}");

        assert_eq!(run(&d, &["cancel", id]).0, 0);
        job(&d, id, "cancelled");
        assert!(cards().is_empty());
        assert!(!is_alive(&agents(&d)[0]));
    }
}

#[test]
fn a_talk_takes_no_place_and_what_was_tried_is_closed_with_the_job() {
    let d = folder("talk");
    let _agents = Agents(&d);
    let mut service = serve_agents(&d, json!([{"forget": 1}]));
    make_repo(&d);
    let steps = json!([
        {"id": "plan", "title": "Plan", "kind": "agent", "talk": true, "needs": ["input"], "gives": "plan-out", "do": "x"},
        {"id": "ok", "title": "Your OK", "kind": "human", "needs": ["plan-out"], "gives": "ok-out", "ask": "Fine?", "try": "echo looks; sleep 60", "back": {"to": "plan", "max": 1}},
        {"id": "ship", "title": "Ship", "kind": "check", "needs": ["plan-out"], "gives": "shipped", "run": "true"},
    ]);
    let p = json!({"name": "talk", "about": "x", "input": "x", "steps": steps});
    let file = "shop/.pipeflows/talk.json";
    fs::write(d.join(file), p.to_string()).unwrap();
    let (code, out, err) = run(&d, &["start", "--file", file, "Lamp\nIt blinks"]);
    assert_eq!(code, 0, "{err}");
    let id = out.trim();
    let card = |kind: &str| {
        until(kind, || {
            let state = fs::read_to_string(d.join("home/state.json")).ok()?;
            let state: Value = serde_json::from_str(&state).unwrap();
            let card = state["cards"].as_array().unwrap().first().cloned();
            card.filter(|c| c["kind"] == kind)
        })
    };
    let first = card("talk");
    until("the agent has its work", || {
        (!told(&d).is_empty()).then_some(())
    });
    assert_eq!(run(&d, &["try", id]).0, 1, "nothing to start yet");

    // It outlives the service, and nobody pushes the agent while the user thinks.
    service.end("-TERM");
    let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 0.2, "silentMinutes": 0.005, "stepMinutes": 0.005}"#;
    fs::write(d.join("home/settings.json"), settings).unwrap();
    let _service = serve_fakes(&d, &[]);
    let other = start(&d, &["true"], &["x"]);
    job(&d, &other, "done");
    std::thread::sleep(Duration::from_secs(1));
    let now = card("talk");
    assert_eq!((&now["id"], &now["since"]), (&first["id"], &first["since"]));
    assert_eq!(told(&d).len(), 1);

    let with_input = |args: &[&str], input: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
        command
            .args(args)
            .env("PIPEFLOWS_HOME", d.join("home"))
            .env("PIPEFLOWS_HC", d.join("hc"))
            .env("PIPEFLOWS_APP", "true")
            .env("FAKE", &d)
            .env_remove("HC_TERMINAL_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        std::io::Write::write_all(&mut stdin, input.as_bytes()).unwrap();
        drop(stdin);
        let done = child.wait_with_output().unwrap();
        assert!(done.status.success(), "{args:?}");
        String::from_utf8(done.stdout).unwrap().trim().to_string()
    };
    let prompt = told(&d)[0]["prompt"].as_str().unwrap().to_string();
    let words: Vec<&str> = prompt.split_whitespace().collect();
    let ticket = words[words.iter().position(|w| *w == "hand-in").unwrap() + 2];
    with_input(
        &["hand-in", id, ticket, "done", "agreed"],
        "green\n--- for the user ---\n**New**\n- a green lamp",
    );
    let ok = card("ok");
    let expected = "\
### What this is about

Lamp

It was started with:

> Lamp
> It blinks

### What was done

**Plan**

**New**
- a green lamp

### What happened until now

- ✓ Plan

### What your answer does

- **Yes**: Ship → the job is finished
- **No, send it back**: back to “Plan” with your reason, and then on from there
- **Cancel the job**: the job ends here. Nothing that was done is undone";
    assert_eq!(ok["brief"], expected);

    assert_eq!(with_input(&["try", id], ""), "t2");
    let tried = agents(&d)[1].clone();
    assert!(is_alive(&tried));
    let number = ok["id"].to_string();
    assert_eq!(run(&d, &["answer", id, &number, "yes"]).0, 0);
    job(&d, id, "done");
    until("the tab is closed", || (!is_alive(&tried)).then_some(()));
}

/// What `numbers` says of a pipeline, for a user whose home is `me`.
fn numbers(d: &Path, name: &str) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
    command
        .args(["numbers", "--json", "--file"])
        .arg(d.join(format!("shop/.pipeflows/{name}.json")))
        .env("PIPEFLOWS_HOME", d.join("home"))
        .env("HOME", d.join("me"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("XDG_DATA_HOME");
    serde_json::from_slice(&command.output().unwrap().stdout).unwrap()
}

#[test]
fn prices_come_from_all_agents_and_outlive_their_conversations() {
    let d = folder("prices");
    make_repo(&d);
    let agent = json!({"id": "a", "title": "A", "kind": "agent", "needs": ["input"], "gives": "x", "do": "work"});
    let call = json!({"id": "sub", "title": "Sub", "kind": "pipeline", "pipeline": "inner", "with": {"input": "input"}, "gives": "y"});
    for (name, steps) in [("inner", json!([agent])), ("outer", json!([agent, call]))] {
        let p = json!({"name": name, "about": "x", "input": "x", "steps": steps});
        let file = d.join(format!("shop/.pipeflows/{name}.json"));
        fs::write(file, p.to_string()).unwrap();
    }
    let _agents = Agents(&d);
    let answers = json!([{"usd": 1, "written": 10}, {"usd": 2, "written": 20}]);
    let mut service = serve_agents(&d, answers);
    let (_, out, _) = run(&d, &["start", "--file", "shop/.pipeflows/outer.json", "it"]);
    let id = out.trim();
    job(&d, id, "done");
    service.end("-TERM");

    // OpenCode knows its conversations by folder and time only. This one began in the last step.
    let file = d.join(format!("home/jobs/{id}.json"));
    let mut outer: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let end = outer["since"].as_f64().unwrap();
    fs::create_dir_all(d.join("me/.local/share/opencode")).unwrap();
    let db = rusqlite::Connection::open(d.join("me/.local/share/opencode/opencode.db")).unwrap();
    db.execute_batch("create table session_v2 (directory, cost, tokens_output, tokens_reasoning, model, time_created)").unwrap();
    let work = d.join("home/work").join(id).display().to_string();
    let row = (
        &work,
        0.5,
        5,
        2,
        r#"{"id": "gpt-x"}"#,
        (end * 1000.0) as i64,
    );
    let insert = "insert into session_v2 values (?1, ?2, ?3, ?4, ?5, ?6)";
    db.execute(insert, row).unwrap();
    // A model whose price it does not know, and another folder.
    let row = (&work, 0.0, 100, 0, None::<&str>, (end * 1000.0) as i64);
    db.execute(insert, row).unwrap();
    db.execute(insert, ("/elsewhere", 9.0, 9, 9, "", (end * 1000.0) as i64))
        .unwrap();
    // The user has begun a new conversation in the tab, and that had a subagent. Its last line is not whole.
    let name = work.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let talks = d.join("me/.claude/projects").join(name);
    let said = |id: &str, model: &str, written: u64| {
        let message = json!({"id": id, "model": model, "usage": {"output_tokens": written}});
        json!({"type": "assistant", "timestamp": "2999-01-01T00:00:00.000Z", "message": message})
            .to_string()
    };
    let cost = r#"{"type":"cost-state","totalCostUSD":0.25}"#;
    let answer = said("1", "claude-y", 1000);
    let text = format!("{answer}\n{answer}\n{cost}\n{{\"usage\"");
    fs::write(talks.join("by-hand.jsonl"), text).unwrap();
    let deep = talks.join("by-hand/subagents/more");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("agent-1.jsonl"), said("2", "<synthetic>", 7)).unwrap();

    let look = || {
        let (outer, inner) = (numbers(&d, "outer"), numbers(&d, "inner"));
        assert_eq!((&outer["usd"], &outer["priced"]), (&json!(3.75), &json!(1)));
        let of = |n: &Value, i: usize| {
            ["usd", "written", "models"].map(|field| n["steps"][i][field].clone())
        };
        assert_eq!(
            of(&outer, 0),
            [json!(1.0), json!(10.0), json!(["claude-x"])]
        );
        assert_eq!(of(&outer, 1), [json!(2.75), json!(null), json!([])]);
        let models = json!(["claude-x", "claude-y", "gpt-x"]);
        assert_eq!(of(&inner, 0), [json!(2.75), json!(1134.0), models]);
        assert_eq!(outer["steps"][0]["share"], json!(1.0 / 3.75));
    };
    look();

    // The service keeps the prices of a job that has been over for a moment.
    outer["since"] = json!(end - 60.0);
    fs::write(&file, outer.to_string()).unwrap();
    let _service = serve_fakes(&d, &[]);
    until("the prices are kept", || {
        let kept = d.join(format!("home/prices/{id}.json"));
        kept.exists().then_some(())
    });
    fs::remove_dir_all(d.join("me")).unwrap();
    look();
}

/// Commands beside the work have some seconds to finish when the service ends, as no other service runs them again.
/// Only the `ended` ones it does, see `a_single_pipeline_is_free_after_the_last_commands_of_a_cancelled_job`.
#[test]
fn what_runs_beside_the_work_when_something_goes_back_and_the_service_ends() {
    let d = folder("beside");
    make_repo(&d);
    let steps = json!([
        step("make", json!({})),
        step(
            "look",
            json!({"run": "[ -e seen ] || { touch seen; echo bad; exit 1; }", "back": {"to": "make", "max": 1}})
        ),
    ]);
    let on = json!([
        {"when": "back", "title": "Back", "run": "echo \"$EVENT_PIPELINE, $EVENT_TEXT, $PIPEFLOWS_JOB\" > ../back"},
        {"when": "done", "title": "Quick", "run": "sleep 2; touch ../quick"},
        {"when": "done", "title": "Slow", "run": "echo $$ > ../pid; sleep 50"},
        {"when": "done", "title": "Later", "run": "touch ../later"},
    ]);
    let p = json!({"name": "p", "about": "x", "input": "x", "steps": steps, "on": on});
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let (code, id, err) = run(&d, &["start", "--file", "shop/.pipeflows/p.json", "it"]);
    assert_eq!(code, 0, "{err}");
    let mut service = serve(&d);
    job(&d, id.trim(), "done");
    service.end("-TERM");

    let back = fs::read_to_string(d.join("back")).unwrap();
    assert_eq!(back, format!("p, look: failed. bad, {}\n", id.trim()));
    assert!(d.join("quick").exists() && !d.join("later").exists());
    let pid = fs::read_to_string(d.join("pid")).unwrap();
    assert!(!is_alive(pid.trim()), "commands do not outlive the service");
    let state = fs::read_to_string(d.join("home/state.json")).unwrap();
    for text in [
        "Quick: done",
        "Slow: failed. The service ended",
        "Later: failed. The service ended",
    ] {
        assert!(state.contains(text), "{text}: {state}");
    }
}

/// A no or a failure that an `else` leads to the end is no `done`, but the caller goes on. One further up does not count.
#[test]
fn done_comes_only_without_a_failure_at_the_end() {
    let d = folder("done");
    make_repo(&d);
    let write = |name: &str, steps: Value| {
        let on = json!([
            {"when": "done", "title": "Done", "run": "echo \"$EVENT_PIPELINE\" >> ../done"},
            {"when": "ended", "title": "Ended", "run": "echo \"$EVENT_PIPELINE $EVENT_TEXT\" >> ../ended"},
        ]);
        let p = json!({"name": name, "about": "x", "input": "x", "steps": steps, "on": on});
        let file = format!("shop/.pipeflows/{name}.json");
        fs::write(d.join(file), p.to_string()).unwrap();
    };
    let ask = json!({"id": "ask", "title": "Ask", "kind": "human", "needs": ["input"], "gives": "ask-out", "ask": "Release it?", "else": "end"});
    write("no", json!([ask]));
    write(
        "failed",
        json!([step("a", json!({"run": "false", "else": "end"}))]),
    );
    write("bad", json!([step("a", json!({"run": "false"}))]));
    write(
        "failed-call",
        json!([
            call("bad", json!({"else": "end", "next": "z"})),
            step("z", json!({}))
        ]),
    );
    write(
        "later",
        json!([
            step("a", json!({"run": "false", "else": "z", "next": "z"})),
            step("z", json!({}))
        ]),
    );
    write("caller", json!([call("no", json!({}))]));
    // Here `else` is the name of a case.
    write(
        "case",
        json!([
            {"id": "r", "title": "R", "kind": "route", "needs": ["input"], "run": "echo else", "to": {"else": "end", "z": "z"}},
            step("z", json!({}))
        ]),
    );

    let _service = serve(&d);
    let lines = |file: &str| {
        let text = fs::read_to_string(d.join(file)).unwrap_or_default();
        text.lines().map(String::from).collect::<Vec<_>>()
    };
    for (name, ended, done) in [
        ("no", &["no"][..], &[][..]),
        ("failed", &["failed"], &[]),
        ("failed-call", &["bad", "failed-call"], &[]),
        ("later", &["later"], &["later"]),
        ("caller", &["no", "caller"], &["caller"]),
        ("case", &["case"], &["case"]),
    ] {
        for file in ["done", "ended"] {
            fs::write(d.join(file), "").unwrap();
        }
        let file = format!("shop/.pipeflows/{name}.json");
        let (code, id, err) = run(&d, &["start", "--file", &file, "it"]);
        assert_eq!(code, 0, "{err}");
        if ["no", "caller"].contains(&name) {
            let card = until("the user is asked", || {
                let text = fs::read_to_string(d.join("home/state.json")).ok()?;
                let state: Value = serde_json::from_str(&text).unwrap();
                state["cards"].get(0).cloned()
            });
            let of = card["job"].as_str().unwrap();
            let (code, _, err) = run(&d, &["answer", of, &card["id"].to_string(), "no"]);
            assert_eq!(code, 0, "{err}");
        }
        job(&d, id.trim(), "done");
        // They run one after the other, so with the last `ended` each `done` has run.
        until("all have ended", || {
            (lines("ended").len() >= ended.len()).then_some(())
        });
        let ended: Vec<_> = ended.iter().map(|n| format!("{n} done")).collect();
        assert_eq!(lines("ended"), ended, "{name}");
        assert_eq!(lines("done"), done, "{name}");
    }
}

/// What is in line has not started: not for the feed, and not for `on` of its caller. The place is also free only after `done`.
#[test]
fn a_single_pipeline_with_hooks_and_a_caller() {
    let d = folder("single-hooks");
    make_repo(&d);
    let write = |name: &str, p: Value| {
        let file = format!("shop/.pipeflows/{name}.json");
        fs::write(d.join(file), p.to_string()).unwrap();
    };
    write(
        "one",
        json!({"name": "one", "about": "x", "input": "x", "single": true, "steps": [step("a", json!({}))],
            "on": [{"when": "done", "title": "Done", "run": "echo done >> ../log; until [ -e ../go ]; do sleep 0.05; done"},
                   {"when": "ended", "hook": "after", "with": {"input": "input"}}]}),
    );
    write(
        "after",
        json!({"name": "after", "about": "x", "input": "x", "steps": [step("a", json!({}))]}),
    );
    write(
        "p",
        json!({"name": "p", "about": "x", "input": "x", "steps": [call("one", json!({}))],
            "on": [{"when": "started", "title": "Tell", "run": "echo started >> ../log"}]}),
    );
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 3}"#).unwrap();
    let _service = serve(&d);
    let hook = |input: &str| {
        let bin = env!("CARGO_BIN_EXE_pipeflows");
        let home = d.join("home");
        let home = home.display();
        in_shop(
            &d,
            &format!("PIPEFLOWS_HOME='{home}' '{bin}' hook one --set input={input}"),
        );
    };
    let count = |text: &str| feed(&d, "plain").iter().filter(|t| *t == text).count();
    let log = || fs::read_to_string(d.join("log")).unwrap_or_default();
    // Hooks are only for the projects that it knows.
    let (code, _, err) = run(&d, &["check", "shop/.pipeflows/one.json"]);
    assert_eq!(code, 0, "{err}");
    hook("first");
    until("its last command runs", || {
        (log() == "done\n").then_some(())
    });
    until("the hook of `ended` waits for nothing", || {
        (count("A hook started after from a") == 1).then_some(())
    });
    let (code, id, err) = run(&d, &["start", "--file", "shop/.pipeflows/p.json", "second"]);
    assert_eq!(code, 0, "{err}");
    let in_line = until("it is in line", || {
        let j = job(&d, id.trim(), "queued");
        let child = j["child"].as_str().map(String::from);
        child.filter(|_| j["note"].as_str().unwrap().contains("in use by first"))
    });
    hook("third");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(count("A hook started one from a"), 1);
    assert_eq!(count("one started, by one"), 0);

    // One that is cancelled in line has not begun, so its hooks are not pulled.
    assert_eq!(run(&d, &["cancel", id.trim()]).0, 0);
    job(&d, &in_line, "cancelled");
    assert_eq!(count("A hook started after from a"), 1);
    let (code, id, err) = run(&d, &["start", "--file", "shop/.pipeflows/p.json", "fourth"]);
    assert_eq!(code, 0, "{err}");
    job(&d, id.trim(), "queued");
    assert_eq!(log(), "done\n");
    fs::write(d.join("go"), "").unwrap();
    job(&d, id.trim(), "done");
    until("all is told", || {
        let is_all = count("A hook started one from a") == 2
            && count("one started, by one") == 1
            && count("A hook started after from a") == 3;
        (is_all && log() == "done\ndone\nstarted\ndone\n").then_some(())
    });
}

/// What the exam does not try of timers: the switch outlives the service, a changed timer waits for its next time,
/// and nothing is pulled while all is stopped or the project is closed.
#[test]
fn a_timer_that_was_changed_stopped_and_deleted() {
    let d = folder("timers");
    make_repo(&d);
    let file = "shop/.pipeflows/timers.json";
    let command = format!("echo x >> '{}'; false", d.join("log").display());
    let step = step("a", json!({"run": command, "else": "end"}));
    let p = json!({"name": "p", "about": "Looks", "input": "x", "steps": [step]});
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let ok = |args: &[&str]| {
        let (code, out, err) = run(&d, args);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    };
    let pulls = || fs::read_to_string(d.join("log")).unwrap_or_default().len() / 2;
    let timer = |what: &str, test: &dyn Fn(&Value) -> bool| {
        until(what, || {
            let state = fs::read_to_string(d.join("home/state.json")).ok()?;
            let state: Value = serde_json::from_str(&state).unwrap();
            state["timetable"].get(0).filter(|t| test(t)).cloned()
        })
    };
    let mut service = serve(&d);
    ok(&[
        "timer-save",
        "--file",
        file,
        "on",
        r#"{"every": "1h", "hook": "p"}"#,
    ]);
    let first = timer("it pulls at once", &|t| t["last"].is_number());
    until("its job runs", || (pulls() == 1).then_some(()));
    let about = until("one that failed stays", || {
        let state = fs::read_to_string(d.join("home/state.json")).ok()?;
        let state: Value = serde_json::from_str(&state).unwrap();
        let job = &state["jobs"][0];
        (job["status"] == "done").then(|| job["title"].as_str().unwrap().to_string())
    });
    assert!(about.starts_with("Looks · "), "{about}");
    assert!(feed(&d, "plain").contains(&"The timer started p from a".to_string()));

    let id = first["id"].as_str().unwrap();
    let other = r#"{"every": "2h", "hook": "p"}"#;
    ok(&["timer-save", "--file", file, "--instead", id, "on", other]);
    let second = timer("it is still on", &|t| t["every"] == "2h" && t["on"] == true);
    assert_eq!(second["last"], Value::Null);
    assert!(second["next"].as_f64() > first["next"].as_f64());
    let (code, _, err) = run(
        &d,
        &["timer-save", "--file", file, "--instead", id, "on", other],
    );
    assert_eq!((code, err.contains("no such timer")), (1, true), "{err}");

    // Off and on again would pull at once, but not while all is stopped, and not in a project that is closed.
    let id = second["id"].as_str().unwrap();
    service.end("-TERM");
    let service = serve(&d);
    assert!(ok(&["timers"]).contains(&format!("{id}  on   shop  every 2 h  → p")));
    ok(&["stop"]);
    ok(&["timer", id, "off"]);
    ok(&["timer", id, "on"]);
    timer("it is due", &|t| {
        t["next"].as_f64() < second["next"].as_f64() && t["on"] == true
    });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(pulls(), 1);
    fs::write(d.join("home/open.json"), "[]").unwrap();
    ok(&["continue"]);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(pulls(), 1);
    fs::remove_file(d.join("home/open.json")).unwrap();
    until("it makes up for that once", || (pulls() == 2).then_some(()));

    ok(&["timer-delete", id]);
    assert_eq!(fs::read_to_string(d.join(file)).unwrap(), "[]\n");
    until("nothing is kept of it", || {
        (fs::read_to_string(d.join("home/timers.json")).unwrap() == "{}\n").then_some(())
    });
    drop(service);
    assert_eq!(pulls(), 2);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "only a Mac is kept awake")]
fn a_mac_stays_awake_only_while_something_runs() {
    let d = folder("awake");
    // It tells the number of its process and its arguments.
    let fake = "#!/bin/sh\necho $$ \"$@\" >> \"${0%/*}/awake\"\nexec sleep 60\n";
    fs::write(d.join("caffeinate"), fake).unwrap();
    in_shop(&d, "chmod +x ../caffeinate");
    let mut path = std::ffi::OsString::from(&d);
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    let service = serve_with(&d, &[("PATH", Path::new(&path))]);

    let go = d.join("go");
    let wait = format!("until [ -e '{}' ]; do sleep 0.05; done", go.display());
    let ask = json!({"id": "ok", "title": "Ok", "kind": "human", "needs": ["a-out"], "ask": "Fine?", "gives": "yes"});
    let steps = json!([step("a", json!({"run": wait})), ask]);
    let id = start_first(&d, &[("p", steps)]);

    let said = until("it is kept awake", || {
        let said = fs::read_to_string(d.join("awake")).ok()?;
        said.ends_with('\n').then_some(said)
    });
    let (pid, args) = said.trim().split_once(' ').unwrap();
    assert_eq!(args, format!("-i -w {}", service.0.id()));
    std::thread::sleep(Duration::from_secs(1));
    assert!(is_alive(pid));
    fs::write(&go, "").unwrap();
    job(&d, &id, "waiting");
    until("a card may wait for a Mac that sleeps", || {
        (!is_alive(pid)).then_some(())
    });
    assert_eq!(fs::read_to_string(d.join("awake")).unwrap(), said, "once");
}

/// The exam turns notices off, so it does not see them.
#[test]
fn a_new_card_shows_one_notice() {
    let d = folder("notice");
    make_repo(&d);
    let ask = r#"-e "Fine", $(it's) `so`; \\ & <b>?"#;
    let step = json!({"id": "ok", "title": "OK", "kind": "human", "needs": ["input"], "gives": "yes", "ask": ask});
    let p = json!({"name": "p", "about": "x", "input": "x", "steps": [step]});
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let start = || {
        let (code, id, err) = run(&d, &["start", "--file", "shop/.pipeflows/p.json", "x"]);
        assert_eq!(code, 0, "{err}");
        job(&d, id.trim(), "waiting");
        id.trim().to_string()
    };

    // In the place of the programs of Linux and of macOS. It runs until the test has seen the card, but not forever.
    let (stand_in, empty) = (d.join("stand-in"), d.join("empty"));
    let shown = d.join("shown");
    let script = format!(
        "#!/bin/bash\ncd '{}'\nprintf '%s\\n' $$ \"$@\" >> shown\nfor i in {{1..300}}; do [ -e seen ] && exit 1; sleep 0.1; done\n",
        d.display()
    );
    for folder in [&stand_in, &empty] {
        fs::create_dir(folder).unwrap();
    }
    for name in ["notify-send", "osascript"] {
        let file = stand_in.join(name);
        fs::write(&file, &script).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let usual = std::env::var("PATH").unwrap();
    let path = format!("{}:{usual}", stand_in.display());
    let me = d.join("me"); // its folders come first on the PATH
    let with_stand_in = [("PATH", Path::new(&path)), ("HOME", &me)];

    let mut command = serve_command(&d, &with_stand_in);
    let service = Service(command.env_remove("PIPEFLOWS_QUIET").spawn().unwrap());
    start(); // the card is there while the program still runs
    let ends = format!("\nshop: needs you\n{ask}\n");
    let text = until("the notice", || {
        let text = fs::read_to_string(&shown).ok()?;
        text.ends_with(&ends).then_some(text)
    });
    assert_eq!(text.matches("needs you").count(), 1);
    let pid = text.lines().next().unwrap();
    fs::write(d.join("seen"), "").unwrap();
    until("not even a zombie is left", || {
        let ps = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
        ps.unwrap().stdout.is_empty().then_some(())
    });
    start();
    until("a notice for the second card", || {
        let text = fs::read_to_string(&shown).unwrap();
        (text.matches(&ends).count() == 2).then_some(())
    });
    drop(service);

    let service = serve_with(&d, &with_stand_in);
    start();
    std::thread::sleep(Duration::from_secs(1));
    let text = fs::read_to_string(&shown).unwrap();
    assert_eq!(text.matches("needs you").count(), 2, "quiet is quiet");
    drop(service);

    let mut command = serve_command(&d, &[("PATH", &empty), ("HOME", &me)]);
    let _service = Service(command.env_remove("PIPEFLOWS_QUIET").spawn().unwrap());
    let id = start();
    assert_eq!(run(&d, &["answer", &id, "1", "yes"]).0, 0);
    job(&d, &id, "done");
}
