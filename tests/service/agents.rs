//! Agents in their tabs, and talks.

use crate::help::{folder, run};
use crate::shared::*;
use serde_json::{Value, json};
use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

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

/// The caller goes on in the same copy, so the agent must not work there any more. `can_interrupt`: whether Herdr does that.
fn cancel_below(test: &str, can_interrupt: bool) {
    let d = folder(test);
    let _agents = Agents(&d);
    write_caller(&d);
    // Left alone, the first one writes into the copy while the second one is there.
    let answers = json!([{"sleep": 5, "sh": "touch \"$FAKE/went-on\""}, {"sleep": 6}]);
    make_fakes(&d, answers);
    let settings = r#"{"pollSeconds": 0.03, "quietSeconds": 30, "stepMinutes": 0.02}"#;
    fs::write(d.join("home/settings.json"), settings).unwrap();
    if !can_interrupt {
        change_herdr(&d, "(me / \"interrupt\").touch()", "sys.exit(\"no\")");
    }
    let _service = serve_fakes(&d, &[]);
    let id = start_pipeline(&d, "outer", &["it"]);
    let first = job(&d, &id, "waiting")["child"].clone();
    let first = first.as_str().unwrap();
    assert_eq!(run(&d, &["answer", first, "1", "cancel"]).0, 0);
    job(&d, first, "cancelled");
    until("the caller asks", || {
        (job(&d, &id, "waiting")["child"] == Value::Null).then_some(())
    });
    assert_eq!(run(&d, &["answer", &id, "1", "again"]).0, 0);
    job(&d, &id, "done");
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

fn ask_about_draft() -> Value {
    json!({"id": "ok", "title": "ok", "kind": "human", "needs": ["draft"], "gives": "yes", "ask": "Fine?"})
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
    let id = start_pipeline(&d, "outer", &["it"]);
    is_told(&d, 1);
    let child = until("the tab of the agent is known", || {
        let child = job(&d, &id, "working")["child"].clone();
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
    job(&d, &id, "waiting");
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
    let id = start_pipeline(&d, "outer", &["it"]);
    is_told(&d, 1);
    let child = job(&d, &id, "working")["child"].clone();
    assert_eq!(run(&d, &["cancel", &id]).0, 0);
    let j = job(&d, &id, "cancelled");
    assert_eq!(j["states"], json!(["cancelled"]));
    job(&d, child.as_str().unwrap(), "cancelled");
    assert!(!is_alive(&agents(&d)[0]));
    assert!(!d.join("home/work").join(&id).exists() && !d.join("home/tmp").join(&id).exists());
    let (code, _, err) = run(&d, &["cancel", &id]);
    assert_eq!((code, err.contains("is over already")), (1, true), "{err}");
}

#[test]
fn a_talk_can_be_stopped_and_cancelled() {
    for is_down in [false, true] {
        let d = folder(&format!("halt-talk-{is_down}"));
        let _agents = Agents(&d);
        let mut service = serve_agents(&d, json!([{"forget": 1}, {"forget": 1}]));
        let step = json!({"id": "a", "title": "A", "kind": "agent", "talk": true, "needs": ["input"], "gives": "x", "do": "x"});
        write_pipeline(&d, "p", json!([step]), json!({}));
        let id = start_pipeline(&d, "p", &["it"]);
        is_told(&d, 1);
        until("its tab is known", || {
            job(&d, &id, "waiting")["terms"][0].as_str().map(|_| ())
        });
        if is_down {
            service.end("-KILL");
        }
        assert_eq!(run(&d, &["stop"]).0, 0);
        let _service = is_down.then(|| serve_fakes(&d, &[]));
        job(&d, &id, "stopped");
        let cards = || state(&d)["cards"].as_array().unwrap().clone();
        assert!(cards().is_empty());

        assert_eq!(run(&d, &["continue"]).0, 0);
        is_told(&d, 2);
        job(&d, &id, "waiting");
        assert_eq!(cards()[0]["kind"], "talk");
        let calls = told(&d);
        assert_eq!(calls[0]["session"], calls[1]["session"]);
        let prompt = calls[1]["prompt"].as_str().unwrap();
        assert!(prompt.starts_with("You were interrupted."), "{prompt}");
        assert!(prompt.contains("only after a yes"), "{prompt}");

        assert_eq!(run(&d, &["cancel", &id]).0, 0);
        job(&d, &id, "cancelled");
        assert!(cards().is_empty());
        assert!(!is_alive(&agents(&d)[0]));
    }
}

#[test]
fn a_talk_takes_no_place_and_what_was_tried_is_closed_with_the_job() {
    let d = folder("talk");
    let _agents = Agents(&d);
    let mut service = serve_agents(&d, json!([{"forget": 1}]));
    let steps = json!([
        {"id": "plan", "title": "Plan", "kind": "agent", "talk": true, "needs": ["input"], "gives": "plan-out", "do": "x"},
        {"id": "ok", "title": "Your OK", "kind": "human", "needs": ["plan-out"], "gives": "ok-out", "ask": "Fine?", "try": "echo looks; sleep 60", "back": {"to": "plan", "max": 1}},
        {"id": "ship", "title": "Ship", "kind": "check", "needs": ["plan-out"], "gives": "shipped", "run": "true"},
    ]);
    write_pipeline(&d, "talk", steps, json!({}));
    let id = start_pipeline(&d, "talk", &["Lamp\nIt blinks"]);
    let card = |kind: &str| {
        until(kind, || {
            let state = try_state(&d)?;
            let card = state["cards"].as_array().unwrap().first().cloned();
            card.filter(|c| c["kind"] == kind)
        })
    };
    let first = card("talk");
    until("the agent has its work", || {
        (!told(&d).is_empty()).then_some(())
    });
    assert_eq!(run(&d, &["try", &id]).0, 1, "nothing to start yet");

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
        &["hand-in", &id, ticket, "done", "agreed"],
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

    assert_eq!(with_input(&["try", &id], ""), "t2");
    let tried = agents(&d)[1].clone();
    assert!(is_alive(&tried));
    let number = ok["id"].to_string();
    assert_eq!(run(&d, &["answer", &id, &number, "yes"]).0, 0);
    job(&d, &id, "done");
    until("the tab is closed", || (!is_alive(&tried)).then_some(()));
}

#[test]
fn the_next_question_in_the_tab_gets_a_card_of_its_own() {
    let d = folder("next-question");
    let _agents = Agents(&d);
    // It goes from one question to the next in one move, so nobody can see it at work in between.
    let sh = r#"
        ask() {
            printf '{"status": {"state": "blocked", "msg": "%s"}, "turn": 0}' "$1" > "$TERM_DIR/asks"
            mv "$TERM_DIR/asks" "$TERM_DIR/status"
            until [ -e "$FAKE/$2" ]; do sleep 0.05; done
        }
        ask "" one; ask "may I read?" two; ask "may I delete?" three"#;
    let _service = serve_agents(&d, json!([{"sh": sh}]));
    let id = start_agent(&d, &["it"]);
    let questions = [
        ("A needs an answer in its tab", "one"),
        ("A asks: may I read?", "two"),
        ("A asks: may I delete?", "three"),
    ];
    let mut shown = Duration::ZERO;
    for (n, (ask, answer)) in questions.iter().enumerate() {
        let card = || {
            let cards = try_state(&d)?["cards"].as_array().unwrap().clone();
            assert!(cards.len() <= 1, "{cards:?}");
            cards.into_iter().find(|c| c["ask"] == *ask)
        };
        let first = until(ask, card);
        assert_eq!(
            (&first["id"], &first["kind"]),
            (&json!(n + 1), &json!("tab"))
        );
        // Many looks later it is still the same.
        let wait = Duration::from_secs(1);
        std::thread::sleep(wait);
        shown += wait;
        let now = card().expect(ask);
        assert_eq!((&now["id"], &now["since"]), (&first["id"], &first["since"]));
        fs::write(d.join(answer), "").unwrap();
    }
    let j = job(&d, &id, "done");
    assert!(state(&d)["cards"].as_array().unwrap().is_empty());
    let mut told: Vec<String> = feed(&d, "you");
    told.reverse();
    assert_eq!(told, questions.map(|(ask, _)| ask));

    let file = j["file"].as_str().unwrap();
    let (code, out, err) = run(&d, &["numbers", "--file", file, "--job", &id, "--json"]);
    assert_eq!(code, 0, "{err}");
    let numbers: Value = serde_json::from_str(&out).unwrap();
    let seconds = |of: &Value, what: &str| of[what].as_f64().unwrap();
    let step = &numbers["steps"][0];
    let waited = seconds(step, "waited");
    assert!(waited >= shown.as_secs_f64(), "{waited}");
    let both = waited + seconds(step, "seconds");
    assert!(both <= seconds(&numbers, "seconds"), "counted twice: {out}");
}
