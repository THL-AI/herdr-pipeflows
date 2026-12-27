//! A Mac does not fall asleep by itself while there is work. Closing the lid still does it.

use crate::command::spawn;
use std::process::{Child, Command, Stdio};

/// Holds the `caffeinate` of macOS while the Mac has to stay awake.
#[derive(Default)]
pub struct Awake(Option<Child>);

impl Awake {
    pub fn keep(&mut self, is_busy: bool) {
        let runs = |c: &mut Child| c.try_wait().is_ok_and(|end| end.is_none());
        if is_busy && !self.0.as_mut().is_some_and(runs) {
            // With -w it ends with this service, however that ends.
            let service = std::process::id().to_string();
            let mut command = Command::new("caffeinate");
            command.args(["-i", "-w", &service]).stdin(Stdio::null());
            let child = spawn(&mut command);
            self.0 = child.map_err(|e| eprintln!("caffeinate: {e}")).ok();
        } else if !is_busy && let Some(mut child) = self.0.take() {
            // Both fail only when it is gone already.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
