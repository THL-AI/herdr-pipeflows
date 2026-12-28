//! What a command gets and leaves, and how the service ends and comes back.

use crate::help::{folder, run};
use crate::shared::*;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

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
    let old = include_str!("../job-0.1.0.json").replace("\"waits\"", "\"weights\"");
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

#[test]
fn a_big_tmpdir_holds_up_nothing() {
    let d = folder("big");
    let _service = serve(&d);
    let many = "cd \"$TMPDIR\"; seq 100000 | xargs touch";
    let id = start(&d, &[many], &["x"]);
    until("it is cleared up", || {
        (job(&d, &id, "working")["note"] == "clears up its copy of the project").then_some(())
    });
    let tmp = d.join("home/tmp").join(&id);
    assert!(tmp.exists(), "the state says it before all is deleted");
    is_awake(&d);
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
