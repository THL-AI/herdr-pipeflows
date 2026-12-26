use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!("pipeflows knows no commands yet");
    ExitCode::from(2) // wrong usage, see INTERFACE.md
}
