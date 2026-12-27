//! `pipeflows rehearse` with real git. The exam does not try it.

use serde_json::{Value, json};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A folder for one test: the project `shop` with its remote `r.git`, and the pipeline `p` in it.
struct Shop(PathBuf);

impl Shop {
    fn new(test: &str) -> Shop {
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rehearse-{test}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("me")).unwrap();
        let shop = Shop(d.canonicalize().unwrap());
        shop.sh(
            "git init -q --bare -b main r.git && git init -q -b main shop && cd shop && echo a > a.txt && git add . && git commit -qm i
             git remote add origin ../r.git && git push -q origin main main:next main:refs/tags/v1 && git fetch -q && git remote set-head origin main
             mkdir .pipeflows",
            ".",
        );
        shop
    }

    fn command(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.0)
            .env("HOME", self.0.join("me"))
            .env("PIPEFLOWS_HOME", self.0.join("home"))
            .env("GH_TOKEN", "secret")
            .env("SSH_AUTH_SOCK", "/x")
            .env("HERDR_X", "/x");
        for who in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{who}_NAME"), "t");
            c.env(format!("GIT_{who}_EMAIL"), "t@t");
        }
        c
    }

    fn sh(&self, command: &str, folder: impl AsRef<Path>) -> String {
        let mut c = self.command("bash");
        c.args(["-ec", command]).current_dir(self.0.join(folder));
        let done = c.output().unwrap();
        let err = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{command}: {err}");
        String::from_utf8(done.stdout).unwrap()
    }

    fn file(&self) -> PathBuf {
        self.0.join("shop/.pipeflows/p.json")
    }

    /// Writes the pipeline. Each step is a `check` that gives r1, r2 and so on, except for what is said here.
    fn write(&self, steps: &[Value], more: Value) {
        let mut all = vec![];
        for (i, step) in (1..).zip(steps) {
            let mut needs = vec!["ticket".to_string()];
            needs.extend((1..i).map(|k| format!("r{k}")));
            let mut s = json!({"id": format!("s{i}"), "title": format!("Step {i}"), "kind": "check", "needs": needs, "gives": format!("r{i}")});
            for (key, value) in step.as_object().unwrap() {
                s[key] = value.clone();
            }
            all.push(s);
        }
        let mut p = json!({"name": "p", "about": "x", "inputs": {"ticket": "x"}, "steps": all});
        for (key, value) in more.as_object().unwrap() {
            p[key] = value.clone();
        }
        fs::write(self.file(), p.to_string()).unwrap();
    }

    /// `rehearse` with these arguments: the exit code, and all that was printed.
    fn run(&self, args: &[&str]) -> (i32, String) {
        let mut c = self.command(env!("CARGO_BIN_EXE_pipeflows"));
        let done = c.arg("rehearse").args(args).output().unwrap();
        let text = [done.stdout, done.stderr].concat();
        let text = String::from_utf8(text).unwrap().trim().to_string();
        (done.status.code().unwrap(), text)
    }

    fn good(&self, args: &[&str]) -> String {
        let (code, text) = self.run(args);
        assert_eq!(code, 0, "{text}");
        text
    }

    fn case(&self, name: &str) -> PathBuf {
        self.good(&["new", self.file().to_str().unwrap(), name])
            .into()
    }

    fn step(&self, case: &Path, step: &str, given: &[&str]) -> String {
        self.good(&[&["step", case.to_str().unwrap(), step], given].concat())
    }
}

fn run(command: &str) -> Value {
    json!({"run": command})
}

#[track_caller]
fn has(text: &str, words: &[&str]) {
    for w in words {
        assert!(text.contains(w), "no {w:?} in:\n{text}");
    }
}

#[test]
fn steps_run_like_real_ones_and_the_project_stays_as_it_was() {
    let shop = Shop::new("steps");
    shop.write(
        &[
            run(
                "git commit -q --allow-empty -m \"$IN_TICKET\"; git push -q origin HEAD:main; echo pushed",
            ),
            run("echo \"$IN_R1\"; exit 3"),
        ],
        json!({}),
    );
    let look = "git for-each-ref; git status --short; git worktree list; git -C ../r.git for-each-ref; cat .git/config";
    let before = shop.sh(look, "shop");
    let d = shop.case("normal");
    assert!(d.join("repo/.pipeflows/p.json").exists());
    let out = shop.step(&d, "s1", &["ticket=7 $(touch x)"]);
    has(
        &out,
        &["goes on to: Step 2", "on the remote: refs/heads/main "],
    );
    let out = shop.step(&d, "s2", &[]);
    has(&out, &["exit code 0\npushed", "the user gets a card"]);
    let subject = shop.sh("git log -1 --format=%s main", d.join("remote.git"));
    assert_eq!(subject.trim(), "7 $(touch x)");
    assert_eq!(shop.sh(look, "shop"), before);
    let main = |d: &Path| shop.sh("git rev-parse main", d.join("remote.git"));
    assert_ne!(main(&shop.case("other")), main(&d), "each case is fresh");
    shop.good(&["end", shop.file().to_str().unwrap()]);
    assert!(!d.parent().unwrap().exists());
}

/// So a hook or an alias of git starts us in a linked worktree.
#[test]
fn a_git_that_points_to_the_project_does_no_harm() {
    let shop = Shop::new("pointed");
    shop.write(
        &[run(
            "git commit -q --allow-empty -m rehearsed; git push -q origin HEAD:main; git log -1 --format=%s; echo \"[$GIT_DIR$GIT_INDEX_FILE]\"",
        )],
        json!({"setup": {"run": "git config x.y z; git rev-parse --git-common-dir"}}),
    );
    shop.sh("git commit -q --allow-empty -m unpushed", "shop");
    let look = "git for-each-ref; git symbolic-ref HEAD; git status --short; git worktree list; git -C ../r.git for-each-ref; cat .git/config; cksum .git/index";
    let before = shop.sh(look, "shop");
    let dir = shop.0.join("shop/.git");
    let pointed = |args: &[&str]| {
        let mut c = shop.command(env!("CARGO_BIN_EXE_pipeflows"));
        c.env("GIT_DIR", &dir)
            .env("GIT_INDEX_FILE", dir.join("index"));
        let done = c.arg("rehearse").args(args).output().unwrap();
        assert_eq!(shop.sh(look, "shop"), before, "{args:?}");
        let text = String::from_utf8([done.stdout, done.stderr].concat()).unwrap();
        assert!(done.status.success(), "{text}");
        text.trim().to_string()
    };
    let d = pointed(&["new", shop.file().to_str().unwrap(), "normal"]);
    has(&pointed(&["step", &d, "setup"]), &["/normal/repo/.git\n"]);
    let out = pointed(&["step", &d, "s1", "ticket=1"]);
    has(
        &out,
        &["rehearsed\n[]\n", "on the remote: refs/heads/main "],
    );
    pointed(&["push", &d, "main", "b.txt", "by others"]);
}

/// A real job then asks the remote. We refuse, as we only read the folder of the user.
#[test]
fn a_default_branch_that_is_not_known_is_not_guessed() {
    let shop = Shop::new("unknown");
    shop.write(&[run("ls; git log --format=%s origin/HEAD")], json!({}));
    let file = shop.file().display().to_string();
    let d = shop.case("normal");
    let mend = "git remote set-head origin --auto";
    let look = "git for-each-ref; cat .git/config";
    let refused = || {
        let before = shop.sh(look, "shop");
        let (code, out) = shop.run(&["new", &file, "normal"]);
        assert_eq!(code, 1, "{out}");
        has(&out, &["default branch", mend]);
        assert_eq!(out.lines().count(), 1, "{out}");
        assert_eq!(shop.sh(look, "shop"), before);
        assert!(d.join("case.json").exists(), "the old copy is still there");
    };
    shop.sh(
        "git remote set-head origin --delete; git checkout -q -b feat; echo b > b.txt; git add b.txt; git commit -qm feat",
        "shop",
    );
    refused();
    shop.sh("git push -q origin feat", "shop");
    refused();
    // It leads to a branch that is gone.
    shop.sh(
        "git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/gone",
        "shop",
    );
    refused();

    shop.sh(mend, "shop");
    let out = shop.step(&shop.case("normal"), "s1", &["ticket=1"]);
    assert!(out.starts_with("a.txt\ni\n-- exit code 0"), "{out}");
}

#[test]
fn a_project_without_a_remote() {
    let shop = Shop::new("alone");
    shop.sh(
        "git remote remove origin; git checkout -q -b feat; git commit -q --allow-empty -m feat",
        "shop",
    );
    shop.write(&[run("git remote; git log --format=%s")], json!({}));
    let out = shop.step(&shop.case("normal"), "s1", &["ticket=1"]);
    assert!(out.starts_with("feat\ni\n-- exit code 0"), "{out}");
}

#[test]
fn setup() {
    let shop = Shop::new("setup");
    shop.sh(
        "printf '.env\\ndeps/\\n' > .gitignore; git add .gitignore; git commit -qm x; git push -q origin main
         echo KEY=1 > .env; mkdir -p deps/one app; echo in > deps/one/f; ln -s one deps/link; echo mine > app/my.key; echo '*.key' >> .git/info/exclude",
        "shop",
    );
    shop.write(
        &[run("cat .env deps/link/f app/my.key")],
        json!({"setup": {"copy": [".env", "dep?", "*/*.key"], "run": "echo ready; echo b > a.txt"}}),
    );
    let d = shop.case("normal");
    let out = shop.step(&d, "setup", &[]);
    let words = [
        "copied: .env, dep?, */*.key",
        "ready\n-- exit code 0",
        "changed files that git keeps, and an agent could commit them:\n M a.txt",
    ];
    has(&out, &words);
    has(
        &shop.step(&d, "s1", &["ticket=7"]),
        &["KEY=1\nin\nmine\n-- exit code 0"],
    );

    shop.sh("echo x > open.txt", "shop");
    for (copy, words) in [
        ("open.txt", "does not ignore open.txt"),
        ("no*", "is no no*"),
    ] {
        shop.write(&[run("true")], json!({"setup": {"copy": [copy]}}));
        let (code, out) = shop.run(&["step", d.to_str().unwrap(), "setup"]);
        assert_eq!(code, 1);
        has(&out, &[words]);
    }
}

#[test]
fn nothing_leaves_the_computer() {
    let shop = Shop::new("leaves");
    shop.write(
        &[
            run(
                "echo \"[$GH_TOKEN$SSH_AUTH_SOCK$HERDR_X]\"; gh pr merge 5; curl x; deploy now; pipeflows hook next",
            ),
            run("git ls-remote https://example.com/x"),
        ],
        json!({}),
    );
    let d = shop.case("normal");
    let out = shop.step(&d, "s1", &["ticket=1"]);
    let words = [
        "[]",
        "no answers/gh to play: gh pr merge 5",
        "nothing is started: pipeflows hook next",
    ];
    has(&out, &words);
    let answers = d.with_file_name("answers");
    fs::write(
        answers.join("gh"),
        "echo \"merged $3\"; echo x >> \"$CASE/merged\"",
    )
    .unwrap();
    fs::write(answers.join("deploy"), "echo played").unwrap();
    let out = shop.step(&d, "s1", &[]);
    let words = [
        "merged 5",
        "played",
        "called: gh pr merge 5",
        "called: deploy now",
    ];
    has(&out, &words);
    assert!(d.join("merged").exists());
    let other = shop.step(&shop.case("other"), "s1", &["ticket=1"]);
    has(&other, &["merged 5"]); // the stand-ins are for all cases
    has(&shop.step(&d, "s2", &[]), &["'https' not allowed"]);
}

#[test]
fn without_stand_ins_nothing_runs() {
    let shop = Shop::new("colon");
    shop.sh(
        "mkdir real; echo 'echo x >> \"${0%/*}/ran\"' > real/deploy; chmod +x real/deploy",
        ".",
    );
    shop.write(&[run("deploy now")], json!({}));
    let path = format!("{}:{}", shop.0.join("real").display(), env!("PATH"));
    let refused = |home: &str, args: &[&str]| {
        let mut c = shop.command(env!("CARGO_BIN_EXE_pipeflows"));
        c.env("PATH", &path)
            .env("PIPEFLOWS_HOME", shop.0.join(home));
        let done = c.arg("rehearse").args(args).output().unwrap();
        assert!(!shop.0.join("real/ran").exists(), "the real program ran");
        assert_eq!(done.status.code(), Some(1));
        has(&String::from_utf8_lossy(&done.stderr), &["has a colon"]);
    };
    let d = shop.case("normal");
    fs::write(d.with_file_name("answers").join("deploy"), "echo played").unwrap();
    has(&shop.step(&d, "s1", &["ticket=1"]), &["played"]);
    // The data folder gets a colon after the case was made, then before, and at last the project has one.
    shop.sh("mv home ho:me", ".");
    let d = shop
        .0
        .join("ho:me")
        .join(d.strip_prefix(shop.0.join("home")).unwrap());
    refused("ho:me", &["step", d.to_str().unwrap(), "s1"]);
    refused("ho:me", &["new", shop.file().to_str().unwrap(), "other"]);
    shop.sh("mv shop a:b", ".");
    let file = shop.0.join("a:b/.pipeflows/p.json");
    refused("home", &["new", file.to_str().unwrap(), "normal"]);
    assert!(!shop.0.join("home").exists(), "nothing was made");
}

#[test]
fn routes_hooks_and_events() {
    let shop = Shop::new("routes");
    shop.write(
        &[
            json!({"kind": "route", "run": "echo \"$IN_TICKET\"", "to": {"a": "s2", "b": "end"}}),
            json!({"run": "echo no; false", "next": "s3", "else": "s3"}),
            run("echo \"[$IN_R2]\""),
        ],
        json!({"on": [
            {"when": "ended", "title": "Off", "needs": ["ticket"], "run": "gh label \"$IN_TICKET $EVENT_TEXT $EVENT_PIPELINE\"; pwd"},
            {"when": "done", "hook": "over", "with": {"n": "ticket"}},
        ]}),
    );
    let d = shop.case("normal");
    has(
        &shop.step(&d, "s1", &["ticket=b"]),
        &["goes on to: the end"],
    );
    has(&shop.step(&d, "s1", &["ticket=a"]), &["goes on to: Step 2"]);
    // By `else` the job goes on, and the steps after it get what this one said.
    has(&shop.step(&d, "s2", &[]), &["goes on to: Step 3"]);
    has(&shop.step(&d, "s3", &[]), &["[exit code 1\nno]"]);
    let out = shop.step(&d, "s1", &["ticket=c"]);
    has(&out, &["last line must be one of: a, b. It was: c"]);
    let out = shop.step(&d, "on:1", &[]);
    has(&out, &["called: gh label c\\ done\\ p", "/normal/repo\n"]);
    let out = shop.step(&d, "on:2", &[]);
    has(&out, &["hook over with {\"n\":\"c\"}"]);
}

#[test]
fn going_back_drops_the_results_in_between() {
    let shop = Shop::new("back");
    shop.write(
        &[
            json!({"kind": "agent", "do": "x"}),
            run("true"),
            json!({"kind": "human", "ask": "?"}),
            json!({"run": "[ -n \"$IN_R3\" ] && git fetch -q && git merge -q origin/main && cat b.txt && false", "back": {"to": "s1", "max": 2}}),
        ],
        json!({}),
    );
    let d = shop.case("normal");
    for (step, given) in [("s1", "r1=fixed"), ("s2", "ticket=1"), ("s3", "r3=yes")] {
        has(&shop.step(&d, step, &[given]), &["goes on to"]);
    }
    shop.good(&["push", d.to_str().unwrap(), "main", "b.txt", "by others"]);
    let out = shop.step(&d, "s4", &[]);
    let words = [
        "by others",
        "goes back to: Step 1, at most 2×",
        "dropped, to be made again: r2, r3",
    ];
    has(&out, &words);
    let out = shop.step(&d, "s4", &[]);
    has(&out, &["empty, as nothing gave it: r2, r3"]);
    let kept = || fs::read_to_string(d.join("case.json")).unwrap();
    has(&kept(), &["\"r1\":\"fixed\""]);
    shop.case("normal");
    assert!(!kept().contains("r1"), "the same name starts over");
}

#[test]
fn going_back_keeps_what_no_step_in_between_gave() {
    let shop = Shop::new("left-out");
    let to = json!({"big": "s3", "small": "s4"});
    shop.write(
        &[
            json!({"kind": "agent", "do": "x", "gives": "change"}),
            json!({"kind": "route", "needs": ["change"], "run": "echo small", "to": to}),
            json!({"needs": ["change"], "gives": "change", "run": "echo more", "next": "s4"}),
            json!({"needs": ["change"], "run": "echo \"<$IN_CHANGE>\"; false", "back": {"to": "s2", "max": 2}}),
        ],
        json!({}),
    );
    let d = shop.case("normal");
    let givers = || {
        let kept = fs::read_to_string(d.join("case.json")).unwrap();
        serde_json::from_str::<Value>(&kept).unwrap()["givers"].clone()
    };
    shop.step(&d, "s1", &["change=by hand"]);
    assert_eq!(givers()["change"], "s1");
    has(&shop.step(&d, "s2", &[]), &["goes on to: Step 4"]);
    for _ in 0..2 {
        let out = shop.step(&d, "s4", &[]);
        has(
            &out,
            &["<by hand>", "goes back to: Step 2", "nothing to drop"],
        );
    }

    // Now the step in between has run, and what it gave goes.
    shop.step(&d, "s3", &[]);
    assert_eq!(givers()["change"], "s3");
    let out = shop.step(&d, "s4", &[]);
    has(&out, &["more>", "dropped, to be made again: change"]);
    has(&shop.step(&d, "s4", &[]), &["<>"]);
}

#[test]
fn what_a_command_leaves_running_is_ended() {
    let shop = Shop::new("leftover");
    shop.write(&[run("sleep 60 & echo \"pid $!\"")], json!({}));
    let began = Instant::now();
    let out = shop.step(&shop.case("normal"), "s1", &["ticket=1"]);
    has(&out, &["pid ", "exit code 0"]);
    assert!(began.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_command_ends_when_rehearse_is_ended() {
    let shop = Shop::new("ended");
    shop.write(
        &[run(
            "sleep 7777 & echo $! > ../pid.new; mv ../pid.new ../pid; wait",
        )],
        json!({}),
    );
    // Ctrl-C reaches the whole group of `rehearse`, the others only itself.
    for (signal, group) in [("INT", "-"), ("TERM", ""), ("KILL", "")] {
        let d = shop.case("normal");
        let mut c = shop.command(env!("CARGO_BIN_EXE_pipeflows"));
        c.args(["rehearse", "step", d.to_str().unwrap(), "s1", "ticket=1"]);
        let mut rehearse = c.process_group(0).spawn().unwrap();
        within_seconds("the command starts", || d.join("pid").exists());
        let kill = format!("kill -{signal} -- {group}{}", rehearse.id());
        shop.sh(&kill, ".");
        assert!(!rehearse.wait().unwrap().success());
        let pid = fs::read_to_string(d.join("pid")).unwrap();
        let gone = format!("! kill -0 {}", pid.trim());
        within_seconds(&format!("{signal} ends sleep"), || {
            let mut c = shop.command("bash");
            c.args(["-c", &gone]).output().unwrap().status.success()
        });
    }
}

#[track_caller]
fn within_seconds(what: &str, is_so: impl Fn() -> bool) {
    let began = Instant::now();
    while !is_so() {
        assert!(began.elapsed() < Duration::from_secs(20), "not so: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_next_step_gets_what_a_real_run_gives() {
    let shop = Shop::new("same");
    shop.write(
        &[
            run("true"),
            run("[ \"$IN_R1\" = 'exit code 0' ] && printf '  a\\n'"),
            json!({"run": "[ \"$IN_R2\" = $'exit code 0\\n  a' ] && kill -9 $$", "next": "s4", "else": "s4"}),
            run("echo \"[$IN_R3]\"; echo \"$PATH\""),
        ],
        json!({}),
    );
    let d = shop.case("normal");
    shop.step(&d, "s1", &["ticket=1"]);
    has(&shop.step(&d, "s2", &[]), &["goes on to: Step 3"]);
    has(&shop.step(&d, "s3", &[]), &["-- exit code 137"]);
    let data = format!(":{}:", shop.0.join("home").display());
    has(&shop.step(&d, "s4", &[]), &["[exit code 137]\n", &data]);
}

#[test]
fn nobody_waits_for_what_has_left_the_group() {
    let shop = Shop::new("left");
    // In bash, `set -m` gives what runs in the background a group of its own. `setsid` is not on a Mac.
    shop.write(&[run("set -m; sleep 25 & echo \"pid $!\"")], json!({}));
    let d = shop.case("normal");
    let began = Instant::now();
    let out = shop.step(&d, "s1", &["ticket=1"]);
    has(&out, &["pid ", "exit code 0"]);
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_result_with_nul_reaches_the_next_step() {
    let shop = Shop::new("nul");
    shop.write(
        &[run("printf 'a\\0b'"), run("echo \"[$IN_R1]\"")],
        json!({}),
    );
    let d = shop.case("normal");
    shop.step(&d, "s1", &["ticket=1"]);
    has(&shop.step(&d, "s2", &[]), &["[exit code 0\nab]"]);
}

#[test]
fn mistakes() {
    let shop = Shop::new("mistakes");
    shop.write(&[run("true")], json!({}));
    let file = shop.file().display().to_string();
    let (code, out) = shop.run(&["end", &file]);
    assert_eq!(code, 1);
    has(&out, &["no copies"]);
    let d = shop.case("normal").display().to_string();
    let not_a_case = shop.0.join("shop").display().to_string();
    for (args, words) in [
        (vec!["new", &file, "../x"], "small letters"),
        (vec!["step", &d, "s9"], "There are: s1"),
        (vec!["step", &d, "on:0"], "no such entry"),
        (vec!["step", &d, "setup"], "no `setup`"),
        (vec!["step", &d, "s1", "nope=1"], "NAME=TEXT"),
        (vec!["step", &not_a_case, "s1"], "not the folder of a case"),
        (vec!["push", &d, "main", "../x", "x"], "a file in the repo"),
        (vec!["push", &d, "nope", "x", "x"], "nope"),
    ] {
        let (code, out) = shop.run(&args);
        assert_eq!(code, 1, "{args:?}: {out}");
        has(&out, &[words]);
    }
    shop.write(&[json!({"kind": "agent", "do": "x"})], json!({}));
    let (code, out) = shop.run(&["step", &d, "s1"]);
    assert_eq!(code, 1);
    has(&out, &["no command"]);
    assert_eq!(shop.run(&["new"]).0, 2);
    has(&shop.good(&[]), &["pipeflows rehearse new FILE CASE"]);
}
