mod agent;
mod awake;
mod beside;
mod card;
mod check;
mod clear;
mod command;
mod copy;
mod doctor;
mod draw;
mod ending;
mod folders;
mod git;
mod herdr;
mod inbox;
mod job;
mod json;
mod notice;
mod numbers;
mod pipeline;
mod prices;
mod prompt;
mod rehearse;
mod service;
mod settings;
mod state;
mod tab;
mod timers;

use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitCode};

const USAGE: &str = "\
pipeflows serve                the service, which runs the jobs; only one runs in a data folder
pipeflows wake                 starts the service, or starts it again
pipeflows start --file FILE [--from STEP] [--set NAME=TEXT]... [TEXT]
                               begins a job and prints its id; TEXT is the first input, and after -- it may begin with a dash
pipeflows hook NAME [--repo FOLDER] [--set NAME=TEXT]... [--title TITLE]
                               starts every pipeline of the project that listens to this hook
pipeflows timers               the timers of all known projects, for people
pipeflows timer ID on|off      a timer is off until you turn it on, on each computer
pipeflows timer-save --file FILE [--instead ID] on|off JSON
                               writes a timer into the timers.json beside this file, a new one or in place of another
pipeflows timer-delete ID      takes a timer out of its file
pipeflows status               what the service does, for people
pipeflows doctor               whether all is there that the jobs need, and Herdr does what we ask of it
pipeflows past PROJECT N       the last N finished jobs of a project, as JSON
pipeflows answer JOB CARD CHOICE [NOTE]
                               answers a card
pipeflows cancel JOB           ends a job, with all that it calls
pipeflows stop                 halts all work on this computer, also after a restart
pipeflows continue             lets it go on
pipeflows parallel N           how many jobs work at once, 1 to 9
pipeflows log JOB              shows what its last command prints, in a tab of Herdr
pipeflows try JOB              starts what the card asks you to look at, in a tab, and prints its address
pipeflows numbers --file FILE [--last N] [--job JOB] --json
                               what a pipeline takes, as JSON: the average of its last finished jobs, or one job
pipeflows check FILE           what is wrong in a pipeline file or a timers.json; draws it and remembers its project
pipeflows rehearse ...         tries the commands of a pipeline on a copy of the project; alone it says how
pipeflows list                 every pipeline of every known project, as JSON
pipeflows unseen --file FILE   what is in the folder of the user and a new job would not see, as JSON
pipeflows hand-in JOB TICKET done|failed|ask SUMMARY [--case CASE]
                               for agents: ends the step, with its result as input; a route needs the case
pipeflows plan JOB TICKET      for agents: shows the checklist in the input";

/// The exit codes are those of INTERFACE.md: 0 done, 1 refused, 2 wrong usage.
fn main() -> ExitCode {
    // An argument that is not UTF-8 becomes a name that does not exist.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["serve"] => service::serve(),
        ["wake"] => wake(),
        ["start", ref rest @ ..] => match start(rest) {
            Some(o) => inbox::only_the_user().and_then(|()| job::start(&o)),
            None => return wrong_usage(),
        },
        ["status"] => state::status(),
        ["doctor"] => doctor::doctor(),
        ["past", project, n] => match n.parse() {
            Ok(n) => state::past(project, n),
            Err(_) => return wrong_usage(),
        },
        ["numbers", ref rest @ ..] => match numbers(rest) {
            Some(o) => numbers::numbers(&o),
            None => return wrong_usage(),
        },
        ["answer", job, card, choice] => inbox::answer(job, card, choice, ""),
        ["answer", job, card, choice, note] => inbox::answer(job, card, choice, note),
        ["hook", name, ref rest @ ..] => match hook(name, rest) {
            Some(o) => inbox::hook(&o),
            None => return wrong_usage(),
        },
        ["cancel", job] => inbox::cancel(job),
        ["stop"] => inbox::to_all(&serde_json::json!({"cmd": "stop"})),
        ["continue"] => inbox::to_all(&serde_json::json!({"cmd": "continue"})),
        ["parallel", n] => match n.parse() {
            Ok(n @ 1..=9_u64) => inbox::to_all(&serde_json::json!({"cmd": "parallel", "n": n})),
            _ => return wrong_usage(),
        },
        ["log", job] => inbox::log(job),
        ["try", job] => inbox::try_it(job),
        [
            "hand-in",
            job,
            ticket,
            outcome @ ("done" | "failed" | "ask"),
            summary,
            ref case @ ..,
        ] => match (ticket.parse(), case) {
            (Ok(ticket), []) => inbox::hand_in(job, ticket, outcome, summary, ""),
            (Ok(ticket), ["--case", case]) => inbox::hand_in(job, ticket, outcome, summary, case),
            _ => return wrong_usage(),
        },
        ["plan", job, ticket] => match ticket.parse() {
            Ok(ticket) => inbox::plan(job, ticket),
            Err(_) => return wrong_usage(),
        },
        ["timers"] => timers::for_people(),
        ["timer", id, what @ ("on" | "off")] => inbox::timer(id, what == "on"),
        ["timer-save", "--file", file, what @ ("on" | "off"), timer] => {
            inbox::timer_save(Path::new(file), None, what == "on", timer)
        }
        [
            "timer-save",
            "--file",
            file,
            "--instead",
            id,
            what @ ("on" | "off"),
            timer,
        ] => inbox::timer_save(Path::new(file), Some(id), what == "on", timer),
        ["timer-delete", id] => inbox::timer_delete(id),
        ["check", file] => check::check(Path::new(file)),
        ["list"] => folders::list(),
        ["unseen", "--file", file] => folders::unseen(Path::new(file)),
        ["rehearse"] => Ok(rehearse::HOW.into()),
        ["rehearse", "new", file, case] => rehearse::new(Path::new(file), case),
        ["rehearse", "step", folder, step, ref given @ ..] => {
            rehearse::step(Path::new(folder), step, given)
        }
        ["rehearse", "push", folder, branch, path, text] => {
            rehearse::push(Path::new(folder), branch, path, text)
        }
        ["rehearse", "end", file] => rehearse::end(Path::new(file)),
        ["rehearse", ..] => {
            eprintln!("{}", rehearse::HOW);
            return ExitCode::from(2);
        }
        _ => return wrong_usage(),
    };
    match result {
        Ok(text) if text.is_empty() => ExitCode::SUCCESS,
        // Not println!, which panics when the reader has gone, as in `pipeflows list | head`.
        Ok(text) => match writeln!(std::io::stdout(), "{text}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        },
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn wrong_usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// The words after `start`. None: they make no sense.
fn start<'a>(words: &[&'a str]) -> Option<job::Start<'a>> {
    let mut o = job::Start::default();
    let mut texts = vec![];
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        match word {
            "--file" => o.file = words.next()?,
            "--from" => o.from = Some(words.next()?),
            "--set" => o.set.push(words.next()?.split_once('=')?),
            "--" => texts.extend(words.by_ref()),
            _ if word.starts_with("--") => return None,
            _ => texts.push(word),
        }
    }
    o.text = texts.first().copied().unwrap_or("");
    (!o.file.is_empty() && texts.len() < 2).then_some(o)
}

/// The words after `hook NAME`. None: they make no sense.
fn hook<'a>(name: &'a str, words: &[&'a str]) -> Option<inbox::Hook<'a>> {
    let mut o = inbox::Hook {
        name,
        repo: ".",
        set: vec![],
        title: "",
    };
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        match word {
            "--repo" => o.repo = words.next()?,
            "--set" => o.set.push(words.next()?.split_once('=')?),
            "--title" => o.title = words.next()?,
            _ => return None,
        }
    }
    Some(o)
}

/// The words after `numbers`. None: they make no sense.
fn numbers<'a>(words: &[&'a str]) -> Option<numbers::Asked<'a>> {
    let (mut file, mut last, mut job, mut is_json) = (None, 20, None, false);
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        match word {
            "--file" => file = Some(Path::new(words.next()?)),
            "--last" => last = words.next()?.parse().ok()?,
            "--job" => job = Some(words.next()?),
            "--json" => is_json = true,
            _ => return None,
        }
    }
    is_json.then_some(())?;
    Some(numbers::Asked {
        file: file?,
        last,
        job,
    })
}

/// Starts the service, or starts it again. It has to be installed.
fn wake() -> Result<String, String> {
    let run = |program: &str, args: &[&str]| {
        let done = Command::new(program).args(args).output();
        let done = done.map_err(|e| format!("{program}: {e}"))?;
        if done.status.success() {
            return Ok(String::new());
        }
        let why = String::from_utf8_lossy(&done.stderr);
        Err(format!("{program}: {}", why.trim()))
    };
    if cfg!(target_os = "macos") {
        // SAFETY: it only asks for a number and cannot fail.
        let domain = format!("gui/{}", unsafe { libc::getuid() });
        let file = std::env::home_dir()
            .unwrap_or_default()
            .join("Library/LaunchAgents/pipeflows.plist");
        // This one fails when it is there already; the next one says what is wrong.
        let _ = run(
            "launchctl",
            &["bootstrap", &domain, &file.to_string_lossy()],
        );
        let service = format!("{domain}/pipeflows");
        return run("launchctl", &["kickstart", "-k", &service]);
    }
    // After it fell over several times, systemd would refuse without this.
    let _ = run("systemctl", &["--user", "reset-failed", "pipeflows"]);
    run("systemctl", &["--user", "restart", "pipeflows"])
}
