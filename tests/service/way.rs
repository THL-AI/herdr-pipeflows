//! The way of a job through its steps: a failure, a no, back, and calls.

use crate::help::{folder, run};
use crate::shared::*;
use serde_json::{Value, json};
use std::fs;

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
