//! How a command of a pipeline runs: what it finds around it, and what its end means. See "Commands" in FORMAT.md.
//! The service and `rehearse` both use this, so that a rehearsal shows what a real run does.

use crate::folders;
use crate::job::{Job, Outcome, clip};
use crate::json::{pairs, text, texts};
use regex_lite::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::env::JoinPathsError;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// How long a command may clean up after itself when it is stopped.
const GRACE: Duration = Duration::from_secs(5);

/// How often to look whether a command is over.
pub const LOOK: Duration = Duration::from_millis(50);

/// With these git works in another repo than that of its folder. Hooks and aliases get them. `git rev-parse --local-env-vars` lists them.
const OF_A_REPO: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// A program with the PATH of the user, and without the variables of an agent, a tab or a git that may have started us.
pub fn program(name: &str) -> Command {
    let mut command = Command::new(name);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let theirs = ["CLAUDECODE", "CLAUDE_CODE_", "HC_", "HERDR"];
        if theirs.iter().any(|t| name.starts_with(t)) {
            command.env_remove(&key);
        }
    }
    for name in OF_A_REPO {
        command.env_remove(name);
    }
    if let Ok(path) = path(&[]) {
        command.env("PATH", path); // else it keeps the one that we have
    }
    command
}

/// The PATH of the user, where `pipeflows` is too, with more folders before it.
/// It fails when a folder has a colon in its name, as that one cannot be in a PATH at all.
pub fn path(before: &[&Path]) -> Result<OsString, JoinPathsError> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut folders: Vec<PathBuf> = before.iter().map(|f| f.into()).collect();
    folders.extend([".cargo/bin", ".bun/bin", ".local/bin"].map(|f| home.join(f)));
    folders.push(folders::home());
    let path = std::env::var_os("PATH").unwrap_or("/usr/bin:/bin".into());
    folders.extend(std::env::split_paths(&path));
    std::env::join_paths(folders)
}

/// The command in `run`, with what it needs: `ticket-id` is `$IN_TICKET_ID`. One that is not there is empty.
pub fn bash(of: &Value, results: &BTreeMap<String, String>) -> Command {
    let mut command = program("bash");
    command
        .args(["-c", "--", text(of, "run")])
        .stdin(Stdio::null())
        .process_group(0);
    for name in texts(of, "needs") {
        let variable = format!("IN_{}", name.to_uppercase().replace('-', "_"));
        command.env(variable, results.get(name).map_or("", String::as_str));
    }
    command
}

/// A command that runs, and whose output goes to a file.
pub struct Started {
    child: Child,
    copied: Receiver<io::Result<u64>>,
}

impl Started {
    /// The output comes through a pipe: a command that writes to /dev/stderr would empty a file.
    pub fn new(command: &mut Command, log: &Path) -> io::Result<Started> {
        let mut log = File::create(log)?;
        let (mut output, input) = io::pipe()?;
        command.stdout(input.try_clone()?).stderr(input);
        let child = command.spawn();
        // Our own ends of the pipe have to go, or it never comes to its end.
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let child = child?;
        let (sender, copied) = mpsc::channel();
        std::thread::spawn(move || sender.send(io::copy(&mut output, &mut log)));
        Ok(Started { child, copied })
    }

    /// The number of its process group.
    pub fn group(&self) -> u32 {
        self.child.id()
    }

    /// Its end, if it is over. Then what it has left running in its group is ended, and the file has its output.
    pub fn over(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            signal(&self.child, libc::SIGKILL);
            // Something that has left the group may keep the pipe open. Nobody waits for that.
            if let Ok(copied) = self.copied.recv_timeout(Duration::from_secs(2)) {
                copied?;
            }
        }
        Ok(status)
    }
}

pub struct Answer {
    pub outcome: Outcome,
    pub text: String,
    pub summary: String,
}

/// All that a run needs, so that it does not look at the job while the service works with it.
pub struct Task {
    command: Command,
    step: Value,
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
        let mut command = bash(step, &job.results);
        command
            .current_dir(&work)
            .env("TMPDIR", &tmp)
            .env("PIPEFLOWS_JOB", &job.id);
        Task {
            command,
            step: step.clone(),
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
                Ok(output) => answer(&self.step, exit_code(status), &output),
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

    fn wait(&mut self) -> io::Result<End> {
        let logs = self.log.parent().unwrap_or(&self.log);
        for folder in [logs, &self.work, &self.tmp] {
            fs::create_dir_all(folder)?;
        }
        let mut started = Started::new(&mut self.command, &self.log)?;
        let began = Instant::now();
        loop {
            if let Some(status) = started.over()? {
                return Ok(End::Exit(status));
            }
            let is_stopped = self.stop.load(Ordering::Relaxed);
            if is_stopped || began.elapsed().as_secs_f64() > self.minutes * 60.0 {
                end(&mut started.child)?;
                return Ok(if is_stopped { End::Stopped } else { End::Late });
            }
            std::thread::sleep(LOOK);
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

/// As bash says it when a signal has ended a program.
pub fn exit_code(status: ExitStatus) -> i32 {
    let code = status.code().or(status.signal().map(|s| 128 + s));
    code.unwrap_or(1)
}

/// What a command that ran means for its step. Ok: the word of the way it takes, as in `pipeline::ways`, and its result. Err: it failed, and why.
pub fn judge(step: &Value, code: i32, output: &str) -> Result<(String, String), String> {
    let printed = clip(output.trim_end(), 6000);
    if step["kind"] == "route" && code == 0 {
        let mut lines = output.lines().rev().map(str::trim);
        let case = lines.find(|l| !l.is_empty()).unwrap_or("");
        let cases: Vec<&str> = pairs(step, "to").iter().map(|(case, _)| *case).collect();
        if cases.contains(&case) {
            return Ok((case.into(), printed));
        }
        let case: String = case.chars().take(200).collect();
        let cases = cases.join(", ");
        return Err(format!(
            "Its last line must be one of: {cases}. It was: {case}"
        ));
    }
    let result = format!("exit code {code}\n{printed}");
    let result = result.trim_end().to_string();
    if code == 0 {
        Ok((String::new(), result))
    } else {
        Err(result)
    }
}

fn answer(step: &Value, code: i32, output: &str) -> Answer {
    let title = text(step, "title");
    match judge(step, code, output) {
        Ok((_, text)) => Answer {
            outcome: Outcome::Done,
            text,
            summary: format!("{title}: passed"),
        },
        Err(text) => {
            let last = last_line(output).map(|l| format!(". {l}"));
            Answer {
                outcome: Outcome::Failed,
                text,
                summary: format!("{title}: failed{}", last.unwrap_or_default()),
            }
        }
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
    Ok(as_text(&out))
}

/// No variable can hold a zero byte, and the next step may get this as one.
pub fn as_text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).replace('\0', "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_result_is_the_exit_code_and_what_was_printed() {
        let step = json!({"kind": "check"});
        let result = |code, output: &str| match judge(&step, code, output) {
            Ok((_, result)) | Err(result) => result,
        };
        assert_eq!(result(0, ""), "exit code 0");
        assert_eq!(result(3, " \n"), "exit code 3");
        assert_eq!(result(0, "  a\n\n"), "exit code 0\n  a");
        let long = result(0, &format!("a{}z\n", "é".repeat(6000)));
        assert!(long.starts_with("exit code 0\naé") && long.ends_with("éz"));
        assert!(long.contains("é\n\n[...]\n\né"));
    }
}
