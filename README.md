# Pipeflows

Pipelines of agent steps for Herdr: plain code decides what runs next, an agent only does its step, and you are asked when it matters.

**Nothing to install yet.** A prototype works; this repo is its port to Rust, one binary for Linux and macOS.

- [FORMAT.md](FORMAT.md): what a pipeline file may hold and what it means. `format/` holds examples that every reader must accept or refuse.
- [INTERFACE.md](INTERFACE.md): the command and the files through which the panel, agents and scripts talk with the engine.
- [exam/](exam): tests from the outside, for any engine: `ENGINE="<command>" exam/run.sh`. They need Python 3.9, git, and neither Herdr nor Claude.

`./check` says whether the repo is sound: format, lints, tests, a build, and the tests of the exam that pass by now, listed in `exam/passing.txt`. It needs Rust with clippy and rustfmt.

License: [MIT](LICENSE)
