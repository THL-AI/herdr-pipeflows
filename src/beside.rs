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

/// What came of commands that were given together.
pub struct Ended {
    /// The id of their job.
    pub job: String,
    /// A text about each for the feed, with its level.
    pub told: Vec<(String, &'static str)>,
    /// These were the last commands of the job, and all have run.
    pub has_left: bool,
}

/// Commands of one job with their titles.
struct Batch {
    job: String,
    commands: Vec<(String, Command)>,
    is_last: bool,
}

pub struct Beside {
    batches: Sender<Batch>,
    ended: Receiver<Ended>,
    /// How many wait or run.
    pub left: usize,
    /// Ends the one that runs, and starts no other.
    pub stop: Arc<AtomicBool>,
}

impl Beside {
    pub fn new() -> Beside {
        let (batches, waiting) = mpsc::channel::<Batch>();
        let (sender, ended) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let is_stopped = stop.clone();
        std::thread::spawn(move || {
            for batch in waiting {
                // Nobody listens any more when the service has ended.
                let _ = sender.send(batch.run(&is_stopped));
            }
        });
        Beside {
            batches,
            ended,
            left: 0,
            stop,
        }
    }

    pub fn add(&mut self, job: &str, command: (String, Command)) {
        self.send(job, vec![command], false);
    }

    /// The last commands of a job that is over, maybe none. When the service ends before they have all run, it does not say so:
    /// the next one runs them again.
    pub fn leave(&mut self, job: &str, commands: Vec<(String, Command)>) {
        self.send(job, commands, true);
    }

    fn send(&mut self, job: &str, commands: Vec<(String, Command)>, is_last: bool) {
        let job = job.into();
        let sent = self.batches.send(Batch {
            job,
            commands,
            is_last,
        });
        self.left += usize::from(sent.is_ok());
    }

    /// The next ones that have ended since we asked last.
    pub fn next_ended(&mut self) -> Option<Ended> {
        let ended = self.ended.try_recv().ok()?;
        self.left -= 1;
        Some(ended)
    }
}

impl Batch {
    fn run(self, stop: &AtomicBool) -> Ended {
        let mut told = vec![];
        for (title, command) in self.commands {
            told.push(match run(command, stop) {
                Ok(()) => (format!("{title}: done"), "plain"),
                Err(None) if self.is_last => {
                    return Ended {
                        job: self.job,
                        told: vec![],
                        has_left: false,
                    };
                }
                Err(why) => {
                    let why = why.unwrap_or("The service ended before it was over".into());
                    (format!("{title}: failed. {why}"), "back")
                }
            });
        }
        Ended {
            job: self.job,
            told,
            has_left: self.is_last,
        }
    }
}

/// Err: why it failed, in one line. None: it was stopped, as the service ends.
fn run(command: Command, stop: &AtomicBool) -> Result<(), Option<String>> {
    if stop.load(Ordering::Relaxed) {
        return Err(None);
    }
    let log = folders::home().join("beside.log");
    let could_not = |e: io::Error| Some(format!("It could not run: {e}"));
    let file = File::create(&log).map_err(could_not)?;
    match command::wait(command, file, MINUTES, stop).map_err(could_not)? {
        End::Exit(status) if status.success() => Ok(()),
        End::Exit(status) => {
            let printed = command::read_ends(&log, 0).map_err(could_not)?;
            let code = || format!("exit code {}", command::exit_code(status));
            Err(Some(command::last_line(&printed).unwrap_or_else(code)))
        }
        End::Late => Err(Some("It was stopped after a minute".into())),
        End::Stopped => Err(None),
    }
}
