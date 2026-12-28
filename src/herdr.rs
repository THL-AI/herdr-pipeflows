//! All that the engine wants from Herdr, which holds the agents in its tabs. See "Around the engine" in INTERFACE.md.
//! What takes a `stop` ends soon after that is set, with `Trouble::Stopped`.

use crate::command::{self, Broken, NEVER, program};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Said only when that is so.
pub const AWAY: &str = "Herdr does not answer";

/// Why Herdr did not do it.
pub enum Trouble {
    /// There is no such tab, or another program is in it.
    Gone,
    /// It does not answer now, as while it starts again. That says nothing about the tabs: they live on.
    Away(String),
    /// It answered, and will not do it.
    Refused(String),
    /// We did not wait for its answer. Whether it has done it, nobody knows.
    Stopped,
}

impl From<Broken> for Trouble {
    fn from(why: Broken) -> Trouble {
        match why {
            Broken::Stopped => Trouble::Stopped,
            Broken::Late(why) => Trouble::Away(why),
            Broken::Error(why) => Trouble::Refused(why),
        }
    }
}

impl Trouble {
    /// What the user reads of it, in one line.
    pub fn words(&self) -> String {
        match self {
            Trouble::Gone => "The program is not in its tab any more".into(),
            Trouble::Away(_) => AWAY.into(),
            Trouble::Refused(why) => {
                let why: Vec<&str> = why.split_whitespace().collect();
                format!("Herdr reports an error ({})", why.join(" "))
            }
            Trouble::Stopped => "It was stopped".into(),
        }
    }
}

impl From<Trouble> for String {
    fn from(why: Trouble) -> String {
        match why {
            Trouble::Gone => "the program is not in its tab any more".into(),
            Trouble::Away(why) | Trouble::Refused(why) => why,
            Trouble::Stopped => "it was stopped".into(),
        }
    }
}

/// What the program in a tab says about itself.
#[derive(Clone, PartialEq)]
pub struct Look {
    /// working, blocked (it asks for something), idle, done, error, or "" when it has never said it.
    pub state: String,
    pub said: String,
    /// Goes up each time when it stops working.
    pub turn: u64,
}

pub fn core_program() -> PathBuf {
    installed("PIPEFLOWS_HC", "herdr-core")
}

/// The window. The engine can do without it.
pub fn app_program() -> PathBuf {
    installed("PIPEFLOWS_APP", "herdr-app")
}

fn installed(variable: &str, name: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(
        || {
            let home = std::env::home_dir().unwrap_or_default();
            home.join(".local/bin").join(name)
        },
        PathBuf::from,
    )
}

fn core(args: &[&str], seconds: u64, stop: &AtomicBool) -> Result<String, Trouble> {
    call(&core_program(), args, seconds, stop)
}

/// What a program prints. It gets so many seconds.
pub fn call(
    path: &Path,
    args: &[&str],
    seconds: u64,
    stop: &AtomicBool,
) -> Result<String, Trouble> {
    let what = format!("{} {}", path.display(), args[0]);
    let mut command = program(&path.to_string_lossy());
    let done = command::ask(command.args(args), &what, seconds as f64, stop)?;
    let out = String::from_utf8_lossy(&done.stdout).into_owned();
    if done.status.success() {
        return Ok(out);
    }
    let said = String::from_utf8_lossy(&done.stderr);
    let why = format!("{what}: {}{}", said.trim(), out.trim());
    let error: Value = serde_json::from_str(&said).unwrap_or_default();
    Err(match error["error"]["kind"].as_str() {
        Some("not_found") => Trouble::Gone,
        Some("unavailable") => Trouble::Away(why),
        _ => Trouble::Refused(why),
    })
}

/// Starts a program in a tab, in the place of the one that had this name. Returns the address of the tab.
/// The window finds it by the ids of its space and its tab. It may be done twice, as the second one ends the first.
pub fn start(
    name: &str,
    space: &str,
    tab: &str,
    folder: &Path,
    argv: &[String],
    stop: &AtomicBool,
) -> Result<String, Trouble> {
    if let Err(why @ (Trouble::Away(_) | Trouble::Stopped)) = kill(name, stop) {
        return Err(why);
    }
    let (space, tab) = (format!("herdr.space={space}"), format!("herdr.tab={tab}"));
    let folder = folder.to_string_lossy();
    let mut args = vec!["run", "--bg", "--no-parent", "--json", "--name", name];
    args.extend(["--cwd", &folder, "--label", &space, "--label", &tab, "--"]);
    args.extend(argv.iter().map(String::as_str));
    let out = core(&args, 40, stop)?;
    let answer: Value = serde_json::from_str(&out).unwrap_or_default();
    let address = answer["address"].as_str().or(answer["terminal"].as_str());
    let address = address.ok_or(Trouble::Refused(format!("herdr-core run said: {out}")))?;
    Ok(address.into())
}

/// The process of the program that was just started there. 0: it has ended at once, and a shell is in its place.
pub fn pid(address: &str, argv: &[String], stop: &AtomicBool) -> Result<i64, Trouble> {
    let tab = get(address, stop)?;
    let is_it = tab["argv"] == json!(argv);
    Ok(tab["pid"].as_i64().filter(|_| is_it).unwrap_or(0))
}

fn get(address: &str, stop: &AtomicBool) -> Result<Value, Trouble> {
    match core(&["get", address, "--json"], 40, stop) {
        Ok(out) => serde_json::from_str(&out).map_err(|e| Trouble::Away(e.to_string())),
        // Only a clear word means that it is gone.
        Err(Trouble::Refused(why)) => Err(Trouble::Away(why)),
        Err(why) => Err(why),
    }
}

/// When a program is over, Herdr puts a shell in its place under the same address. So its process counts.
pub fn look(address: &str, pid: i64, stop: &AtomicBool) -> Result<Look, Trouble> {
    let tab = get(address, stop)?;
    if tab["state"] != "live" || tab["pid"] != pid {
        return Err(Trouble::Gone);
    }
    let word = |key: &str| tab["status"][key].as_str().unwrap_or("").to_string();
    Ok(Look {
        state: word("state"),
        said: word("msg"),
        turn: tab["turn"].as_u64().unwrap_or(0),
    })
}

/// Types a message to the agent and sends it. Herdr waits while the user is typing there.
pub fn write(address: &str, text: &str, stop: &AtomicBool) -> Result<(), Trouble> {
    core(&["send", address, text], 100, stop).map(|_| ())
}

/// Its screen, with what has scrolled away.
pub fn read(address: &str, seconds: u64, stop: &AtomicBool) -> Result<String, Trouble> {
    core(&["read", address, "--lines", "1000"], seconds, stop)
}

/// Takes a program that is over out of Herdr's list.
pub fn remove(address: &str) -> Result<(), Trouble> {
    core(&["rm", address], 10, &NEVER).map(|_| ())
}

fn kill(address: &str, stop: &AtomicBool) -> Result<(), Trouble> {
    core(&["kill", address], 10, stop).map(|_| ())
}

/// Asks again for some seconds while Herdr is away, as when it starts again.
pub fn again<T>(ask: impl Fn() -> Result<T, Trouble>) -> Result<T, Trouble> {
    let began = Instant::now();
    loop {
        match ask() {
            Err(Trouble::Away(_)) if began.elapsed() <= Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(300));
            }
            result => return result,
        }
    }
}

/// Presses the stop key of an agent, which stays in its tab. When that does not work, it ends the agent.
/// An error: the agent may go on.
pub fn interrupt(address: &str) -> Result<(), Trouble> {
    match again(|| core(&["interrupt", address], 10, &NEVER).map(|_| ())) {
        Ok(()) | Err(Trouble::Gone) => Ok(()),
        Err(_) => close(&[address]),
    }
}

/// Ends the programs in these tabs. One that is over already counts as ended: Herdr says yes to it, or that it knows no such tab.
/// An error is that of the first tab that has one: its program may live on, and those in others too.
pub fn close(addresses: &[impl AsRef<str> + Sync]) -> Result<(), Trouble> {
    let close = |address: &str| match again(|| kill(address, &NEVER)) {
        Err(Trouble::Gone) => Ok(()),
        result => result,
    };
    std::thread::scope(|scope| {
        let all: Vec<_> = addresses
            .iter()
            .map(|a| scope.spawn(move || close(a.as_ref())))
            .collect();
        let broke_off = |_| Err(Trouble::Refused("closing a tab broke off".into()));
        all.into_iter()
            .try_for_each(|one| one.join().unwrap_or_else(broke_off))
    })
}

/// What a space and a tab are called. Names belong to the window: while it is closed this fails, and they stay as Herdr makes them.
/// The window has to see the tab first, so this takes a moment.
/// A program that ends right after this has to wait for the thread.
pub fn name(space: String, title: String, tab: String, step: String) -> JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let _ = rename("space", &space, &title);
        let _ = rename("tab", &tab, &step);
    })
}

/// Names a `space` or a `tab`.
pub fn rename(what: &str, id: &str, name: &str) -> Result<(), Trouble> {
    let what = format!("{what}.rename");
    let which = json!({"id": id, "name": name}).to_string();
    call(&app_program(), &["do", &what, &which], 20, &NEVER).map(|_| ())
}
