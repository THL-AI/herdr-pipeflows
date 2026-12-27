//! What the tabs of a job are called in Herdr. The window finds a tab by its space and its id (see "Around the engine" in INTERFACE.md),
//! and tabs outlive an update of the engine, so these names stay as they are.

use crate::folders;
use crate::job::Job;

/// The tabs that the user opens with `pipeflows log` and `pipeflows try`. No step can be called so.
pub const LOG: &str = "+log";
pub const TRY: &str = "Try";

pub struct Names {
    /// By this Herdr knows the tab. The same one after a crash, so that the program which that left behind is replaced and not doubled.
    pub name: String,
    pub space: String,
    pub id: String,
    /// What the user reads as the name of the space.
    pub title: String,
}

/// The names of the tab that a job has for a step, or for the user: `LOG` or `TRY`.
pub fn names(job: &Job, step: &str) -> Names {
    Names {
        name: hashed(&format!("{}/{step}", job.id)),
        space: space(job),
        id: format!("pl-{}-{step}", job.id),
        title: job.title.chars().take(40).collect(),
    }
}

/// All tabs of a job and of those that it calls are in one space.
pub fn space(job: &Job) -> String {
    format!("pl-{}", job.root)
}

/// Herdr takes 32 characters at most. Each data folder has its own names.
fn hashed(step: &str) -> String {
    let text = format!("{}/{step}", folders::home().display());
    // FNV-1a: short, and the same in every version of this program.
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("pl-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_fits_into_herdr() {
        let name = hashed("a-very-long-job-0123/a-very-long-step");
        assert!(crate::json::fits(&name, "[a-z0-9-]{1,32}"), "{name}");
    }
}
