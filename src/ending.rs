//! The end of the program by a signal, with time to clean up.

use std::sync::atomic::{AtomicBool, Ordering};

/// Set by the signals of `end_by_signals`.
pub static ENDING: AtomicBool = AtomicBool::new(false);

/// From now on Ctrl-C and `kill` only set `ENDING`, so that there is time to clean up.
pub fn end_by_signals() {
    extern "C" fn end(_: libc::c_int) {
        ENDING.store(true, Ordering::Relaxed);
    }
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: all that the handler does is to set an atomic.
        unsafe { libc::signal(signal, end as *const () as libc::sighandler_t) };
    }
}
