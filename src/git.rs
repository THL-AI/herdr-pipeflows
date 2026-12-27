//! The one way to ask git something. It may hang, on a big copy, a network disk or a slow hook, so it always has a time limit.

use crate::command::{Broken, GRACE, LOOK, program};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Instant;

/// How long each call may take, and what ends it before that.
pub struct Git<'a> {
    pub seconds: f64,
    pub stop: &'a AtomicBool,
}

static NEVER: AtomicBool = AtomicBool::new(false);

/// For the commands that a user or the panel runs. Only `rehearse new` may need long, for a big project.
pub static BY_HAND: Git = Git {
    seconds: 600.0,
    stop: &NEVER,
};

impl Git<'_> {
    /// What git prints, without the end of the last line. `Broken::Error`: it said no, and why.
    /// It locks nothing that it does not need to, and asks nobody for a password.
    pub fn ask(&self, folder: &Path, args: &[&str]) -> Result<String, Broken> {
        let what = format!("git {} in {}", args[0], folder.display());
        let mut command = program("git");
        command
            .args(args)
            .current_dir(folder)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let child = command
            .spawn()
            .map_err(|e| Broken::Error(format!("{what}: {e}")))?;
        let group = child.id() as libc::pid_t;
        let (sender, over) = mpsc::channel();
        std::thread::spawn(move || sender.send(child.wait_with_output()));
        let began = Instant::now();
        let done = loop {
            if let Ok(done) = over.recv_timeout(LOOK) {
                break done.map_err(|e| Broken::Error(format!("{what}: {e}")))?;
            }
            let is_stopped = self.stop.load(Ordering::Relaxed);
            if !is_stopped && began.elapsed().as_secs_f64() <= self.seconds {
                continue;
            }
            // First gently, so that it takes its locks away. A hook that it runs is in its group.
            for signal in [libc::SIGTERM, libc::SIGKILL] {
                // SAFETY: it only sends a signal, to the group of a child that is not over.
                unsafe { libc::killpg(group, signal) };
                if over.recv_timeout(GRACE).is_ok() {
                    break;
                }
            }
            return Err(if is_stopped {
                Broken::Stopped
            } else {
                Broken::Late(format!("{what}: no answer in {} s", self.seconds))
            });
        };
        if done.status.success() {
            return Ok(String::from_utf8_lossy(&done.stdout).trim_end().into());
        }
        // `commit` says on stdout why it does nothing.
        let why = [done.stderr, done.stdout].concat();
        let why = String::from_utf8_lossy(&why);
        Err(Broken::Error(format!("{what}: {}", why.trim())))
    }

    /// Whether git says yes. No answer is not a no.
    pub fn agrees(&self, folder: &Path, args: &[&str]) -> Result<bool, Broken> {
        match self.ask(folder, args) {
            Ok(_) => Ok(true),
            Err(Broken::Error(_)) => Ok(false),
            Err(why) => Err(why),
        }
    }
}
