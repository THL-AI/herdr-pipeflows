//! What the exam does not try of the commands that need no service.

mod help;

use help::{command, folder, pipeline, run};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn list(d: &Path) -> Vec<Value> {
    let (code, out, err) = run(d, &["list"]);
    assert_eq!(code, 0, "{err}");
    serde_json::from_str(&out).unwrap()
}

#[test]
fn a_broken_file_hides_no_other() {
    let d = folder("broken");
    let calls = |name| json!({"kind": "pipeline", "pipeline": name, "with": {"input": "input"}});
    for (name, text) in [
        ("good", pipeline("good", command("true"))),
        ("half", "{".into()),
        ("one", pipeline("one", calls("two"))),
        ("two", pipeline("two", calls("one"))),
    ] {
        fs::write(d.join(format!("shop/.pipeflows/{name}.json")), text).unwrap();
    }
    fs::write(d.join("shop/.pipeflows/bytes.json"), b"\xff").unwrap();
    fs::create_dir(d.join("shop/.pipeflows/folder.json")).unwrap();
    assert_eq!(list(&d), [] as [Value; 0], "nothing is known yet");
    let (code, _, err) = run(&d, &["check", "shop/.pipeflows/one.json"]);
    assert_eq!(code, 1);
    assert!(
        err.contains("leads back to itself: one → two → one"),
        "{err}"
    );
    assert_eq!(list(&d), [] as [Value; 0], "a mistake is not remembered");

    assert_eq!(run(&d, &["check", "shop/.pipeflows/good.json"]).0, 0);
    let all = list(&d);
    let right: Vec<_> = all.iter().filter(|p| p.get("error").is_none()).collect();
    assert_eq!((all.len(), right.len()), (6, 1));
    assert_eq!(right[0]["name"], "good");
}

#[test]
fn private_pipelines() {
    let d = folder("private");
    let file = "home/private/work/p.json";
    fs::write(d.join(file), pipeline("p", command("true"))).unwrap();
    assert_eq!(run(&d, &["check", file]).0, 0);
    assert_eq!(
        (&list(&d)[0]["project"], &list(&d)[0]["repo"]),
        (&json!("work"), &json!(null))
    );
    assert_eq!(run(&d, &["unseen", "--file", file]).0, 1);
    fs::write(d.join("home/private/work/.repo"), "\"/some/shop\"").unwrap();
    assert_eq!(list(&d)[0]["repo"], "/some/shop");
}

#[test]
fn commands_are_read_by_bash_and_looked_at_for_a_mac() {
    let d = folder("bash");
    let check = |command_: &str| {
        fs::write(
            d.join("shop/.pipeflows/p.json"),
            pipeline("p", command(command_)),
        )
        .unwrap();
        run(&d, &["check", "shop/.pipeflows/p.json"])
    };
    let (code, _, err) = check("if true; then echo");
    assert_eq!(code, 1);
    assert!(
        err.contains("step `a`: bash cannot read its command"),
        "{err}"
    );
    assert_eq!(check("echo \0").0, 1);
    let (_, out, _) = check("set -e\nsed -i s/a/b/ x\ncd x; timeout 5 ls");
    assert!(out.contains("runs: sed -i s/a/b/ x  (+2 lines)"), "{out}");
    assert!(out.contains("not run on a Mac: sed -i, timeout 5"), "{out}");
    assert!(!check("sed -i '' s/a/b/ x").1.contains("Mac"));
}

#[test]
fn commands_are_read_by_the_bash_that_runs_them() {
    let d = folder("which-bash");
    let file = "shop/.pipeflows/p.json";
    fs::write(d.join(file), pipeline("p", command("true"))).unwrap();
    assert_eq!(run(&d, &["check", file]).0, 0);
    // The data folder is on the PATH of jobs, but not on that of this test.
    let bash = d.join("home/bash");
    fs::write(&bash, "#!/bin/sh\necho the bash of jobs >&2\nexit 1\n").unwrap();
    fs::set_permissions(&bash, fs::Permissions::from_mode(0o755)).unwrap();
    let (code, _, err) = run(&d, &["check", file]);
    assert_eq!(code, 1);
    assert!(
        err.contains("bash cannot read its command: the bash of jobs"),
        "{err}"
    );
}

#[test]
fn an_agent_is_looked_for_where_commands_find_it() {
    let d = folder("installed");
    let mut p: Value = serde_json::from_str(&pipeline("p", command("true"))).unwrap();
    p["steps"][0] = json!({"id": "a", "title": "A", "kind": "agent", "agent": "myagent", "needs": ["input"], "gives": "x", "do": "x"});
    fs::write(d.join("shop/.pipeflows/p.json"), p.to_string()).unwrap();
    let is_missing = || {
        let done = Command::new(env!("CARGO_BIN_EXE_pipeflows"))
            .args(["check", "shop/.pipeflows/p.json"])
            .current_dir(&d)
            .env("HOME", d.join("me"))
            .env("PIPEFLOWS_HOME", d.join("home"))
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .output()
            .unwrap();
        assert!(done.status.success());
        String::from_utf8_lossy(&done.stdout).contains("myagent is not installed")
    };
    let install = |folder: &str| {
        fs::create_dir_all(d.join(folder)).unwrap();
        let file = d.join(folder).join("myagent");
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        file
    };
    assert!(is_missing());
    let file = install("me/.bun/bin");
    assert!(!is_missing());
    fs::remove_file(file).unwrap();

    // What the service has kept of the login shell of the user.
    install("only the shell/bin");
    assert!(is_missing());
    let path = format!("/bin:{}", d.join("only the shell/bin").display());
    fs::write(d.join("home/path.json"), json!(path).to_string()).unwrap();
    assert!(!is_missing());
}

#[test]
fn a_hook_is_looked_for_in_all_folders_of_the_project() {
    let d = folder("listeners");
    let write = |file: &str, text: &str| fs::write(d.join(file), text).unwrap();
    let check = |file: &str| {
        let (code, out, err) = run(&d, &["check", file]);
        assert_eq!(code, 0, "{err}");
        out
    };
    let with = |name: &str, key: &str, value: Value| {
        let mut p: Value = serde_json::from_str(&pipeline(name, command("true"))).unwrap();
        p[key] = value;
        p.to_string()
    };
    let pulls = json!([{"when": "done", "hook": "news"}]);
    let (ours, private) = ("shop/.pipeflows", "home/private/work");
    write(&format!("{ours}/p.json"), &with("p", "on", pulls.clone()));
    write(
        &format!("{ours}/timers.json"),
        r#"[{"every": "3h", "hook": "news"}]"#,
    );
    let listener = with("listener", "hook", json!("news"));
    write(&format!("{private}/listener.json"), &listener);
    write(
        &format!("{private}/timers.json"),
        r#"[{"every": "2h", "hook": "p"}]"#,
    );

    // Without a repo a folder is alone.
    let out = check(&format!("{private}/listener.json"));
    assert!(!out.contains("Started by a timer"), "{out}");
    let repo = json!(d.join("shop")).to_string();
    write(&format!("{private}/.repo"), &repo);

    // The folder in the repo is not known yet.
    let out = check(&format!("{ours}/p.json"));
    assert!(out.contains("The hook news starts: listener\n"), "{out}");
    let note = "Note: listener will not start, as this hook does not give input";
    assert!(out.contains(note), "{out}");
    assert!(out.contains("Started by a timer: every 2 h"), "{out}");
    let out = check(&format!("{ours}/timers.json"));
    assert!(out.contains("The hook news starts: listener"), "{out}");
    assert!(!out.contains("Note:"), "{out}");
    let out = check(&format!("{private}/listener.json"));
    assert!(out.contains("Started by a timer: every 3 h"), "{out}");

    let broken = with("listener", "hook", json!("news")).replace("about", "abuot");
    write(&format!("{private}/listener.json"), &broken);
    let out = check(&format!("{ours}/timers.json"));
    let note = "Note: listener will not start, as its file has a mistake: ";
    assert!(out.contains(note), "{out}");

    // One that belongs to no project hears nothing of it.
    write("p.json", &with("p", "on", pulls));
    let out = check("p.json");
    assert!(out.contains("The hook news starts: nothing yet"), "{out}");
}

#[test]
fn a_timer_says_its_hours() {
    let d = folder("hours");
    let check = |timer: Value| {
        let file = d.join("shop/.pipeflows/timers.json");
        fs::write(file, json!([timer]).to_string()).unwrap();
        run(&d, &["check", "shop/.pipeflows/timers.json"])
    };
    let (code, out, err) =
        check(json!({"every": "20m", "between": ["09:00", "19:00"], "hook": "next"}));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("every 20 min, 09:00 to 19:00\n"), "{out}");
    let (_, out, _) = check(json!({"every": "1h", "between": ["22:00", "06:00"], "hook": "next"}));
    assert!(out.contains("every 1 h, 22:00 to 06:00\n"), "{out}");
    let (code, _, err) =
        check(json!({"every": "1h", "between": ["09:00", "10:00", "11:00"], "hook": "next"}));
    assert_eq!(code, 1);
    assert!(err.contains("holds two different times"), "{err}");
}

/// Runs the doctor with this program in the place of herdr-core, and never with the real Herdr.
fn doctor(d: &Path, core: &Path) -> (i32, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_pipeflows"))
        .arg("doctor")
        .env("PIPEFLOWS_HOME", d.join("home"))
        .env("PIPEFLOWS_HC", core)
        .env("PIPEFLOWS_APP", "/nowhere")
        .output()
        .unwrap();
    let out = String::from_utf8(done.stdout).unwrap();
    (done.status.code().unwrap(), out)
}

#[test]
fn the_doctor_says_what_is_wrong() {
    let d = folder("doctor");
    let (code, out) = doctor(&d, Path::new("/nowhere"));
    assert_eq!(code, 1);
    assert!(out.contains("WRONG  Herdr's core"), "{out}");
    assert!(out.contains("WRONG  the service"), "{out}");
    assert!(!out.contains("starts a program"), "{out}");
}

#[test]
fn the_doctor_cleans_up_after_a_start_that_failed() {
    let d = folder("doctor-start");
    let core = d.join("hc");
    let script = "#!/bin/sh\necho \"$1 $2\" >> \"$0.log\"\n[ \"$1\" != run ]\n";
    fs::write(&core, script).unwrap();
    fs::set_permissions(&core, fs::Permissions::from_mode(0o755)).unwrap();
    let (code, out) = doctor(&d, &core);
    assert_eq!(code, 1);
    assert!(out.contains("WRONG  starts a program in a tab"), "{out}");
    let log = fs::read_to_string(d.join("hc.log")).unwrap();
    let (_, after) = log.split_once("run --bg\n").expect("it was started");
    assert!(after.starts_with("kill pl-doctor-"), "{log}");
    assert!(after.contains("\nrm pl-doctor-"), "{log}");
}

#[test]
fn the_examples_in_the_skill_are_valid() {
    let d = folder("skill");
    let skill = include_str!("../skills/new-pipeline/SKILL.md");
    let examples = skill.split("```json\n").skip(1);
    let examples = examples.map(|x| x.split("```").next().unwrap());
    // Others show only a part of a file.
    let mut files: Vec<(String, &str)> = examples
        .filter_map(|text| Some((serde_json::from_str::<Value>(text).ok()?, text)))
        .filter_map(|(x, text)| match x.is_array() {
            true => Some(("timers".into(), text)),
            false => Some((x["steps"].as_array().and(x["name"].as_str())?.into(), text)),
        })
        .collect();
    // `triage` calls `bug`, so all are there before the first check.
    files.sort();
    for (name, text) in &files {
        fs::write(d.join(format!("shop/.pipeflows/{name}.json")), text).unwrap();
    }
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["bug", "e2e", "timers", "triage"]);
    for name in names {
        let (code, _, err) = run(&d, &["check", &format!("shop/.pipeflows/{name}.json")]);
        assert_eq!(code, 0, "{name}: {err}");
    }
}

#[test]
fn the_example_in_the_readme_is_valid() {
    let d = folder("readme");
    let readme = include_str!("../README.md");
    let (_, example) = readme.split_once("small-change.json << 'END'\n").unwrap();
    let (example, _) = example.split_once("\nEND\n").unwrap();
    fs::write(d.join("shop/.pipeflows/small-change.json"), example).unwrap();
    let (code, out, err) = run(&d, &["check", "shop/.pipeflows/small-change.json"]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("not run on a Mac"), "{out}");
}
