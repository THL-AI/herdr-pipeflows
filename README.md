# Pipeflows

Pipelines of agent steps for Herdr: plain code decides what runs next, an agent only does its step, and you are asked when it matters.

A pipeline is a small file in your project: an agent makes the change, a command checks it, a failure goes back to the agent, and you get a card with a question when it is your turn. Each job works in a copy of the project of its own (a git worktree), so your folder stays as it is and you can go on working there.

It is one binary for Linux and macOS, on x86-64 and ARM, and a port to Rust of a prototype that works.

## Before you install: there is no sandbox

**Agents run in auto mode, under your account, without a sandbox.** Claude Code decides by itself what it may do and mostly does not ask you. Whatever you can read, change, delete or send from this computer, an agent can too: other folders, keys, programs that are signed in such as `gh`, and your MCP servers. The commands in a pipeline file run the same way. The copy of the project keeps the work apart, but it locks nobody in.

- Read a pipeline file of somebody else before you start it, like any script.
- A text by strangers, such as an issue or a mail, can try to mislead an agent that reads it. `"mcp": false` in a pipeline runs Claude without your MCP servers; the rest stays within its reach.
- Agents use up your Claude subscription or cost money at the API.

If that is too much for this computer, install it on another one or in a virtual machine.

## What it needs

- Linux with systemd, or macOS
- [Herdr](https://herdr.dev), whose window you have opened at least once
- [Claude Code](https://code.claude.com/docs), signed in: `claude` in a terminal must greet you without asking for a login. Steps can also run other agents, with their own settings, but only Claude has been tried with real work
- git, bash, and Python 3 for the panel

## Install

This installs the engine with its service, the panel and the skill, from the latest release:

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

## The first evening

One small pipeline for any git project with at least one commit: Claude makes a change, a command looks whether it is committed, and you say yes or no. Nothing is merged or pushed.

In the folder of the project, write the file and let it be checked, which also makes it known to the panel. It prints a drawing of the three steps:

```sh
mkdir -p .pipeflows
cat > .pipeflows/small-change.json << 'END'
{
  "name": "small-change",
  "about": "One small change on a branch of its own",
  "input": "what to change",
  "steps": [
    { "id": "change", "title": "Change", "kind": "agent", "needs": ["input"], "gives": "report",
      "do": "Make this change and nothing else. Commit it on a new branch, as one commit; if your work was sent back, amend that commit. Do not merge or push. Return the name of the branch and what you changed." },
    { "id": "committed", "title": "Is it committed?", "kind": "check", "needs": ["report"], "gives": "commit",
      "run": "git show --stat; git status --short; [ -z \"$(git status --short)\" ] && [ \"$(git for-each-ref --contains HEAD --format='%(refname)')\" = \"refs/heads/$(git branch --show-current)\" ] || { echo 'Not everything is committed on a new branch'; exit 1; }",
      "back": { "to": "change", "max": 2 } },
    { "id": "accept", "title": "Your OK", "kind": "human", "needs": ["report", "commit"], "gives": "decision",
      "ask": "Is the change right? Yes keeps it on its branch; nothing is merged or pushed.", "try": "git show",
      "back": { "to": "change", "max": 3 } }
  ]
}
END
~/.local/share/pipeflows/pipeflows check .pipeflows/small-change.json
```

Then in the window of Herdr:

1. Open the project as a space and click **Pipelines** at the top of the sidebar. The project is on the left with `small-change` below it.
2. Click **+ Start**, choose `small-change` and write something small, such as "Correct the typing mistakes in the README". A job starts from the default branch as it is on the remote (without a remote, from your last commit), so it does not see what you have not pushed.
3. The job shows what goes on now. Click a step to see its agent at work in its tab, where you can also write to it. If Claude asks for something there, such as whether it trusts the folder, a card under **Needs you** leads to it. **Stop all** at the top halts everything.
4. When a card asks whether the change is right, open it. **Try it** shows the change. **Yes** ends the job. **No, send it back** goes to Claude with your words, and you are asked again.

The change is now on a new branch in your repo, and `git branch` shows its name: `git merge NAME` takes it, `git branch -D NAME` throws it away. The copy of the job is gone.

From here on, put the tests of your project in the place of the check, for example `"run": "npm test"`. What git ignores, such as `node_modules`, is not in the copy: [`setup`](FORMAT.md#a-pipeline) brings it. Or let an agent write a pipeline for the way you work: the **+** beside the project asks you a few questions, and so does `/new-pipeline` in Claude Code.

## What is here

- [FORMAT.md](FORMAT.md): what a pipeline file may hold and what it means. `format/` holds examples that every reader must accept or refuse.
- [INTERFACE.md](INTERFACE.md): the command and the files through which the panel, agents and scripts talk with the engine.
- [panel/](panel): the panel, a mod for the window of Herdr, and `layout.py`, which puts a **Terminals | Pipelines** switch into that window. It needs Python 3 and looks for `layout.py` in the data folder.
- [skills/new-pipeline/](skills/new-pipeline/SKILL.md): the skill with which an agent interviews you and writes a pipeline file.
- [exam/](exam): tests from the outside, for any engine: `ENGINE="<command>" exam/run.sh`. They need Python 3.9, git, and neither Herdr nor Claude.

`./check` says whether the repo is sound: format, lints, tests, a build, and the tests of the exam that pass by now, listed in `exam/passing.txt`. It needs Rust with clippy and rustfmt.

A release is made by pushing a tag: `git tag v0.1.0 && git push origin v0.1.0`.

License: [MIT](LICENSE)
