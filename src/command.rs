//! Runs the command of a step, and what has to come before it, in a thread of its own.

use crate::job::{Job, Outcome, clip};
use crate::json::{text, texts};
use crate::{copy, folders};
use regex_lite::Regex;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How long a command may clean up after itself when it is stopped.
const GRACE: Duration = Duration::from_secs(5);

pub struct Answer {
    pub outcome: Outcome,
    pub text: String,
    pub summary: String,
}

/// All that a run needs, so that it does not look at the job while the service works with it.
pub struct Task {
    /// The job of the step, and the one that the user started: the copy of the project and the TMPDIR are of that one.
    id: String,
    pub root: String,
    step: Value,
    /// What the step needs, as variables.
    needs: Vec<(String, String)>,
    /// The folder of the user.
    pub repo: PathBuf,
    /// The copy of the project, where the commands work.
    pub work: PathBuf,
    pub setups: Vec<Value>,
    log: PathBuf,
    pub minutes: f64,
    stop: Arc<AtomicBool>,
}

/// Why a run ended before the command of its step did.
pub enum Broken {
    Stopped,
    /// It took too long.
    Late(String),
    Error(String),
}

impl From<io::Error> for Broken {
    fn from(e: io::Error) -> Broken {
        Broken::Error(format!("The step could not run: {e}"))
    }
}

/// The file with what the next run of a job prints. The names are in the order of the runs.
pub fn log(job: &Job) -> PathBuf {
    let name = format!(
        "{:03}-{}.log",
        job.runs.len() + 1,
        text(&job.steps[job.at], "id")
    );
    folders::home().join("logs").join(&job.id).join(name)
}

impl Task {
    pub fn new(job: &Job, minutes: f64, stop: Arc<AtomicBool>) -> Task {
        let step = &job.steps[job.at];
        let variable = |name: &str| {
            let value = job.results.get(name).cloned().unwrap_or_default();
            (
                format!("IN_{}", name.to_uppercase().replace('-', "_")),
                value,
            )
        };
        Task {
            id: job.id.clone(),
            root: job.root.clone(),
            step: step.clone(),
            needs: texts(step, "needs").into_iter().map(variable).collect(),
            repo: job.repo.clone().into(),
            work: folders::work(&job.root),
            setups: job.setups.clone(),
            log: log(job),
            minutes,
            stop,
        }
    }

    pub fn run(self) -> Answer {
        match self.work() {
            Ok(answer) => answer,
            Err(Broken::Stopped) => Answer {
                outcome: Outcome::Stopped,
                text: String::new(),
                summary: "Stopped".into(),
            },
            Err(Broken::Late(why) | Broken::Error(why)) => Answer {
                outcome: Outcome::Error,
                summary: clip(why.lines().next().unwrap_or(""), 150),
                text: why,
            },
        }
    }

    fn work(&self) -> Result<Answer, Broken> {
        fs::create_dir_all(self.log.parent().unwrap_or(&self.log))?;
        fs::create_dir_all(folders::tmp(&self.root))?;
        File::create(&self.log)?;
        copy::prepare(self)?;
        let mut command = self.command("bash", &self.work);
        command
            .args(["-c", "--", text(&self.step, "run")])
            .envs(self.needs.iter().cloned());
        let (code, output) = self.execute(command, self.minutes)?;
        Ok(judge(text(&self.step, "title"), code, &output))
    }

    /// A program with what all commands of a job find around them.
    pub fn command(&self, program: &str, folder: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(folder)
            .env("TMPDIR", folders::tmp(&self.root))
            .env("PIPEFLOWS_JOB", &self.id)
            .env("PATH", path())
            .stdin(Stdio::null())
            .process_group(0);
        // Nothing of an agent or of a tab that may have started the service.
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            let theirs = ["CLAUDECODE", "CLAUDE_CODE_", "HC_", "HERDR"];
            if theirs.iter().any(|t| name.starts_with(t)) {
                command.env_remove(&*name);
            }
        }
        command
    }

    /// Runs a command that has to work out before the step can begin, for so many minutes at most.
    pub fn must(&self, what: &str, command: Command, minutes: f64) -> Result<(), Broken> {
        let (code, output) = self.execute(command, minutes).map_err(|why| match why {
            Broken::Late(why) => Broken::Late(format!("{what}: {why}")),
            why => why,
        })?;
        if code == 0 {
            return Ok(());
        }
        let printed = clip(output.trim_end(), 3000);
        let why = format!("{what} ended with exit code {code}\n{printed}");
        Err(Broken::Error(why.trim_end().into()))
    }

    /// The exit code of a command, and what it printed. That also goes to the end of the log.
    fn execute(&self, command: Command, minutes: f64) -> Result<(i32, String), Broken> {
        let log = File::options().append(true).open(&self.log)?;
        let before = log.metadata()?.len();
        match self.wait(command, log, minutes)? {
            End::Exit(status) => {
                // As bash says it when a signal has ended a program.
                let code = status.code().or(status.signal().map(|s| 128 + s));
                Ok((code.unwrap_or(1), read_ends(&self.log, before)?))
            }
            End::Late => Err(Broken::Late(format!(
                "It was stopped after {minutes} minutes"
            ))),
            End::Stopped => Err(Broken::Stopped),
        }
    }

    /// The output comes through a pipe: a command that writes to /dev/stderr would empty a file.
    fn wait(&self, mut command: Command, mut log: File, minutes: f64) -> io::Result<End> {
        let (mut output, input) = io::pipe()?;
        command.stdout(input.try_clone()?).stderr(input);
        let child = command.spawn();
        // Our own ends of the pipe have to go, or it never comes to its end.
        drop(command);
        let mut child = child?;
        let (sender, copied) = mpsc::channel();
        std::thread::spawn(move || sender.send(io::copy(&mut output, &mut log)));
        let began = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                signal(&child, libc::SIGKILL); // what it has left running
                // Something that has left the group may keep the pipe open. Nobody waits for that.
                if let Ok(copied) = copied.recv_timeout(Duration::from_secs(2)) {
                    copied?;
                }
                return Ok(End::Exit(status));
            }
            let is_stopped = self.stop.load(Ordering::Relaxed);
            if is_stopped || began.elapsed().as_secs_f64() > minutes * 60.0 {
                end(&mut child)?;
                return Ok(if is_stopped { End::Stopped } else { End::Late });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

enum End {
    Exit(ExitStatus),
    Late,
    Stopped,
}

/// Ends a command with all in its process group.
fn end(child: &mut Child) -> io::Result<()> {
    signal(child, libc::SIGTERM);
    let asked = Instant::now();
    while asked.elapsed() < GRACE && child.try_wait()?.is_none() {
        std::thread::sleep(Duration::from_millis(50));
    }
    signal(child, libc::SIGKILL);
    child.wait().map(|_| ())
}

fn signal(child: &Child, signal: libc::c_int) {
    // SAFETY: it only sends a signal. The group is that of the child, by `process_group(0)`; it may be gone already.
    unsafe { libc::killpg(child.id() as libc::pid_t, signal) };
}

/// The PATH of the user, where `pipeflows` is too.
fn path() -> std::ffi::OsString {
    let home = std::env::home_dir().unwrap_or_default();
    let mut folders: Vec<PathBuf> = [".cargo/bin", ".bun/bin", ".local/bin"]
        .iter()
        .map(|f| home.join(f))
        .collect();
    folders.push(folders::home());
    let path = std::env::var_os("PATH").unwrap_or("/usr/bin:/bin".into());
    folders.extend(std::env::split_paths(&path));
    // A folder with a colon in its name cannot be in a PATH at all.
    std::env::join_paths(folders).unwrap_or(path)
}

/// What a command that ran means for its step.
fn judge(title: &str, code: i32, output: &str) -> Answer {
    let printed = clip(output.trim_end(), 6000);
    let text = format!("exit code {code}\n{printed}")
        .trim_end()
        .to_string();
    if code == 0 {
        return Answer {
            outcome: Outcome::Done,
            text,
            summary: format!("{title}: passed"),
        };
    }
    let last = last_line(output).map(|l| format!(". {l}"));
    Answer {
        outcome: Outcome::Failed,
        text,
        summary: format!("{title}: failed{}", last.unwrap_or_default()),
    }
}

/// The last line that says something, without colors, for a place with little room.
pub fn last_line(output: &str) -> Option<String> {
    let colors = Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("our own pattern");
    output
        .rsplit(['\n', '\r'])
        .map(|l| colors.replace_all(l, "").trim().chars().take(120).collect())
        .find(|l: &String| !l.is_empty())
}

/// What was printed after the first `skip` bytes. Of very much only the beginning and the end, which is more than anybody is shown.
pub fn read_ends(log: &Path, skip: u64) -> io::Result<String> {
    const END: u64 = 50_000;
    let mut file = File::open(log)?;
    file.seek(SeekFrom::Start(skip))?;
    let size = file.metadata()?.len();
    let mut out = vec![];
    if size - skip > 2 * END {
        file.by_ref().take(END).read_to_end(&mut out)?;
        file.seek(SeekFrom::Start(size - END))?;
    }
    file.take(2 * END).read_to_end(&mut out)?;
    // No variable can hold a zero byte, and the next step may get this as one.
    Ok(String::from_utf8_lossy(&out).replace('\0', ""))
}
