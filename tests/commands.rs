//! What the exam does not try of the commands that need no service.

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// An empty folder for one test, with a data folder `home` and a project `shop`.
fn folder(test: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("home/private/work")).unwrap();
    fs::create_dir_all(d.join("shop/.pipeflows")).unwrap();
    d.canonicalize().unwrap()
}

/// The exit code, and what was printed on both.
fn run(d: &Path, args: &[&str]) -> (i32, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_pipeflows"))
        .args(args)
        .current_dir(d)
        .env("PIPEFLOWS_HOME", d.join("home"))
        .output()
        .unwrap();
    let text = |x: Vec<u8>| String::from_utf8(x).unwrap();
    (
        done.status.code().unwrap(),
        text(done.stdout),
        text(done.stderr),
    )
}

fn list(d: &Path) -> Vec<Value> {
    let (code, out, err) = run(d, &["list"]);
    assert_eq!(code, 0, "{err}");
    serde_json::from_str(&out).unwrap()
}

fn pipeline(name: &str, step: Value) -> String {
    let mut s = json!({"id": "a", "title": "A", "gives": "x"});
    for (key, value) in step.as_object().unwrap() {
        s[key] = value.clone();
    }
    json!({"name": name, "about": "x", "input": "x", "steps": [s]}).to_string()
}

fn command(run: &str) -> Value {
    json!({"kind": "check", "needs": ["input"], "run": run})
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
