//! What goes on beside the work: `on`, hooks, timers, `single`, prices, notices, and a Mac that stays awake.

use crate::help::{folder, run};
use crate::shared::*;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn a_single_pipeline_is_free_after_the_last_commands_of_a_cancelled_job() {
    let d = folder("single");
    make_repo(&d);
    // The first time the last command takes too long for this service.
    let down = "echo \"$EVENT_TEXT $EVENT_PIPELINE $IN_INPUT\" >> ended; [ -e again ] || { touch again; sleep 50; }; [ ! -e hold ] || until [ -e go ]; do sleep 0.05; done";
    let steps = json!([step(
        "a",
        json!({"run": "[ \"$IN_INPUT\" != first ] || sleep 50"})
    )]);
    let on = json!([
        {"when": "ended", "title": "Down", "needs": ["input"], "run": down},
        {"when": "ended", "title": "Bad", "run": "echo oh no; false"},
    ]);
    write_pipeline(&d, "one", steps, json!({"single": true, "on": on}));
    fs::write(d.join("shop/hold"), "").unwrap();
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 3}"#).unwrap();
    let start = |input: &str| start_pipeline(&d, "one", &[input]);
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

/// The time in line is in neither the state nor the numbers, and also not in the step that called the one in line.
#[test]
fn the_time_in_line_is_not_time_that_a_job_takes() {
    let d = folder("time-in-line");
    make_repo(&d);
    let steps = json!([step(
        "a",
        json!({"run": "[ \"$IN_INPUT\" != first ] || until [ -e ../go ]; do sleep 0.05; done"})
    )]);
    write_pipeline(&d, "one", steps, json!({"single": true}));
    let calls = json!([call("one", json!({"else": "end"}))]);
    write_pipeline(&d, "p", calls, json!({}));
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 3}"#).unwrap();
    let _service = serve(&d);
    let first = start_pipeline(&d, "one", &["first"]);
    job(&d, &first, "working");
    let second = start_pipeline(&d, "one", &["second"]);
    let third = start_pipeline(&d, "one", &["third"]);
    let caller = start_pipeline(&d, "p", &["fourth"]);
    let called = until("the called one is in line", || {
        let j = job(&d, &caller, "queued");
        j["child"].as_str().map(String::from)
    });
    let seconds = |id: &str| {
        numbers_with(&d, "one", &["--job", id])["seconds"]
            .as_f64()
            .unwrap()
    };
    std::thread::sleep(Duration::from_secs(7));
    assert_eq!(seconds(&second), 0.0);
    for id in [&third, &called] {
        assert_eq!(run(&d, &["cancel", id]).0, 0);
        assert_eq!(job(&d, id, "cancelled")["total"], 0);
        assert_eq!(seconds(id), 0.0);
    }
    // The caller had begun, but its step has only waited for one that never did.
    let j = job(&d, &caller, "done");
    assert!(j["total"].as_i64() >= Some(10), "{}", j["total"]);
    assert_eq!(j["spent"], json!([0]));

    put_beside(&d, "go");
    let total = &job(&d, &first, "done")["total"];
    assert!(total.as_i64() >= Some(10), "{total}");
    assert_eq!(job(&d, &second, "done")["total"], 0);
    let n = numbers_with(&d, "one", &["--job", &second]);
    let (whole, step) = (&n["seconds"], &n["steps"][0]["seconds"]);
    let more = whole.as_f64().unwrap() - step.as_f64().unwrap();
    assert!((0.0..4.0).contains(&more), "{whole}, its step {step}");
}

/// What `numbers` says of a pipeline, for a user whose home is `me`.
fn numbers(d: &Path, name: &str) -> Value {
    numbers_with(d, name, &[])
}

fn numbers_with(d: &Path, name: &str, more: &[&str]) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
    command
        .args(["numbers", "--json", "--file"])
        .arg(d.join(format!("shop/.pipeflows/{name}.json")))
        .args(more)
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
        write_pipeline(&d, name, steps, json!({}));
    }
    let _agents = Agents(&d);
    let answers = json!([{"usd": 1, "written": 10}, {"usd": 2, "written": 20}]);
    let mut service = serve_agents(&d, answers);
    let id = start_pipeline(&d, "outer", &["it"]);
    job(&d, &id, "done");
    service.end("-TERM");

    // OpenCode knows its conversations by folder and time only. This one began in the last step.
    let file = d.join(format!("home/jobs/{id}.json"));
    let mut outer: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let end = outer["since"].as_f64().unwrap();
    fs::create_dir_all(d.join("me/.local/share/opencode")).unwrap();
    let db = rusqlite::Connection::open(d.join("me/.local/share/opencode/opencode.db")).unwrap();
    db.execute_batch("create table session_v2 (directory, cost, tokens_output, tokens_reasoning, model, time_created)").unwrap();
    let work = d.join("home/work").join(&id).display().to_string();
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
    write_pipeline(&d, "p", steps, json!({"on": on}));
    let id = start_pipeline(&d, "p", &["it"]);
    let mut service = serve(&d);
    job(&d, &id, "done");
    service.end("-TERM");

    let back = fs::read_to_string(d.join("back")).unwrap();
    assert_eq!(back, format!("p, look: failed. bad, {id}\n"));
    assert!(d.join("quick").exists() && !d.join("later").exists());
    let pid = fs::read_to_string(d.join("pid")).unwrap();
    assert!(!is_alive(pid.trim()), "commands do not outlive the service");
    let state = state(&d).to_string();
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
        write_pipeline(&d, name, steps, json!({"on": on}));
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
        let id = start_pipeline(&d, name, &["it"]);
        if ["no", "caller"].contains(&name) {
            let card = until("the user is asked", || {
                try_state(&d)?["cards"].get(0).cloned()
            });
            let of = card["job"].as_str().unwrap();
            let (code, _, err) = run(&d, &["answer", of, &card["id"].to_string(), "no"]);
            assert_eq!(code, 0, "{err}");
        }
        job(&d, &id, "done");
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
    let on = json!([
        {"when": "done", "title": "Done", "run": "echo done >> ../log; until [ -e ../go ]; do sleep 0.05; done"},
        {"when": "ended", "hook": "after", "with": {"input": "input"}},
    ]);
    let quick = json!([step("a", json!({}))]);
    let single = json!({"single": true, "on": on});
    write_pipeline(&d, "one", quick.clone(), single);
    write_pipeline(&d, "after", quick, json!({}));
    let on = json!([{"when": "started", "title": "Tell", "run": "echo started >> ../log"}]);
    let calls = json!([call("one", json!({}))]);
    write_pipeline(&d, "p", calls, json!({"on": on}));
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
    let id = start_pipeline(&d, "p", &["second"]);
    let in_line = until("it is in line", || {
        let j = job(&d, &id, "queued");
        let child = j["child"].as_str().map(String::from);
        child.filter(|_| j["note"].as_str().unwrap().contains("in use by first"))
    });
    hook("third");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(count("A hook started one from a"), 1);
    assert_eq!(count("one started, by one"), 0);

    // One that is cancelled in line has not begun, so its hooks are not pulled.
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    job(&d, &in_line, "cancelled");
    assert_eq!(count("A hook started after from a"), 1);
    let id = start_pipeline(&d, "p", &["fourth"]);
    job(&d, &id, "queued");
    assert_eq!(log(), "done\n");
    fs::write(d.join("go"), "").unwrap();
    job(&d, &id, "done");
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
    write_pipeline(&d, "p", json!([step]), json!({"about": "Looks"}));
    let ok = |args: &[&str]| {
        let (code, out, err) = run(&d, args);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    };
    let pulls = || fs::read_to_string(d.join("log")).unwrap_or_default().len() / 2;
    let timer = |what: &str, test: &dyn Fn(&Value) -> bool| {
        until(what, || {
            let state = try_state(&d)?;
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
        let state = try_state(&d)?;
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

/// When the timer is due again and its pipeline is not `single` any more, the job in line begins, however old it is.
#[test]
fn a_job_of_a_timer_that_leaves_the_line_has_just_begun() {
    let d = folder("timer-leaves-line");
    let wait = "until [ -e ../go ]; do sleep 0.05; done";
    let steps = json!([step("a", json!({"run": wait}))]);
    write_pipeline(&d, "p", steps.clone(), json!({"single": true}));
    fs::write(d.join("home/settings.json"), r#"{"maxParallel": 3}"#).unwrap();
    let _service = serve(&d);
    let first = start_pipeline(&d, "p", &["first"]);
    job(&d, &first, "working");
    let timer = r#"{"every": "1h", "hook": "p"}"#;
    let file = "shop/.pipeflows/timers.json";
    assert_eq!(run(&d, &["timer-save", "--file", file, "on", timer]).0, 0);
    let second = until("the job of the timer is in line", || {
        let state = try_state(&d)?;
        let mut jobs = state["jobs"].as_array().unwrap().iter();
        let job = jobs.find(|j| j["id"] != *first && j["status"] == "queued")?;
        job["id"].as_str().map(String::from)
    });
    std::thread::sleep(Duration::from_secs(7));
    write_pipeline(&d, "p", steps, json!({}));
    let timer = state(&d)["timetable"][0]["id"].clone();
    for (word, is_on) in [("off", false), ("on", true)] {
        assert_eq!(run(&d, &["timer", timer.as_str().unwrap(), word]).0, 0);
        until("the timer is switched", || {
            (try_state(&d)?["timetable"][0]["on"] == is_on).then_some(())
        });
    }
    assert_eq!(job(&d, &second, "working")["total"], 0);
    put_beside(&d, "go");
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
    write_pipeline(&d, "p", json!([step]), json!({}));
    let start = || {
        let id = start_pipeline(&d, "p", &["x"]);
        job(&d, &id, "waiting");
        id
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
