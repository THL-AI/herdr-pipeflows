//! Clears up after a job that is over: its tabs, its TMPDIR and its copy of the project. Herdr may not answer and a big folder
//! takes its time, so this runs in a thread of its own.

use crate::command::{Broken, LOOK};
use crate::{copy, folders, herdr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use std::{fs, io};

/// `herdr::close` gives up by itself before this.
const CLOSE_MINUTES: f64 = 1.0;

/// How long the TMPDIR may take, as long as git may for the copy.
const DELETE_MINUTES: f64 = 10.0;

/// Returns what the user has to know of what stays. None: it was stopped before it was done, and has to be called again, with all
/// of it: what is gone already does no harm.
pub fn clear(
    id: &str,
    repo: &Path,
    tabs: Vec<String>,
    step_minutes: f64,
    stop: &AtomicBool,
) -> Option<Vec<String>> {
    let mut stays = vec![];
    // First, as the programs in them work in the two folders.
    match wait_for(move || herdr::close(&tabs), CLOSE_MINUTES, stop) {
        Ok(Ok(())) => {}
        Err(Broken::Stopped) => return None,
        failed => {
            let why = match failed {
                Ok(Err(why)) => why.words(),
                _ => herdr::AWAY.into(),
            };
            stays.push(format!("{why}, so tabs of its agents may still be open"));
        }
    }
    let tmp = folders::tmp(id);
    let place = tmp.display().to_string();
    let deleted = wait_for(move || delete(&tmp), DELETE_MINUTES.min(step_minutes), stop);
    match deleted.and_then(|done| Ok(done?)) {
        Ok(()) => {}
        Err(Broken::Stopped) => return None,
        Err(why) => {
            let why = String::from(why);
            stays.push(format!(
                "Its temporary files in {place} could not be deleted. {why}"
            ));
        }
    }
    stays.extend(copy::remove(id, repo, step_minutes, stop)?);
    Some(stays)
}

/// Something that was just ended may have written there in the last moment, so it tries twice.
fn delete(folder: &Path) -> Result<(), String> {
    let delete = || copy::gone(fs::remove_dir_all(folder));
    let again = |_: io::Error| {
        std::thread::sleep(Duration::from_secs(1));
        delete()
    };
    delete().or_else(again).map_err(|e| e.to_string())
}

/// Does what cannot be stopped in one more thread, and waits for it no longer than it may. If the service ends then, that thread ends too.
fn wait_for<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    minutes: f64,
    stop: &AtomicBool,
) -> Result<T, Broken> {
    let (sender, over) = mpsc::channel();
    std::thread::spawn(move || sender.send(work()));
    let began = Instant::now();
    loop {
        match over.recv_timeout(LOOK) {
            Ok(done) => return Ok(done),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Broken::Error("It broke off".into()));
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if stop.load(Ordering::Relaxed) {
            return Err(Broken::Stopped);
        }
        if began.elapsed().as_secs_f64() > minutes * 60.0 {
            return Err(Broken::Late(format!("It took more than {minutes} minutes")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_waits_longer_than_they_may() {
        let sleep = || std::thread::sleep(Duration::from_secs(60));
        let (go, stop) = (AtomicBool::new(false), AtomicBool::new(true));
        let began = Instant::now();
        assert!(matches!(wait_for(|| 1, 1.0, &go), Ok(1)));
        assert!(matches!(wait_for(sleep, 1.0, &stop), Err(Broken::Stopped)));
        assert!(matches!(wait_for(sleep, 0.001, &go), Err(Broken::Late(_))));
        assert!(began.elapsed() < Duration::from_secs(30));
    }
}
