# Pipeflows

Pipelines of agent steps for Herdr: plain code decides what runs next, an agent only does its step, and you are asked when it matters.

One binary for Linux and macOS, on x86-64 and ARM. It is a port to Rust of a prototype that works.

## Install

It needs [Herdr](https://herdr.dev), git, and Python 3 for the panel. This installs the engine with its service (systemd or launchd), the panel and the skill, from the latest release:

```sh
curl -fsSL https://github.com/THL-AI/herdr-pipeflows/releases/latest/download/install.sh | sh
```

While this repo is private, that takes [gh](https://cli.github.com), logged in with an account that may read it:

```sh
gh release download -R THL-AI/herdr-pipeflows -p install.sh -O - | sh
```

The script stays in the data folder, for later:

| `~/.local/share/pipeflows/install.sh` | |
|---|---|
| without anything | Updates all of it. Agents at work go on |
| `--on MACHINE` | Installs or updates it on another computer that Herdr knows (`herdr-core machine ls`), with the binary for that system. The download happens here, so that one needs neither curl nor gh |
| `--remove` | Takes it away again, also with `--on MACHINE`. Your jobs, settings and private pipelines stay in the data folder until you delete it |

The panel is installed where the window of Herdr was opened at least once. `~/.local/share/pipeflows/pipeflows doctor` tries whether all works.

A release is made by pushing a tag: `git tag v0.1.0 && git push origin v0.1.0`.

## What is here

- [FORMAT.md](FORMAT.md): what a pipeline file may hold and what it means. `format/` holds examples that every reader must accept or refuse.
- [INTERFACE.md](INTERFACE.md): the command and the files through which the panel, agents and scripts talk with the engine.
- [panel/](panel): the panel, a mod for the window of Herdr, and `layout.py`, which puts a **Terminals | Pipelines** switch into that window. It needs Python 3 and looks for `layout.py` in the data folder.
- [skills/new-pipeline/](skills/new-pipeline/SKILL.md): the skill with which an agent interviews you and writes a pipeline file.
- [exam/](exam): tests from the outside, for any engine: `ENGINE="<command>" exam/run.sh`. They need Python 3.9, git, and neither Herdr nor Claude.

`./check` says whether the repo is sound: format, lints, tests, a build, and the tests of the exam that pass by now, listed in `exam/passing.txt`. It needs Rust with clippy and rustfmt.

License: [MIT](LICENSE)
