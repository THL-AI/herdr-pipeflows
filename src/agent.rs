//! An agent that does a step in a tab of Herdr. This runs in a thread of its own: it gives the agent its work, and watches it until
//! the service has the result. The agent does not depend on that: it goes on while the service or Herdr starts again.

use crate::command::{Answer, Broken, LOOK, Task};
use crate::herdr::{self, Look, Trouble};
use crate::job::{Job, Outcome, Tab, one_line};
use crate::json::text;
use crate::settings::Settings;
use crate::{folders, prompt, tab};
use regex_lite::Regex;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What the thread of a run tells the service.
pub enum News {
    /// The agent is in this tab, or has got its work there.
    Tab(Tab),
    /// Its last words about what it does.
    Said(String),
    /// It needs the user, or does not need them any more.
    Need(Option<Need>),
    Over(Answer),
    /// The service wanted the thread to end. The agent goes on.
    Left,
}

/// Why an agent needs the user: the kind of the card, `tab` or `late`, and its question.
#[derive(Clone)]
pub struct Need {
    pub kind: &'static str,
    pub ask: String,
}

pub struct Agent {
    task: Task,
    job: Job,
    title: String,
    knows_about: bool,
    /// Its step is a conversation, and has its card already. So nothing pushes the agent, and it asks for no other card.
    is_talk: bool,
    settings: Settings,
    /// Set when the service does not need this thread any more.
    stop: Arc<AtomicBool>,
    /// Set before `stop` when the user wants the agent to stop too.
    halt: Arc<AtomicBool>,
    /// Set when the user has said that a late agent may go on.
    go: Arc<AtomicBool>,
    tell: Box<dyn Fn(News) + Send>,
    tab: Tab,
    /// Its work was sent to it, but maybe nobody knows whether it has arrived. If it surely has, `tab.told` says so.
    may_be_told: bool,
    said: String,
    /// The last words are not its own but those about a trouble with Herdr.
    is_trouble: bool,
    need: Option<Need>,
    /// Why an agent that was started just before the step was stopped could not be ended.
    lives_on: Option<Trouble>,
    /// When there was last something new.
    changed: Instant,
}

/// What the watch remembers from one look to the next.
struct Watch {
    began: Instant,
    /// What still has to be typed into the tab.
    text: String,
    last: Option<Look>,
    /// Its turns before it got its work. Not known: those at the first look.
    turn: Option<u64>,
    is_reminded: bool,
}

impl Agent {
    pub fn new(
        task: Task,
        job: &Job,
        knows_about: bool,
        settings: Settings,
        [stop, halt, go]: [Arc<AtomicBool>; 3],
        tell: impl Fn(News) + Send + 'static,
    ) -> Agent {
        let step = &job.steps[job.at];
        Agent {
            task,
            title: text(step, "title").into(),
            tab: job.tabs.get(text(step, "id")).cloned().unwrap_or_default(),
            job: job.clone(),
            knows_about,
            is_talk: job.is_talk(),
            settings,
            stop,
            halt,
            go,
            tell: Box::new(tell),
            may_be_told: false,
            said: String::new(),
            is_trouble: false,
            need: None,
            lives_on: None,
            changed: Instant::now(),
        }
    }

    pub fn run(mut self) -> News {
        let result = self.work();
        let is_halted = self.halt.load(Ordering::SeqCst);
        if matches!(result, Err(Broken::Stopped)) {
            let is_told = self.job.has_its_work(&self.tab);
            if is_told && !is_halted {
                return News::Left;
            }
            if is_halted && (is_told || self.may_be_told) {
                // The agent stays in its tab, where it can go on later.
                self.lives_on = herdr::interrupt(&self.tab.address).err();
            }
        }
        let mut answer = Answer::from(result);
        // When only the service ends, the next one starts the step again: it tells the agent once more, or puts another in its place.
        if let Some(why) = self.lives_on.filter(|_| is_halted) {
            answer.text = format!("{}, so {} may still be at work", why.words(), self.title);
        }
        News::Over(answer)
    }

    fn work(&mut self) -> Result<Answer, Broken> {
        // After a restart of the service the agent may be at work already.
        if self.job.has_its_work(&self.tab) {
            return self.watch(String::new(), None);
        }
        self.task.prepare()?;
        let text = self.enter()?;
        // Without a text it is new and got its work as it started, so it had no turn before. Our first look may come after its first turn.
        let turn = text.is_empty().then_some(0);
        self.watch(text, turn)
    }

    /// Finds the tab of the agent, or opens one. Returns what has to be typed there.
    fn enter(&mut self) -> Result<String, Broken> {
        let step = &self.job.steps[self.job.at];
        let id = text(step, "id").to_string();
        let is_again = self.job.interrupted || !self.job.reply.is_empty();
        let is_fresh = step["fresh"] == true && !is_again;
        let command = step["agent"].as_str().unwrap_or(&self.job.agent);
        let words: Vec<String> = command.split(' ').map(String::from).collect();
        let old = self.tab.clone();
        if !is_fresh && self.is_there(&old)? {
            return self.message(old.told > 0);
        }

        let is_claude = words[0] == "claude";
        if !is_claude && !self.job.mcp {
            let why = format!(
                "MCP servers are turned off for this job. That is possible only for claude, not for {}",
                words[0]
            );
            return Err(Broken::Error(why));
        }
        // Without its tab only claude can go on in its old conversation.
        let resumes = is_claude && !is_fresh && is_kept(&old.session);
        let message = self.message(resumes && old.told > 0)?;
        let tmp = folders::tmp(&self.job.root).display().to_string();
        let mut argv = vec!["env".into(), format!("CLAUDE_CODE_TMPDIR={tmp}")];
        let variables = self.task.variables().into_iter();
        argv.extend(variables.map(|(name, value)| format!("{name}={value}")));
        let mut session = String::new();
        if is_claude {
            session = if resumes { old.session } else { new_session()? };
            argv.push(std::env::var("PIPEFLOWS_CLAUDE").unwrap_or("claude".into()));
            argv.extend_from_slice(&words[1..]);
            argv.extend(["--permission-mode", "auto"].map(String::from));
            if !self.job.mcp {
                argv.extend(["--strict-mcp-config", "--no-chrome"].map(String::from));
            }
            let (me, job) = (prompt::command(), &self.job.id);
            argv.push("--allowedTools".into());
            argv.extend(["hand-in", "plan"].map(|what| format!("Bash({me} {what} {job}:*)")));
            let conversation = if resumes { "--resume" } else { "--session-id" };
            argv.extend([conversation, &session, "--", &message].map(String::from));
        } else {
            argv.extend(words);
        }

        let names = tab::names(&self.job, &id);
        let work = self.task.work.clone();
        let stop = self.stop.clone();
        let started = self
            .patient(|| herdr::start(&names.name, &names.space, &names.id, &work, &argv, &stop))
            .and_then(|address| {
                Ok((
                    self.patient(|| herdr::pid(&address, &argv, &stop))?,
                    address,
                ))
            });
        if let Err(Broken::Stopped) = started {
            // It may be at work already, and nobody would know its tab.
            self.lives_on = herdr::close(&[&names.name]).err();
        }
        let (pid, address) = started?;
        herdr::name(names.space, names.title, names.id, self.title.clone());
        self.tab = Tab {
            address,
            pid,
            session,
            told: if is_claude { self.job.ticket } else { 0 },
        };
        (self.tell)(News::Tab(self.tab.clone()));
        // Any other agent takes what is typed into its tab.
        Ok(if is_claude { String::new() } else { message })
    }

    fn is_there(&mut self, tab: &Tab) -> Result<bool, Broken> {
        if tab.address.is_empty() {
            return Ok(false);
        }
        let stop = self.stop.clone();
        self.patient(|| match herdr::look(&tab.address, tab.pid, &stop) {
            Ok(_) => Ok(true),
            Err(Trouble::Gone) => Ok(false),
            Err(why) => Err(why),
        })
    }

    /// The work in words. A very long one goes into a file, as an argument of a program has its limit.
    fn message(&self, knows_work: bool) -> Result<String, Broken> {
        let text = prompt::work(&self.job, knows_work, self.knows_about);
        if text.len() <= 100_000 {
            return Ok(text);
        }
        let name = format!("{}-{}.md", self.job.id, self.job.ticket);
        let file = folders::tmp(&self.job.root).join(name);
        fs::write(&file, text)?;
        Ok(format!("Read {} and do what it says.", file.display()))
    }

    /// Asks Herdr until it answers.
    fn patient<T>(&mut self, ask: impl Fn() -> Result<T, Trouble>) -> Result<T, Broken> {
        self.changed = Instant::now();
        loop {
            match ask() {
                Ok(answer) => {
                    self.needs(None);
                    return Ok(answer);
                }
                Err(why @ Trouble::Away(_)) => self.has_trouble(&why),
                Err(Trouble::Gone) => return Err(Broken::Error("The tab was gone at once".into())),
                Err(Trouble::Refused(why)) => return Err(Broken::Error(why)),
                Err(Trouble::Stopped) => return Err(Broken::Stopped),
            }
            self.pause()?;
            if self.go.swap(false, Ordering::Relaxed) {
                self.need = None;
                self.changed = Instant::now();
            }
        }
    }

    /// Until the next look. It ends at once when the service does not need this thread any more.
    fn pause(&self) -> Result<(), Broken> {
        let began = Instant::now();
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return Err(Broken::Stopped);
            }
            let left = self.settings.poll_seconds - began.elapsed().as_secs_f64();
            if left <= 0.0 {
                return Ok(());
            }
            std::thread::sleep(Duration::from_secs_f64(left.min(LOOK.as_secs_f64())));
        }
    }

    fn watch(&mut self, text: String, turn: Option<u64>) -> Result<Answer, Broken> {
        self.changed = Instant::now();
        let mut watch = Watch {
            began: Instant::now(),
            text,
            last: None,
            turn,
            is_reminded: false,
        };
        loop {
            if self.go.swap(false, Ordering::Relaxed) {
                self.need = None;
                self.changed = Instant::now();
                watch.began = Instant::now();
            }
            match self.look(&mut watch) {
                Ok(Some(answer)) => return Ok(answer),
                Ok(None) => {}
                Err(Trouble::Gone) => {
                    return Err(Broken::Error(
                        "The agent in its tab was gone before it handed in a result".into(),
                    ));
                }
                Err(Trouble::Stopped) => return Err(Broken::Stopped),
                Err(why) => self.has_trouble(&why),
            }
            self.pause()?;
        }
    }

    /// One look at the tab. What it says about itself is only a hint: the step is over when its result is handed in.
    fn look(&mut self, watch: &mut Watch) -> Result<Option<Answer>, Trouble> {
        let look = herdr::look(&self.tab.address, self.tab.pid, &self.stop)?;
        let turn = *watch.turn.get_or_insert(look.turn);
        let is_about_away = |need: &Need| need.ask.starts_with(herdr::AWAY);
        if self.need.as_ref().is_some_and(is_about_away) {
            self.needs(None); // it answers again
        }
        if watch.last.as_ref() != Some(&look) {
            watch.last = Some(look.clone());
            self.changed = Instant::now();
        }
        let still = self.changed.elapsed().as_secs_f64();
        let works = watch.began.elapsed().as_secs_f64();
        let (title, settings) = (self.title.clone(), self.settings);
        let need = |kind, ask| Some(Need { kind, ask });
        let mut needs = None;
        if look.state == "blocked" {
            needs = need(
                "tab",
                if look.said.is_empty() {
                    format!("{title} needs an answer in its tab")
                } else {
                    format!("{title} asks: {}", look.said)
                },
            );
        } else if !watch.text.is_empty() {
            // A new one has to be on its feet first. Not every agent says when it is.
            let is_ready = self.tab.told > 0
                || ["idle", "done"].contains(&look.state.as_str())
                || works > 20.0 * settings.poll_seconds;
            if is_ready {
                self.may_be_told = true;
                herdr::write(&self.tab.address, &watch.text, &self.stop)?;
                watch.text.clear();
                watch.turn = Some(look.turn);
                self.changed = Instant::now();
                self.tab.told = self.job.ticket;
                (self.tell)(News::Tab(self.tab.clone()));
            }
        } else if self.is_talk {
            // It is still for as long as the user thinks.
        } else if !["", "working"].contains(&look.state.as_str()) && still > settings.quiet_seconds
        {
            let screen = herdr::read(&self.tab.address, 40, &self.stop)?;
            if let Some(text) = limit(&screen) {
                return Ok(Some(Answer {
                    outcome: Outcome::Limit,
                    way: String::new(),
                    text,
                    summary: "The subscription limit is reached".into(),
                }));
            }
            // More turns than ours: the user has been talking with it, so do not push.
            if watch.is_reminded || look.turn > turn + 1 {
                needs = need("tab", format!("{title} stopped without a result"));
            } else {
                let reminder = prompt::reminder(&self.job, self.knows_about);
                herdr::write(&self.tab.address, &reminder, &self.stop)?;
                watch.is_reminded = true;
                watch.turn = Some(look.turn);
                self.changed = Instant::now();
            }
        } else if still > settings.silent_minutes * 60.0 {
            let minutes = settings.silent_minutes;
            let ask = format!("{title} has been silent for {minutes} minutes");
            needs = need("late", ask);
        } else if works > settings.step_minutes * 60.0 {
            let minutes = settings.step_minutes;
            needs = need("late", format!("{title} has worked for {minutes} minutes"));
        }
        // Only now, as a trouble with Herdr on the way here stays shown until there is none.
        if look.said.is_empty() && self.is_trouble {
            self.said.clear();
            (self.tell)(News::Said(String::new()));
        }
        self.is_trouble = false;
        self.says(&look.said);
        self.needs(needs);
        Ok(None)
    }

    /// The agent goes on while Herdr is away or refuses something, and can hand in too. So this only waits.
    fn has_trouble(&mut self, why: &Trouble) {
        let why = why.words();
        self.says(&why);
        self.is_trouble = true;
        if self.changed.elapsed().as_secs_f64() > self.settings.silent_minutes * 60.0 {
            let ask = format!("{why}. {} may still be at work", self.title);
            self.needs(Some(Need { kind: "late", ask }));
        }
    }

    fn says(&mut self, words: &str) {
        let words = one_line(words, 160);
        if !words.is_empty() && words != self.said {
            self.said = words.clone();
            (self.tell)(News::Said(words));
        }
    }

    fn needs(&mut self, need: Option<Need>) {
        if self.is_talk {
            return;
        }
        // Each question in the tab gets a card of its own. The words of a late one may be an error of Herdr, another one at each look.
        let what = |need: &Need| (need.kind, (need.kind == "tab").then(|| need.ask.clone()));
        if self.need.as_ref().map(what) != need.as_ref().map(what) {
            self.need = need.clone();
            (self.tell)(News::Need(need));
        }
    }
}

/// The end of the screen, when it says that the subscription limit is reached.
fn limit(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let end = lines[lines.len().saturating_sub(15)..].join("\n");
    let words = Regex::new(
        r"(?i)(hit|reached|exceeded) your.{0,40}limit|usage limit reached|limit will reset",
    );
    let words = words.expect("our own pattern");
    words.is_match(&end).then_some(end)
}

/// Whether Claude Code still has this conversation.
fn is_kept(session: &str) -> bool {
    if session.is_empty() {
        return false;
    }
    let projects = fs::read_dir(claude_projects());
    let mut projects = projects.into_iter().flatten().flatten();
    projects.any(|p| p.path().join(format!("{session}.jsonl")).exists())
}

/// Where Claude Code keeps its conversations, in one folder for each folder where it worked.
pub fn claude_projects() -> PathBuf {
    let folder = std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(
        || std::env::home_dir().unwrap_or_default().join(".claude"),
        PathBuf::from,
    );
    folder.join("projects")
}

/// A random UUID, as Claude Code wants it for a new conversation.
fn new_session() -> Result<String, Broken> {
    let mut bytes = [0; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    Ok(parts.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_a_uuid() {
        let session = new_session().unwrap_or_default();
        let hex = "[0-9a-f]";
        let uuid = format!("{hex}{{8}}-{hex}{{4}}-4{hex}{{3}}-[89ab]{hex}{{3}}-{hex}{{12}}");
        assert!(crate::json::fits(&session, &uuid), "{session}");
    }

    #[test]
    fn the_limit_counts_only_at_the_end_of_the_screen() {
        assert!(limit("x\nYou've hit your session limit\n\n> \n").is_some());
        let old = format!("You've hit your session limit\n{}", "work\n".repeat(15));
        assert!(limit(&old).is_none());
        assert!(limit("The speed limit is 50").is_none());
    }
}
