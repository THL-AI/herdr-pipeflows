//! What the exam does not try of the service. Each module has one topic, and what several of them use is in `shared`.

mod agents;
mod beside;
mod commands;
mod copy;
#[allow(dead_code)] // the tests of the commands use more of it
#[path = "../help/mod.rs"]
mod help;
mod herdr;
mod shared;
mod way;
