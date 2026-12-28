//! How a command of a pipeline runs: what it finds around it, and what its end means. See "Commands" in FORMAT.md.
//! The service and `rehearse` both use this, so that a rehearsal shows what a real run does.

use crate::job::{Job, Outcome, clip, one_line};
use crate::json::{pairs, text, texts};
use crate::{copy, folders, json};
use regex_lite::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::env::JoinPathsError;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a command may clean up after itself when it is stopped.
pub const GRACE: Duration = Duration::from_secs(5);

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

/// Held while a pipe is made and a program starts. A Mac cannot make a pipe that programs do not inherit; it only says so a moment
/// later. A program that starts in between keeps the pipe open, and who reads from it waits until that program ends.
static STARTING: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a program. All that the service starts has to come through here or through `Started`.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    let _alone = alone();
    command.spawn()
}

/// For a call that nothing ends before its time.
pub static NEVER: AtomicBool = AtomicBool::new(false);

/// Runs a program that answers a question, for so many seconds at most, or until `stop` is set, and returns what it printed.
/// `what` is what an error calls it. `Broken::Late`: it gave no answer. What was asked of it may be done all the same then.
pub fn ask(
    command: &mut Command,
    what: &str,
    seconds: f64,
    stop: &AtomicBool,
) -> Result<Output, Broken> {
    let error = |e: io::Error| Broken::Error(format!("{what}: {e}"));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let child = spawn(command).map_err(error)?;
    let group = child.id() as libc::pid_t;
    let (sender, over) = mpsc::channel();
    std::thread::spawn(move || sender.send(child.wait_with_output()));
    let began = Instant::now();
    loop {
        if let Ok(done) = over.recv_timeout(LOOK) {
            return done.map_err(error);
        }
        let is_stopped = stop.load(Ordering::SeqCst);
        if !is_stopped && began.elapsed().as_secs_f64() <= seconds {
            continue;
        }
        // First gently, so that git takes its locks away. A hook that it runs is in its group.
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
            Broken::Late(format!("{what}: no answer in {seconds} s"))
        });
    }
}

/// Before the PATH that the login shell prints, as it may print other things too.
const MARK: &str = "pipeflows-path:";

/// The PATH that we were started with.
pub fn own_path() -> OsString {
    std::env::var_os("PATH").unwrap_or("/usr/bin:/bin".into())
}

/// What the login shell of the user said about its PATH, for `path`.
fn shell_path_file() -> PathBuf {
    folders::home().join("path.json")
}

/// A Mac starts the service without the PATH of the user's shell. So the service asks that shell once and keeps the answer.
/// Without an answer, that of the last time stays.
pub fn learn_path(stop: &AtomicBool) {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
    let shell = shell.unwrap_or("/bin/zsh".into());
    let log = folders::home().join("path.log");
    let kept = ask_shell(&shell, &log, 20.0 / 60.0, stop)
        .map_err(|e| e.to_string())
        .and_then(|path| path.ok_or("no answer".into()))
        .and_then(|path| json::write(&shell_path_file(), &path.into()));
    if let Err(why) = kept {
        eprintln!("The PATH of the login shell {shell} is not known: {why}");
    }
}

/// The PATH in the login shell of the user. The shell gets so many minutes and no input. All that it prints is in the log.
fn ask_shell(
    shell: &str,
    log: &Path,
    minutes: f64,
    stop: &AtomicBool,
) -> io::Result<Option<String>> {
    let mut command = program(shell);
    command
        .args(["-lic", &format!("printf '\\n{MARK}%s\\n' \"$PATH\"")])
        .env("PATH", own_path()) // else folders of the last answer would never go away
        .stdin(Stdio::null());
    // An interactive shell wants the terminal, and stops when it may not have it. In a session of its own there is none.
    // SAFETY: setsid may be called between fork and exec.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        })
    };
    // However it ended: it may have answered before.
    wait(command, File::create(log)?, minutes, stop)?;
    let printed = read_ends(log, 0)?;
    let mut answers = printed.lines().filter_map(|l| l.strip_prefix(MARK));
    Ok(answers.rfind(|path| !path.is_empty()).map(String::from))
}

/// The PATH of the user, where `pipeflows` is too, with more folders before it.
/// It fails when a folder has a colon in its name, as that one cannot be in a PATH at all.
pub fn path(before: &[&Path]) -> Result<OsString, JoinPathsError> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut folders: Vec<PathBuf> = before.iter().map(|f| f.into()).collect();
    folders.extend([".cargo/bin", ".bun/bin", ".local/bin"].map(|f| home.join(f)));
    folders.push(folders::home());
    // Only on a Mac there is such a file.
    let of_shell = json::read(&shell_path_file()).unwrap_or_default();
    if let Some(path) = of_shell.as_str() {
        folders.extend(std::env::split_paths(path));
    }
    folders.extend(std::env::split_paths(&own_path()));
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

/// A command that runs, and whose output goes to the end of a file.
pub struct Started {
    child: Child,
    copied: Receiver<io::Result<u64>>,
}

impl Started {
    /// The output comes through a pipe: a command that writes to /dev/stderr would empty a file.
    pub fn new(command: &mut Command, mut log: File) -> io::Result<Started> {
        let alone = alone();
        let (mut output, input) = io::pipe()?;
        command.stdout(input.try_clone()?).stderr(input);
        let child = command.spawn();
        drop(alone);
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
    /// When it is done: the word of the way it takes, as in `pipeline::ways`.
    pub way: String,
    pub text: String,
    pub summary: String,
}

/// All that a run needs, so that it does not look at the job while the service works with it.
pub struct Task {
    /// The job of the step, and the one that the user started: the copy of the project and the TMPDIR are of that one.
    id: String,
    pub root: String,
    step: Value,
    results: BTreeMap<String, String>,
    /// The folder of the user.
    pub repo: PathBuf,
    /// The copy of the project, where the commands work.
    pub work: PathBuf,
    pub setups: Vec<Value>,
    log: PathBuf,
    pub minutes: f64,
    pub stop: Arc<AtomicBool>,
}

/// Why a run ended before the command of its step did.
pub enum Broken {
    Stopped,
    /// It took too long.
    Late(String),
    Error(String),
}

impl From<Result<Answer, Broken>> for Answer {
    fn from(result: Result<Answer, Broken>) -> Answer {
        match result {
            Ok(answer) => answer,
            Err(Broken::Stopped) => Answer {
                outcome: Outcome::Stopped,
                way: String::new(),
                text: String::new(),
                summary: "Stopped".into(),
            },
            Err(Broken::Late(why) | Broken::Error(why)) => Answer {
                outcome: Outcome::Error,
                way: String::new(),
                summary: one_line(why.lines().next().unwrap_or(""), 150),
                text: why,
            },
        }
    }
}

impl From<io::Error> for Broken {
    fn from(e: io::Error) -> Broken {
        Broken::Error(format!("The step could not run: {e}"))
    }
}

impl From<String> for Broken {
    fn from(why: String) -> Broken {
        Broken::Error(why)
    }
}

/// For those who only tell why.
impl From<Broken> for String {
    fn from(broken: Broken) -> String {
        match broken {
            Broken::Stopped => "It was stopped".into(),
            Broken::Late(why) | Broken::Error(why) => why,
        }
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
        Task {
            id: job.id.clone(),
            root: job.root.clone(),
            step: step.clone(),
            results: job.results.clone(),
            repo: job.repo.clone().into(),
            work: folders::work(&job.root),
            setups: job.setups.clone(),
            log: log(job),
            minutes,
            stop,
        }
    }

    /// Runs the command of its step.
    pub fn run(self) -> Answer {
        self.work().into()
    }

    /// Makes all that a step finds around it.
    pub fn prepare(&self) -> Result<(), Broken> {
        fs::create_dir_all(self.log.parent().unwrap_or(&self.log))?;
        fs::create_dir_all(folders::tmp(&self.root))?;
        File::create(&self.log)?;
        copy::prepare(self)
    }

    fn work(&self) -> Result<Answer, Broken> {
        self.prepare()?;
        let command = self.at(&self.work, bash(&self.step, &self.results));
        let (code, output) = self.execute(command, self.minutes)?;
        Ok(answer(&self.step, code, &output))
    }

    /// The variables that every step of a job gets, whether a command or an agent does it.
    pub fn variables(&self) -> [(&'static str, String); 2] {
        [
            ("TMPDIR", folders::tmp(&self.root).display().to_string()),
            // By this `pipeflows hook` knows who pulls.
            ("PIPEFLOWS_JOB", self.id.clone()),
        ]
    }

    /// Gives a command what all commands of a job find around them, and the folder where it works.
    pub fn at(&self, folder: &Path, mut command: Command) -> Command {
        command
            .current_dir(folder)
            .envs(self.variables())
            .stdin(Stdio::null())
            .process_group(0);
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
        match wait(command, log, minutes, &self.stop)? {
            End::Exit(status) => Ok((exit_code(status), read_ends(&self.log, before)?)),
            End::Late => Err(Broken::Late(format!(
                "It was stopped after {minutes} minutes"
            ))),
            End::Stopped => Err(Broken::Stopped),
        }
    }
}

/// Runs a command to its end, for so many minutes at most, or until `stop` is set. Its output goes to the end of `log`.
pub fn wait(mut command: Command, log: File, minutes: f64, stop: &AtomicBool) -> io::Result<End> {
    let mut started = Started::new(&mut command, log)?;
    let began = Instant::now();
    loop {
        if let Some(status) = started.over()? {
            return Ok(End::Exit(status));
        }
        let is_stopped = stop.load(Ordering::Relaxed);
        if is_stopped || began.elapsed().as_secs_f64() > minutes * 60.0 {
            end(&mut started.child)?;
            return Ok(if is_stopped { End::Stopped } else { End::Late });
        }
        std::thread::sleep(LOOK);
    }
}

pub enum End {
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
        let case = one_line(case, 200);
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
        Ok((way, text)) => Answer {
            outcome: Outcome::Done,
            text,
            summary: match way.as_str() {
                "" => format!("{title}: passed"),
                case => format!("{title}: {case}"),
            },
            way,
        },
        Err(text) => {
            let last = last_line(output).map(|l| format!(". {l}"));
            Answer {
                outcome: Outcome::Failed,
                way: String::new(),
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
        .map(|l| one_line(&colors.replace_all(l, ""), 120))
        .find(|l| !l.is_empty())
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
    use std::os::unix::fs::PermissionsExt;

    /// Asks a script in the place of the login shell. It gets a second.
    fn ask(name: &str, script: &str) -> Option<String> {
        let d = std::env::temp_dir().join(format!("pipeflows-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let shell = d.join("shell");
        fs::write(&shell, format!("#!/bin/bash\n{script}\n")).unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();
        let stop = AtomicBool::new(false);
        let answer = ask_shell(shell.to_str().unwrap(), &d.join("log"), 1.0 / 60.0, &stop).unwrap();
        fs::remove_dir_all(&d).unwrap();
        answer
    }

    #[test]
    fn the_login_shell_says_its_path() {
        // Like a real one: `-lic` and the command, after what the files of the user do and print.
        let real = r#"[ "$1" = -lic ] || exit 1
            echo Welcome; echo oh >&2; cat; printf 'no end of line'
            PATH="/opt/my tools/bin:/usr/bin:/bin"; eval "$2"; echo Bye; exit 3"#;
        let path = Some("/opt/my tools/bin:/usr/bin:/bin".to_string());
        assert_eq!(ask("real", real), path);
        assert_eq!(ask("other", "echo Welcome; echo /usr/bin"), None);
        assert_eq!(ask("empty", "PATH=; eval \"$2\""), None);

        let began = Instant::now();
        assert_eq!(ask("silent", "sleep 60"), None);
        assert_eq!(
            ask("stays", "PATH=/a:/bin; eval \"$2\"; sleep 60"),
            Some("/a:/bin".into())
        );
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    /// Only on a Mac this could go wrong, see `STARTING`.
    #[test]
    fn a_program_does_not_get_the_pipes_of_another_one() {
        for _ in 0..100 {
            let long = std::thread::spawn(|| {
                let log = File::create("/dev/null").unwrap();
                Started::new(Command::new("sleep").arg("5").process_group(0), log).unwrap()
            });
            let mut quick = Command::new("true");
            let quick = spawn(quick.stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
            let began = Instant::now();
            quick.wait_with_output().unwrap();
            let took = began.elapsed();
            let mut long = long.join().unwrap();
            signal(&long.child, libc::SIGKILL);
            long.child.wait().unwrap();
            assert!(took < Duration::from_secs(3), "it waited for the other one");
        }
    }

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
