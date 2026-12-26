//! Runs the command of a step, in a thread of its own.

use crate::folders;
use crate::job::{Job, Outcome, clip};
use crate::json::{text, texts};
use regex_lite::Regex;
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
    command: Command,
    title: String,
    /// The folder where the command works. Until each job has its own copy of the project it is an empty one.
    work: PathBuf,
    /// The TMPDIR of the job.
    tmp: PathBuf,
    log: PathBuf,
    minutes: f64,
    stop: Arc<AtomicBool>,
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
        let work = folders::work(&job.id);
        let tmp = folders::tmp(&job.id);
        let mut command = Command::new("bash");
        command
            .args(["-c", "--", text(step, "run")])
            .current_dir(&work)
            .env("TMPDIR", &tmp)
            .env("PIPEFLOWS_JOB", &job.id)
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
        for name in texts(step, "needs") {
            let variable = format!("IN_{}", name.to_uppercase().replace('-', "_"));
            command.env(variable, job.results.get(name).map_or("", String::as_str));
        }
        Task {
            command,
            title: text(step, "title").into(),
            work,
            tmp,
            log: log(job),
            minutes,
            stop,
        }
    }

    pub fn run(mut self) -> Answer {
        let error = |why: String| Answer {
            outcome: Outcome::Error,
            summary: clip(&why, 150),
            text: why,
        };
        match self.wait() {
            Ok(End::Exit(status)) => match read_ends(&self.log) {
                Ok(output) => judge(&self.title, status, &output),
                Err(e) => error(format!("cannot read {}: {e}", self.log.display())),
            },
            Ok(End::Late) => error(format!("It was stopped after {} minutes", self.minutes)),
            Ok(End::Stopped) => Answer {
                outcome: Outcome::Stopped,
                text: String::new(),
                summary: "Stopped".into(),
            },
            Err(e) => error(format!("The command could not run: {e}")),
        }
    }

    /// The output comes through a pipe: a command that writes to /dev/stderr would empty a file.
    fn wait(&mut self) -> io::Result<End> {
        let logs = self.log.parent().unwrap_or(&self.log);
        for folder in [logs, &self.work, &self.tmp] {
            fs::create_dir_all(folder)?;
        }
        let mut log = File::create(&self.log)?;
        let (mut output, input) = io::pipe()?;
        self.command.stdout(input.try_clone()?).stderr(input);
        let child = self.command.spawn();
        // Our own ends of the pipe have to go, or it never comes to its end.
        self.command.stdout(Stdio::null()).stderr(Stdio::null());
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
            if is_stopped || began.elapsed().as_secs_f64() > self.minutes * 60.0 {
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
fn judge(title: &str, status: ExitStatus, output: &str) -> Answer {
    // As bash says it when a signal has ended a program.
    let code = status.code().or(status.signal().map(|s| 128 + s));
    let code = code.unwrap_or(1);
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

/// What a command printed. Of very much only the beginning and the end, which is more than anybody is shown.
pub fn read_ends(log: &Path) -> io::Result<String> {
    const END: u64 = 50_000;
    let mut file = File::open(log)?;
    let size = file.metadata()?.len();
    let mut out = vec![];
    if size > 2 * END {
        file.by_ref().take(END).read_to_end(&mut out)?;
        file.seek(SeekFrom::Start(size - END))?;
    }
    file.take(2 * END).read_to_end(&mut out)?;
    // No variable can hold a zero byte, and the next step may get this as one.
    Ok(String::from_utf8_lossy(&out).replace('\0', ""))
}
