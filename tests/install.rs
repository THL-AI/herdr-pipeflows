//! install.sh, with stand-ins for all that it starts and homes of its own: it never touches the real ones.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Writes down that it was started, and in which home.
const LOG: &str =
    "#!/bin/sh\necho \"$(basename \"$HOME\"): $(basename \"$0\") $*\" >> \"$TEST/log\"\n";
/// The machine `far` is only another home.
const CORE: &str = "while [ \"$1\" != --on ]; do shift; done\n[ \"$2\" = far ] || { echo \"no machine $2\" >&2; exit 1; }\nshift 2\nHOME=$TEST/far exec \"$@\"\n";
const CURL: &str = "[ ! -e \"$TEST/private\" ] || { echo 404 >&2; exit 22; }\ncp \"$TEST/release/${4##*/}\" \"$3\"\n";
const GH: &str = "cp \"$TEST/release/$6\" \"$8\"\n";
const LAYOUT: &str = r#"{"id": "root", "children": [{"id": "sidebar", "children": [{"id": "sidebar-lists"}]}, {"id": "work", "children": [{"id": "sheet"}]}]}"#;

const ENGINE: &str = ".local/share/pipeflows/pipeflows";
const SCRIPT: &str = ".local/share/pipeflows/install.sh";
const SKILL: &str = ".claude/skills/new-pipeline/SKILL.md";
const PANEL: &str = ".config/herdr-app/mods/pipelines/main.js";
const SWITCH: &str = ".config/herdr-app/layouts/pipelines.json";
const SERVICE: &str = if cfg!(target_os = "macos") {
    "Library/LaunchAgents/pipeflows.plist"
} else {
    ".config/systemd/user/pipeflows.service"
};

struct Computers(PathBuf);

impl Computers {
    /// `here` has a window of Herdr and `far` has none. Both have Herdr's core, and there is a release.
    fn new(test: &str) -> Computers {
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir(&d).unwrap();
        for name in ["bin", "release", "here", "far"] {
            fs::create_dir(d.join(name)).unwrap();
        }
        // `launchctl print` says whether the service is still there.
        let launchctl = "[ \"$1\" != print ]\n";
        for (name, script) in [
            ("bin/curl", CURL),
            ("bin/gh", GH),
            ("bin/systemctl", ""),
            ("bin/loginctl", ""),
            ("bin/launchctl", launchctl),
            ("here/.local/bin/herdr-core", CORE),
            ("here/.local/bin/herdr-app", ""),
            ("far/.local/bin/herdr-core", CORE),
        ] {
            let file = d.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, format!("{LOG}{script}")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let layouts = d.join("here/.config/herdr-app/layouts");
        fs::create_dir_all(&layouts).unwrap();
        fs::write(layouts.join("main.json"), LAYOUT).unwrap();
        let system = Command::new("uname").arg("-sm").output().unwrap().stdout;
        let system = String::from_utf8(system).unwrap().trim().replace(' ', "-");
        let packed = Command::new(repo("pack.sh"))
            .arg(env!("CARGO_BIN_EXE_pipeflows"))
            .arg(d.join(format!("release/pipeflows-{system}.tar.gz")))
            .status();
        assert!(packed.unwrap().success());
        Computers(d)
    }

    fn run(&self, script: &Path, args: &[&str]) -> (bool, String) {
        let mut path = self.0.join("bin").into_os_string();
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap());
        let done = Command::new("sh")
            .arg(script)
            .args(args)
            .env("HOME", self.0.join("here"))
            .env("TEST", &self.0)
            .env("PATH", path)
            .env_remove("HERDR_APP_HOME")
            .env_remove("PIPEFLOWS_HOME")
            .output()
            .unwrap();
        let text = String::from_utf8([done.stdout, done.stderr].concat()).unwrap();
        (done.status.success(), text)
    }

    #[track_caller]
    fn good(&self, script: &Path, args: &[&str]) -> String {
        let (is_good, text) = self.run(script, args);
        assert!(is_good, "{text}");
        text
    }

    #[track_caller]
    fn has(&self, home: &str, files: &[&str], is_there: bool) {
        for file in files {
            let path = self.0.join(home).join(file);
            assert_eq!(path.exists(), is_there, "{}", path.display());
        }
    }

    /// What was started since the last look.
    fn log(&self) -> String {
        let file = self.0.join("log");
        let text = fs::read_to_string(&file).unwrap_or_default();
        let _ = fs::remove_file(file);
        text
    }
}

fn repo(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(file)
}

/// The line in the log when the service starts, also when it starts again.
fn starts(home: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("{home}: launchctl kickstart")
    } else {
        format!("{home}: systemctl --user restart pipeflows")
    }
}

#[test]
fn install_update_and_remove() {
    let c = Computers::new("install");
    let all = [ENGINE, SCRIPT, SKILL, PANEL, SWITCH, SERVICE];
    c.good(&repo("install.sh"), &[]);
    c.has("here", &all, true);
    let log = c.log();
    assert!(log.contains(&starts("here")), "{log}");
    assert!(log.contains("here: herdr-app check"), "{log}");
    assert!(!log.contains("loginctl"), "{log}");

    // An update is the same, with the script that stayed. Here the old engine runs meanwhile.
    let engine = c.0.join("here").join(ENGINE);
    let mut old = Command::new(&engine)
        .arg("serve")
        .env("HOME", c.0.join("far"))
        .env("PIPEFLOWS_HOME", c.0.join("old"))
        .spawn()
        .unwrap();
    let before = fs::metadata(&engine).unwrap().ino();
    let (is_good, text) = c.run(&c.0.join("here").join(SCRIPT), &[]);
    old.kill().unwrap();
    old.wait().unwrap();
    assert!(is_good, "{text}");
    assert_ne!(fs::metadata(&engine).unwrap().ino(), before);
    assert!(c.log().contains(&starts("here")));

    let mine = c.0.join("here/.local/share/pipeflows/private/shop/p.json");
    fs::create_dir_all(mine.parent().unwrap()).unwrap();
    fs::write(&mine, "{}").unwrap();
    let shown = c.0.join("here/.config/herdr-app/shared.json");
    fs::write(shown, r#"{"layout":"pipelines"}"#).unwrap();
    c.good(&c.0.join("here").join(SCRIPT), &["--remove"]);
    c.has("here", &all, false);
    assert!(mine.exists(), "pipelines of the user stay");
    c.has("here", &[".config/herdr-app/layouts/main.json"], true);
    let log = c.log();
    let ends = ["systemctl --user disable -q --now", "launchctl bootout"];
    assert!(ends.iter().any(|e| log.contains(e)), "{log}");
    assert!(log.contains("do layout.switch --name main"), "{log}");
}

#[test]
fn another_computer() {
    let c = Computers::new("install-far");
    let all = [ENGINE, SCRIPT, SKILL, SERVICE];
    c.good(&repo("install.sh"), &["--on", "far"]);
    c.has("far", &all, true);
    c.has("far", &[PANEL], false); // no window there
    c.has("here", &all, false);
    let log = c.log();
    assert!(log.contains(&starts("far")), "{log}");
    assert!(log.contains("far: loginctl enable-linger"), "{log}");

    c.good(&repo("install.sh"), &["--on", "far", "--remove"]);
    c.has("far", &all, false);
    let (is_good, text) = c.run(&repo("install.sh"), &["--on", "nowhere"]);
    assert!(!is_good && text.contains("no machine nowhere"), "{text}");
}

#[test]
fn a_private_repo_and_what_goes_wrong() {
    let c = Computers::new("install-private");
    fs::write(c.0.join("private"), "").unwrap();
    c.good(&repo("install.sh"), &[]);
    c.has("here", &[ENGINE], true);
    c.good(&repo("install.sh"), &["--remove"]);

    fs::remove_dir_all(c.0.join("release")).unwrap();
    let (is_good, text) = c.run(&repo("install.sh"), &[]);
    assert!(
        !is_good && text.contains("Cannot fetch pipeflows-"),
        "{text}"
    );
    c.has("here", &[ENGINE, SERVICE], false);
    let (is_good, text) = c.run(&repo("install.sh"), &["--of", "far"]);
    assert!(!is_good && text.contains("Usage"), "{text}");
}
