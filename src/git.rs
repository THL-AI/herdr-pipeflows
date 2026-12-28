//! The one way to ask git something. It may hang, on a big copy, a network disk or a slow hook, so it always has a time limit.

use crate::command::{self, Broken, NEVER, program};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// How long each call may take, and what ends it before that.
pub struct Git<'a> {
    pub seconds: f64,
    pub stop: &'a AtomicBool,
}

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
            .env("GIT_TERMINAL_PROMPT", "0");
        let done = command::ask(&mut command, &what, self.seconds, self.stop)?;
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
