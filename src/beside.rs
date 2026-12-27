//! The commands of `on`, see FORMAT.md. They run beside the work, one after the other, and hold no job up.

use crate::command::{self, End};
use crate::folders;
use std::fs::File;
use std::io;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

const MINUTES: f64 = 1.0;

/// How one of them ended, for the feed.
pub struct Ended {
    /// The id of its job.
    pub job: String,
    pub text: String,
    pub is_good: bool,
}

pub struct Beside {
    commands: Sender<(String, String, Command)>,
    ended: Receiver<Ended>,
    /// How many wait or run.
    pub left: usize,
    /// Ends the one that runs, and starts no other.
    pub stop: Arc<AtomicBool>,
}

impl Beside {
    pub fn new() -> Beside {
        let (commands, waiting) = mpsc::channel::<(String, String, Command)>();
        let (sender, ended) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let is_stopped = stop.clone();
        std::thread::spawn(move || {
            for (job, title, command) in waiting {
                let why = run(command, &is_stopped).err();
                let is_good = why.is_none();
                let end = why.map_or("done".into(), |why| format!("failed. {why}"));
                let text = format!("{title}: {end}");
                // Nobody listens any more when the service has ended.
                let _ = sender.send(Ended { job, text, is_good });
            }
        });
        Beside {
            commands,
            ended,
            left: 0,
            stop,
        }
    }

    pub fn add(&mut self, job: &str, title: &str, command: Command) {
        let sent = self.commands.send((job.into(), title.into(), command));
        self.left += usize::from(sent.is_ok());
    }

    /// The next one that has ended since we asked last.
    pub fn next_ended(&mut self) -> Option<Ended> {
        let ended = self.ended.try_recv().ok()?;
        self.left -= 1;
        Some(ended)
    }
}

/// Err: why it failed, in one line.
fn run(command: Command, stop: &AtomicBool) -> Result<(), String> {
    const STOPPED: &str = "The service ended before it was over";
    if stop.load(Ordering::Relaxed) {
        return Err(STOPPED.into());
    }
    let log = folders::home().join("beside.log");
    let could_not = |e: io::Error| format!("It could not run: {e}");
    let file = File::create(&log).map_err(could_not)?;
    match command::wait(command, file, MINUTES, stop).map_err(could_not)? {
        End::Exit(status) if status.success() => Ok(()),
        End::Exit(status) => {
            let printed = command::read_ends(&log, 0).map_err(could_not)?;
            let last = command::last_line(&printed).map(|l| format!(". {l}"));
            let code = command::exit_code(status);
            Err(format!("Exit code {code}{}", last.unwrap_or_default()))
        }
        End::Late => Err("It was stopped after a minute".into()),
        End::Stopped => Err(STOPPED.into()),
    }
}
