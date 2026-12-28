//! The copy of the project, and git.

use crate::help::{folder, run};
use crate::shared::*;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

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
