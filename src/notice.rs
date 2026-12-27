//! A notice on the desktop, so that the user knows that a job waits for them.

use crate::command::{program, spawn};
use std::process::Stdio;

/// Shows it beside the work. Where that does not work out, there is none.
pub fn show(title: &str, text: &str) {
    if std::env::var_os("PIPEFLOWS_QUIET").is_some() {
        return;
    }
    let mut command = if cfg!(target_os = "macos") {
        let mut command = program("osascript");
        for line in [
            "on run a",
            "display notification (item 2 of a) with title (item 1 of a)",
            "end run",
        ] {
            command.args(["-e", line]);
        }
        command
    } else {
        let mut command = program("notify-send");
        // After -- a text may begin with a dash.
        command.args(["-a", "Pipeflows", "--"]);
        command
    };
    command
        .args([title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // It waits for the program, or that would stay as a zombie.
    std::thread::spawn(move || spawn(&mut command).and_then(|mut child| child.wait()));
}
