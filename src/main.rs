mod check;
mod draw;
mod folders;
mod json;
mod pipeline;
mod timers;

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
pipeflows check FILE           what is wrong in a pipeline file or a timers.json; draws it and remembers its project
pipeflows list                 every pipeline of every known project, as JSON
pipeflows unseen --file FILE   what is in the folder of the user and a new job would not see, as JSON";

/// The exit codes are those of INTERFACE.md: 0 done, 1 refused, 2 wrong usage.
fn main() -> ExitCode {
    // An argument that is not UTF-8 becomes a name that does not exist.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["check", file] => check::check(Path::new(file)),
        ["list"] => folders::list(),
        ["unseen", "--file", file] => folders::unseen(Path::new(file)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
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
