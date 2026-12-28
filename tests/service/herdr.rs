//! A Herdr that is away, hangs or refuses.

use crate::help::{folder, run};
use crate::shared::*;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn log_and_try_wait_while_herdr_is_away() {
    let d = folder("away");
    let _agents = Agents(&d);
    let _service = serve_agents(&d, json!([]));
    let steps = json!([
        {"id": "a", "title": "A", "kind": "check", "needs": ["input"], "gives": "a-out", "run": "echo looks"},
        {"id": "ok", "title": "Ok", "kind": "human", "needs": ["a-out"], "gives": "ok-out", "ask": "Fine?", "try": "sleep 60"},
    ]);
    write_pipeline(&d, "p", steps, json!({}));
    let id = start_pipeline(&d, "p", &["x"]);
    let space = job(&d, &id, "waiting")["space"].clone();
    let away = |seconds: f64| {
        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
        let end = now.as_secs_f64() + seconds;
        fs::write(d.join("lost"), end.to_string()).unwrap();
    };
    let open = |what: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pipeflows"));
        command
            .args([what, &id])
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
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    job(&d, &id, "cancelled");
    until("the tabs are closed", || {
        (!agents(&d).iter().any(|pid| is_alive(pid))).then_some(())
    });
}

/// Puts these lines into the stand-in of Herdr, before it does what it is asked: `a[0]` is what that is, and `d.parent` the folder of the test.
fn herdr_first(d: &Path, lines: &str) {
    change_herdr(d, "\nlost = ", &format!("\n{lines}\nlost = "));
}

/// A service whose Herdr hangs in `read`, `kill` or `get` while there is a file `hang-read` and so on. Then its process is in a file `hangs-read`.
fn serve_with_slow_herdr(d: &Path, answers: Value) -> Service {
    make_fakes(d, answers);
    herdr_first(
        d,
        r"while (d.parent / f'hang-{a[0]}').exists(): (d.parent / f'hangs-{a[0]}').write_text(f'{os.getpid()}\n'); time.sleep(0.05)",
    );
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
    start_pipeline(&d, "p", &["--set", "in-0=x"]);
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
    herdr_first(
        d,
        r"if (d.parent / f'refuse-{a[0]}').exists(): sys.exit(f'no {a[0]}\nfor you')",
    );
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
                let state = state(&d);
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
    herdr_first(
        d,
        r"open(d.parent / 'asked', 'a').write(a[0] + '\n')
def hang():
    while (d.parent / f'hang-{a[0]}').exists(): (d.parent / f'hangs-{a[0]}').touch(); time.sleep(0.05)
import atexit; atexit.register(hang)",
    );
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

/// The first look at the agent comes only when it has done its work and has answered the user.
#[test]
fn an_agent_that_the_user_talked_with_before_the_first_look_is_not_reminded() {
    let d = folder("herdr-get");
    let _agents = Agents(&d);
    fs::write(d.join("hang-get"), "").unwrap();
    let _service = serve_with_slow_herdr(&d, json!([{"forget": 1}, {"forget": 1}, {}]));
    let id = start_agent(&d, &["it"]);
    is_told(&d, 1);
    let mut send = Command::new(d.join("hc"));
    send.args(["send", "t1", "Which color?"]).env("FAKE", &d);
    assert!(send.status().unwrap().success());
    until("both turns are over", || {
        let status = fs::read_to_string(d.join("terms/t1/status")).ok()?;
        let status: Value = serde_json::from_str(&status).ok()?;
        (status["turn"] == 2).then_some(())
    });
    fs::remove_file(d.join("hang-get")).unwrap();
    job(&d, &id, "waiting");
    assert_eq!(state(&d)["cards"][0]["kind"], "tab");
    assert_eq!(told(&d).len(), 2);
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
fn a_late_card_stays_the_same_while_the_words_of_the_error_change() {
    let d = folder("herdr-words");
    let _agents = Agents(&d);
    make_fakes(&d, json!([{"forget": 1}]));
    let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 0.1, "silentMinutes": 0.005}"#;
    fs::write(d.join("home/settings.json"), settings).unwrap();
    herdr_first(
        &d,
        "if a[0] == 'read': open(d.parent / 'refused', 'a').write('x'); sys.exit(f'no {time.time_ns()}')",
    );
    let _service = serve_fakes(&d, &[]);
    start_agent(&d, &["it"]);
    let card = || try_state(&d)?["cards"].as_array().unwrap().first().cloned();
    let first = until("it is late", card);
    assert_eq!(first["kind"], "late");
    let refused = || fs::read(d.join("refused")).unwrap().len();
    let before = refused();
    until("many more errors", || {
        (refused() > before + 10).then_some(())
    });
    let now = card().unwrap();
    assert_eq!((&now["id"], &now["ask"]), (&first["id"], &first["ask"]));
    assert_eq!(feed(&d, "you").len(), 1);
}
