# The format of pipeline files

This is format **1**. It is frozen: a file that is valid today stays valid and keeps its meaning, whatever program reads it. This page says only what is allowed and what it means, not how to write a good pipeline.

`format/valid/` holds a small project whose files together use every field. `format/refused.json` holds files that must be refused, each with the reason. Every program that reads the format must agree with both; [the exam](exam) tries that.

## What may change

| Change | Allowed in format 1 |
|---|---|
| A new field or a new kind that may be left out | Yes. An older program refuses the file as "unknown fields" and does not guess |
| A rule becomes looser | Yes |
| A rule becomes stricter, a field goes away, or something gets another meaning | No. That is format 2 |

A file of a later format says `"format": 2`. A program that does not know that number refuses the file and says so. Without the field it is format 1, so nobody has to write it. Texts for people (cards, prompts, messages of the check, the drawing) are not a part of the format.

## Files

- A pipeline is `<repo>/.pipeflows/<name>.json`, or `~/.local/share/pipeflows/private/<project>/<name>.json`, where a file `.repo` holds the path of the repo as a JSON text.
- `timers.json` in the same folder is the list of the timers, so no pipeline is called `timers`.
- The files are JSON in UTF-8. The same key twice in one object is a mistake, and so is a field that is not listed here.
- A **name** is 1 to 40 characters: a small letter, then small letters, digits and dashes. A **text** has at least one character that is not a space.

## A pipeline

| Field | Must | Holds | Means |
|---|---|---|---|
| `format` | | number | The format of the file. Without it: 1 |
| `name` | yes | name | The same as the name of the file |
| `about` | yes | text | What it does, in one line |
| `input` | one of the two | text | It takes one thing, called `input`; this says what it is |
| `inputs` | one of the two | object, name → text | It takes these things; each text says what it is |
| `gives` | | list of names | Which results a caller gets back. Without it: that of the last step that was passed |
| `agent` | | command | The agent of all steps that have none of their own. Without it: `claude` |
| `mcp` | | true, false | `false` runs claude without the MCP servers of the user, also in called pipelines. Only when every agent is claude. Without it: `true` |
| `setup` | | object | What the fresh copy of the project needs before the first step, see below |
| `single` | | true, false | `true` lets one job of it run at a time on a computer; the others wait in line. Without it: `false` |
| `hook` | | name | Besides its own name, it also listens to this hook |
| `steps` | yes | list, at least one | The steps, see below |
| `on` | | list, at least one | What happens beside the work, see below |

A command of an agent is a program and its arguments with single spaces between them, of the characters `A-Z a-z 0-9 _ . / + -`, and `: = @` in the arguments. There are no quotes; it is not read by a shell.

`setup` holds one or both:

| Field | Holds | Means |
|---|---|---|
| `copy` | list of paths, with `*` and `?` | Files that git ignores, copied from the folder of the user. A path is inside the project, without `..`, `**` and `.git`. One that is not found, or that git does not ignore, is an error |
| `run` | command | Runs with bash in the copy, after `copy` |

It runs once for each copy. A called pipeline works in the copy of its caller, and its own `setup` runs there too, unless the same one has run already.

## Steps

A step goes on to the one below it, unless it says otherwise. ✓ must be there, ○ may.

| Field | `agent` | `check` | `human` | `route` | `pipeline` |
|---|---|---|---|---|---|
| `id` | ✓ | ✓ | ✓ | ✓ | ✓ |
| `title` | ✓ | ✓ | ✓ | ✓ | ✓ |
| `kind` | ✓ | ✓ | ✓ | ✓ | ✓ |
| `needs` | ✓ | ✓ | ✓ | ✓ | |
| `with` | | | | | ✓ |
| `gives` | ✓ | ✓ | ✓ | ○ | ✓ |
| `do` | ✓ | | | ○ | |
| `run` | | ✓ | | ○ | |
| `ask` | | | ✓ | | |
| `to` | | | | ✓ | |
| `pipeline` | | | | | ✓ |
| `skill` | ○ | | | ○ | |
| `agent` | ○ | | | ○ | |
| `fresh` | ○ | | | | |
| `talk` | ○ | | | | |
| `try` | | | ○ | | |
| `next` | ○ | ○ | ○ | | ○ |
| `else` | ○ | ○ | ○ | | ○ |
| `back` | ○ | ○ | ○ | | ○ |

| Field | Holds | Means |
|---|---|---|
| `id` | name, but not `end` | Unique in the file |
| `title` | text, at most 24 characters | What the panel shows |
| `kind` | one of the five | `agent`: an AI does it. `check`: a command does it. `human`: waits for the user. `route`: chooses a way. `pipeline`: calls another one |
| `needs` | list of names, at least one | Inputs of the pipeline, or what earlier steps give on a way that leads here. If the job came by a way without one of them, it is empty |
| `with` | object, name → name | Each input of the called pipeline, exactly those → what this one has under that name, by the rule of `needs` |
| `gives` | name, not that of an input | The name of its result. Several steps may give the same name; the last one that ran counts |
| `do` | text | What the agent has to do. For a `route`: how to choose |
| `run` | command | Runs with bash. In a `route`: prints the case |
| `ask` | text | The question to the user |
| `to` | object, case → `id` of a later step, or `end`; at least two | The ways. A case is one line without a space at its ends and without `'` |
| `pipeline` | name | A pipeline in the same folder. Calls must not lead in a circle |
| `skill` | name of a skill: `A-Z a-z 0-9 _ . : -` | The agent is told to use it |
| `agent` | command, as above | The agent of this step. Not in a `route` with `run` |
| `fresh` | true, false | `true` begins a new conversation each time. Otherwise a step that runs again goes on in its old one, if the agent can |
| `talk` | true, false | `true`: a conversation with the user, over when they say yes to its result |
| `try` | command | Starts what the user should look at, in the copy of the job |
| `next` | `id` of a later step, or `end` | Where it goes on. A step must have it when the one below it is a way of a `route` or an `else` |
| `else` | `id` of a later step, or `end` | Where it goes on after a failure |
| `back` | object with both `to`, the `id` of an earlier step on a way that leads here, and `max`, 1 to 10 | After a failure it goes back there, with the reason. After more than `max` times the user is asked |

- Every step must be on some way from the first. A step has either `back` or `else`; without both, a failure asks the user what to do. A `route` has either `do` or `run`, or none: then an agent decides.
- A failure is: for an `agent`, that it says so; for a `check`, an exit code that is not 0; for a `human`, a "no"; for a `route`, a command that fails or prints no known case; for a `pipeline`, that it was cancelled, or that a step in it failed or got a "no" and has no way for that.
- A "no" that has neither `back` nor `else` ends the job.
- Going back takes away the results of the steps after the one it goes back to. A "no" of the user goes back too, does not count towards `max`, and starts all the counts anew.
- A `human` step may not ask only about the result of the `talk` step right above it, unless it has `try`: the user has said yes to it already.

## Commands

`run` of a `check` or a `route`, and `run` of `setup`, work in the copy of the project that belongs to the job.

- Each name in `needs` is a variable: `ticket-id` is `$IN_TICKET_ID`. Nothing is ever pasted into the command.
- `PIPEFLOWS_JOB` holds the job, and `pipeflows` is on the `PATH`, so `pipeflows hook NAME --set KEY=TEXT` pulls a hook.
- `TMPDIR` is a folder of the job that goes with it. There is no input to read.
- The result of a `check` is the line `exit code N` and then what it printed. A long text keeps its beginning and its end, with `[...]` between them.
- The case of a `route` with `run` is its last line that is not empty.
- What a command leaves running in its process group is ended with it.

## On

Each entry has `when` and either `run` or `hook`. None of them holds up the work, and one that fails is only reported.

| Field | With `run` | With `hook` | Holds |
|---|---|---|---|
| `when` | ✓ | ✓ | `started`, `waiting`, `back`, `done` or `ended` |
| `title` | ✓ | ○ | text, at most 24 characters |
| `run` | ✓ | | command. Runs with bash in the folder of the user, not in the copy, for at most a minute |
| `needs` | ○ | | list of names: inputs, or what steps give |
| `hook` | | ✓ | name of the hook to pull |
| `with` | | ○ | object, name of a parameter → an input or what a step gives |

| `when` | Comes |
|---|---|
| `started` | when a called pipeline starts |
| `waiting` | when something waits for the user |
| `back` | when something is sent back |
| `done` | when the pipeline is finished, without a "no" or a failure at its end |
| `ended` | when it is over in any way, also when it is cancelled |

`started`, `waiting` and `back` also come for what happens in called pipelines; `done` and `ended` are only about the pipeline itself. `$EVENT_TEXT` says what happened, for `ended` it is `done` or `cancelled`, and `$EVENT_PIPELINE` where.

## Hooks

A hook is a name with parameters, inside one project. Every pipeline listens to the hook with its own name, and to the one in its `hook`. When it is pulled, each listener whose inputs are all given and not empty starts as a job of its own; other parameters are left out. Nothing looks whether the same hook was pulled before.

## Timers

`timers.json` is a list. No two entries are the same.

| Field | Must | Holds | Means |
|---|---|---|---|
| `every` | one of the two | a number from 1 to 9999 and `m` or `h`: `30m` | Pulls the hook again and again |
| `between` | | list of two different times, `HH:MM` as in `at` | Only with `every`: only from the first time on and before the second, on every day. The second may be earlier: then it is over midnight. Without it: at all hours |
| `at` | one of the two | `HH:MM` from 00:00 to 23:59, or a list of them | Pulls it at these times of the day, by the clock of the computer |
| `days` | | list of `mon` `tue` `wed` `thu` `fri` `sat` `sun` | Only with `at`: only on these days. Without it: every day |
| `hook` | yes | name | The hook to pull, so also the name of a pipeline |
| `with` | | object, name → text | Its parameters. A pipeline with `input` starts without them too |

Whether a timer is on is not in the file: each computer keeps that for itself, and a new or changed entry is off. A time that was missed is made up once, but never outside of `between`: then it waits until those hours begin.

A timer starts no second job of a `single` pipeline while one is enough. When a timer is due, and a job that a timer started from the same file with the same inputs still waits in line and has not begun, no other one is made. The time counts as pulled: it is not made up later, and the next one comes as usual. Each pipeline that listens is decided for itself, and other inputs make another job. Only timers skip: `start`, `pipeflows hook` and `on` always make a job.

Such a waiting job runs with the file as it is now, not as it was when the job was made: when the timer is due again, and when the job begins, it is replaced by a new one that keeps its place in the line. A file that is not valid then changes nothing.
