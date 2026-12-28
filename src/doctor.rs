//! `pipeflows doctor`: is all here that the engine needs, and does Herdr still do what we ask of it?
//! It really opens a tab, for a few seconds, with a small program in the place of an agent.

use crate::ending::{ENDING, end_by_signals};
use crate::herdr::{self, Look, Trouble};
use crate::job::now;
use crate::{folders, json};
use serde_json::Value;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Says what it does like an agent, by OSC 7501 with its words in base64, and Esc stops its work.
/// It gets the state that it begins with, and the name of claude.
const AGENT: &str = r#"
say() { printf '\033]7501;state=%s:msg=aGVsbG8=\033\\' "$1"; }
stty -icanon -echo
if command -v "$2" > /dev/null; then echo "claude: found"; else echo "claude: missing"; fi
say "$1"
line=
while IFS= read -rsn1 key; do
  case $key in
    $'\033') say idle ;;
    ?) line+=$key ;;
    *)
      if [ -n "$line" ]; then say working; fi
      if [ -n "$line" ] && [ "$line" != work ]; then echo "I got: $line"; sleep 0.3; say idle; fi
      line= ;;
  esac
done
"#;

struct Doctor {
    wrong: u32,
    /// Its tab, by name and by address, and the process there.
    name: String,
    address: String,
    pid: i64,
}

pub fn doctor() -> Result<String, String> {
    end_by_signals();
    let mut doctor = Doctor {
        wrong: 0,
        name: format!("pl-doctor-{}", std::process::id()),
        address: String::new(),
        pid: 0,
    };
    doctor.examine();
    if ENDING.load(Ordering::Relaxed) {
        return Err("Stopped before it was through.".into());
    }
    say("\nNot tried: whether Claude itself tells Herdr what it does.");
    match doctor.wrong {
        0 => Ok("All is well.".into()),
        n => Err(format!("{n} wrong.")),
    }
}

impl Doctor {
    fn examine(&mut self) {
        let has_core = self.check("Herdr's core", |_| version(&herdr::core_program()));
        self.check("git", |_| version(Path::new("git")));
        self.check("bash", |_| version(Path::new("bash")));
        self.check("the service", |_| service());
        if !has_core {
            return say("-      the tabs: not tried without Herdr's core");
        }
        self.tabs();
        // Also when the start failed: it may have opened the tab without telling us where. Not a check, as Ctrl-C must not stop it.
        let left = self.leave();
        self.tell("leaves nothing behind", left);
    }

    /// Whether it is as it should be. A test may return a few words to show.
    fn check(
        &mut self,
        title: &str,
        test: impl FnOnce(&mut Doctor) -> Result<String, String>,
    ) -> bool {
        if ENDING.load(Ordering::Relaxed) {
            return false;
        }
        let result = test(self);
        self.tell(title, result)
    }

    fn tell(&mut self, title: &str, result: Result<String, String>) -> bool {
        match &result {
            Ok(words) if words.is_empty() => say(&format!("ok     {title}")),
            Ok(words) => say(&format!("ok     {title}: {words}")),
            Err(why) => {
                self.wrong += 1;
                say(&format!("WRONG  {title}: {}", why.trim()));
            }
        }
        result.is_ok()
    }

    fn tabs(&mut self) {
        if !self.check("starts a program in a tab", |d| d.start("idle")) {
            return;
        }
        self.check("finds claude there", |d| d.finds_claude());
        self.window();
        self.check("writes to it, reads it, sees when it is ready", |d| {
            d.talk()
        });
        self.check("stops its work", |d| d.stop());
        self.check("sees that it asks for something", |d| {
            d.leave()?;
            d.start("blocked")?;
            d.says("blocked").map(|_| String::new())
        });
        self.check("ends it, and sees that it is gone", |d| d.end());
    }

    fn start(&mut self, state: &str) -> Result<String, String> {
        let argv = ["env", "bash", "-c", AGENT, "doctor", state, &claude()].map(String::from);
        let home = std::env::home_dir().unwrap_or_default();
        self.address = herdr::start(&self.name, &self.name, &self.tab(), &home, &argv, &ENDING)?;
        self.pid = herdr::pid(&self.address, &argv, &ENDING)?;
        if self.pid == 0 {
            return Err("the program ended at once, or Herdr shows another one".into());
        }
        Ok(String::new())
    }

    fn tab(&self) -> String {
        format!("{}-tab", self.name)
    }

    fn look(&self) -> Result<Look, Trouble> {
        herdr::look(&self.address, self.pid, &ENDING)
    }

    /// Waits until Herdr has heard that the program is in this state.
    fn says(&self, state: &str) -> Result<Look, String> {
        let mut last = String::new();
        let found = until("nothing else came", || {
            let look = self.look()?;
            last.clone_from(&look.state);
            Ok((look.state == state).then_some(look))
        });
        let look = found.map_err(|why| {
            format!("the program said that it is {state}, Herdr says \"{last}\": {why}")
        })?;
        if look.said != "hello" {
            return Err(format!(
                "its words \"hello\" came as \"{}\" from Herdr",
                look.said
            ));
        }
        Ok(look)
    }

    /// Herdr gives a tab the PATH of the login shell, not ours, so only a program in a tab can say it.
    fn finds_claude(&mut self) -> Result<String, String> {
        let is_there = until("its screen cannot be read", || {
            let screen = herdr::read(&self.address, 10, &ENDING)?;
            let is_there = screen.contains("claude: found");
            Ok((is_there || screen.contains("claude: missing")).then_some(is_there))
        })?;
        if is_there {
            return Ok(String::new());
        }
        Err(format!("no `{}` on the PATH of the tabs", claude()))
    }

    /// The names that the window shows. It may be closed, or not be on this computer at all.
    fn window(&mut self) {
        let title = "names the tab in the window";
        let app = herdr::app_program();
        if !app.exists() {
            return say(&format!("-      {title}: not tried, no {}", app.display()));
        }
        if let Err(why) = herdr::call(&app, &["ls"], 10, &ENDING) {
            let why = String::from(why);
            return say(&format!("-      {title}: not tried, {}", why.trim()));
        }
        self.check(title, |d| {
            until("the window does not show the tab", || {
                let all = herdr::call(&app, &["ls"], 10, &ENDING)?;
                Ok(all.contains(&d.name).then_some(()))
            })?;
            herdr::rename("space", &d.name, "Doctor")?;
            herdr::rename("tab", &d.tab(), "Doctor")?;
            Ok(String::new())
        });
    }

    fn talk(&mut self) -> Result<String, String> {
        let before = self.says("idle")?.turn;
        herdr::write(&self.address, "one two", &ENDING)?;
        until("the message did not arrive", || {
            let screen = herdr::read(&self.address, 10, &ENDING)?;
            Ok(screen.contains("I got: one two").then_some(()))
        })?;
        until("Herdr did not count that it stopped working", || {
            let look = self.look()?;
            let is_ready = ["idle", "done"].contains(&look.state.as_str());
            Ok((is_ready && look.turn > before).then_some(String::new()))
        })
    }

    fn stop(&mut self) -> Result<String, String> {
        herdr::write(&self.address, "work", &ENDING)?;
        self.says("working")?;
        herdr::interrupt(&self.address)?;
        self.says("idle").map(|_| String::new())
    }

    fn end(&mut self) -> Result<String, String> {
        herdr::close(&[&self.address])?;
        until("it still runs", || match self.look() {
            Ok(_) => Ok(None),
            Err(Trouble::Gone) => Ok(Some(String::new())),
            Err(why) => Err(why),
        })
    }

    /// Ends the program and takes it out of Herdr's list.
    fn leave(&self) -> Result<String, String> {
        match herdr::close(&[&self.name]).and_then(|()| herdr::remove(&self.name)) {
            Ok(()) | Err(Trouble::Gone) => Ok(String::new()),
            Err(why) => Err(format!(
                "{} may still be in Herdr: {}",
                self.name,
                String::from(why)
            )),
        }
    }
}

/// Prints a line at once. A reader that has gone does not matter: the tab still has to be cleaned up.
fn say(line: &str) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

/// Asks again and again, for some seconds, also while Herdr is away. `what` says what is wrong when nothing comes.
fn until<T>(what: &str, mut look: impl FnMut() -> Result<Option<T>, Trouble>) -> Result<T, String> {
    let began = Instant::now();
    loop {
        let away = match look() {
            Ok(Some(found)) => return Ok(found),
            Ok(None) => String::new(),
            Err(Trouble::Away(why)) => format!(" ({})", why.trim()),
            Err(why) => return Err(why.into()),
        };
        if ENDING.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if began.elapsed() > Duration::from_secs(8) {
            return Err(format!("{what}{away}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn claude() -> String {
    std::env::var("PIPEFLOWS_CLAUDE").unwrap_or("claude".into())
}

fn version(program: &Path) -> Result<String, String> {
    let said = herdr::call(program, &["--version"], 20, &ENDING)?;
    Ok(said.lines().next().unwrap_or("").into())
}

fn service() -> Result<String, String> {
    const DOWN: &str = "it does not run, or falls over again and again. `pipeflows wake` starts it, its log says more";
    let home = folders::home();
    let state = json::read_or(&home.join("state.json"), Value::Null)?;
    if state["time"]
        .as_f64()
        .is_none_or(|time| now() - time > 60.0)
    {
        return Err(DOWN.into());
    }
    // It holds the lock as long as it runs. One that falls over and is started again lets it go in between.
    let lock = File::open(home.join("lock")).map_err(|e| format!("cannot open its lock: {e}"))?;
    for _ in 0..8 {
        match lock.try_lock() {
            Ok(()) => return Err(DOWN.into()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(400)),
            Err(TryLockError::Error(e)) => return Err(format!("cannot look at its lock: {e}")),
        }
    }
    Ok(String::new())
}
