# The interface of the engine

The engine is a service that runs the jobs, and the command `pipeflows` that talks with it. This page is all that others may rely on: the panel, agents, scripts, an app on a phone, or another engine that takes the place of this one. What a pipeline file means is in [FORMAT.md](FORMAT.md).

This is interface **1**. New commands, options and fields may come, so a reader passes over what it does not know. If something here goes away or gets another meaning, the number goes up. It stands in `state.json` as `interface`; who finds a higher one than they know says so and does not guess. That happens: two computers are not updated at the same moment.

[The exam](exam) tries this page, and how a pipeline runs, on a running engine, only through what is written here: `ENGINE="<command>" exam/run.sh`.

## What belongs to it

Everything is in the folder `~/.local/share/pipeflows`, below called the data folder.

| Path | For others |
|---|---|
| `pipeflows` | The command. Every change goes through it |
| `state.json` | Read it as often as you like; see below. Never write it |
| `open.json` | Written by the window: a list of the folders of the projects that are open. Timers of others are silent. Without the file, all count as open. Write a file beside it and rename it |
| `settings.json` | Written by the user, see [below](#settings). Read when the service starts |
| `private/<project>/` | Pipelines that may not be committed, see FORMAT.md |
| `logs/<job>/` | What steps printed, one file for each run, in their order by name |

All other files there (`jobs/`, `inbox/`, `events.json` and so on) are the engine's own and may look different tomorrow.

On another computer it is the same: run the command there and read the file there, for example over ssh.

### Settings

`settings.json` is an object with any of these. Numbers may have fractions, except `maxParallel`.

| Field | Without it | Means |
|---|---|---|
| `maxParallel` | 1 | How many jobs work at once, 1 to 9. `parallel` writes it too |
| `stepMinutes` | 90 | A command that runs longer is stopped, which is an error. An agent that works longer becomes a card and goes on |
| `silentMinutes` | 20 | An agent that shows nothing new for so long becomes a card and goes on |
| `limitMinutes` | 30 | How long everything waits when the subscription limit is reached |
| `quietSeconds` | 10 | How long an agent may be idle without a result before it is reminded, and then before the user is asked |
| `pollSeconds` | 1 | How often the engine looks at an agent; the exam makes it short |

## Commands

`pipeflows <command>`. Exit code 0: done, or taken and kept, also while the service is down. 1: refused, with the reason for people on stderr. 2: wrong usage. Commands that change something answer before it has happened; `state.json` shows when it has, usually within two seconds.

What is printed is for people and may change, except where this table says what it is.

| Command | Does | Prints |
|---|---|---|
| `serve` | Is the service. Only one runs in a data folder; a second one ends with 1 | |
| `wake` | Starts the service, or starts it again | |
| `start --file F [--from STEP] [--set NAME=TEXT]... [TEXT]` | Begins a job. `TEXT` is the first input. With `--from` it enters at that step, and `TEXT` stands for what the steps before would have given | the id of the job |
| `hook NAME [--repo FOLDER] [--set NAME=TEXT]... [--title T]` | Pulls a hook in the project of the folder, by default the current one. Ends with 1 when pipelines listen to it but none of them can start, and says for each what it needs; the feed tells it too. When nothing listens, that is no failure | |
| `answer JOB CARD CHOICE [NOTE]` | Answers a card | |
| `cancel JOB` | Ends a job, with all that it calls | |
| `stop`, `continue` | Halts all work on this computer, and lets it go on. `continue` also ends the wait for the subscription limit | |
| `parallel N` | How many jobs work at once, 1 to 9 | |
| `try JOB` | Runs the `try` of the step that waits, in a tab | the address of the tab in Herdr |
| `log JOB` | Shows what the last command prints, in a tab | the address of the tab in Herdr |
| `timer ID on\|off` | Turns a timer on or off. `ID` is its `id` or `key` | |
| `timer-save --file F [--instead ID] on\|off JSON` | Writes a timer into the `timers.json` beside the file F, a new one or in place of another | |
| `timer-delete ID` | Takes it out of the file | |
| `check FILE` | Reads a pipeline file or a `timers.json`, and remembers its project when it is valid | the drawing |
| `rehearse ...` | Tries the commands of a pipeline on a copy; alone it says how | |
| `list` | | JSON: list of [pipelines](#pipelines) |
| `past PROJECT N` | | JSON: `jobs`, the last N finished ones of the project with those they called, like in the state; `more`, whether there are older ones |
| `numbers --file F [--last N] [--job JOB] --json` | | JSON: [numbers](#numbers) |
| `unseen --file F` | | JSON: what is in the folder of the user and a new job would not see: `base` (the branch on the remote that it starts from, or null when that is not known), `branch`, `commits`, `files` (two counts) |
| `status`, `timers`, `doctor` | For people. `doctor` ends with 1 when something is wrong | |
| `hand-in JOB TICKET done\|failed\|ask SUMMARY [--case CASE]` | For agents: ends the step, with the result on stdin | |
| `plan JOB TICKET` | For agents: shows a checklist, on stdin | |

Agents of a job may use `hook`, `hand-in`, `plan` and what only reads. The commands that are the user's (`start`, `answer`, `cancel`, `timer`, `timer-save`, `timer-delete`, `stop`, `continue`, `parallel`) are refused in the tab of an agent.

### For an agent

The prompt of a step says the exact command with the job and the ticket; an old ticket is refused. `done`: the result is on stdin; in a `route` with `--case`. `failed`: the step takes its way for that. `ask`: the text is a question, the user gets a card, and their answer comes as the next message.

In the text, a line `--- for the user ---` begins what the user reads on a card, and `--- what this is about ---` what the whole job is about. A line of a checklist is `[ ] item`, `[>] item` (now) or `[x] item` (done), at least two of them.

## The state

`state.json` is replaced as a whole when something has changed, and at least every 20 seconds. When `time` is more than a minute old, the service does not run. All times are seconds since 1970, all spans are seconds.

| Field | Holds |
|---|---|
| `interface` | 1 |
| `time` | When it was written |
| `stopped` | true after `stop` |
| `until` | The subscription limit is reached: nothing starts before this time, or before `continue`, which sets it to 0 |
| `maxParallel` | How many jobs work at once |
| `jobs` | List of jobs, the newest first: all that are not over, and those that ended in the last day |
| `cards` | List of cards, the oldest first: all that waits for the user |
| `feed` | List of what happened, the newest first |
| `timetable` | List of the timers of all known projects |

### A job

A called pipeline is a job of its own, with a `parent`. Lists marked with ⁑ have one entry for each step.

| Field | Holds |
|---|---|
| `id` | Its id |
| `project` | Name of the project |
| `file` | Path of the pipeline file |
| `pipeline` | Name of the pipeline |
| `title` | What it is called |
| `status` | `queued`, `working`, `waiting` (for the user), `stopped` (by the user, all work), `done` or `cancelled`. For a job that has called another one: that of the called one |
| `note` | Text for people: what it does now, or how it ended |
| `since` | When its own status last changed |
| `steps` | ⁑ Titles |
| `at` | Index of the step where it is; the number of steps when it is done |
| `from` | Index of the step where it was started |
| `states` | ⁑ `""` (not yet), `next` (waits for a place), `run`, `wait` (for the user), `done`, `failed` (went on by `else`), `back` (sent back from here, not reached again yet), `skipped` (before the start) or `cancelled` |
| `passed` | Object, id of a step that is over → its way: `""`, `else`, or the case of a route |
| `line` | The job as one row: indexes of the steps it went through and will surely go through; a text stands for what is not decided |
| `graph` | ⁑ [Nodes](#nodes) |
| `tries` | Object, id of a step → how often it has sent back |
| `loop` | The last time something was sent back, or null: `from` and `to` (indexes), `times`, `why` (short), `text` |
| `plan` | The checklist of the agent: list of `[" ", ">" or "x", item]` |
| `files` | Text for people: how much it has changed |
| `parent` | Id of the job that called it, or null |
| `child` | Id of the job that it calls now, or null |
| `children` | Object, id of a step → id of the job it called last |
| `space` | Its space in Herdr |
| `terms` | ⁑ Address of the tab of its agent in Herdr, or null |
| `spent` | ⁑ Seconds, with those waiting for the user |
| `total` | Seconds from its start to its end, or until now. The time in line of a `single` pipeline is not in it: a job that is still in line, or was cancelled there, has 0 |
| `waited` | Of these, waiting for the user |
| `results` | The last 12 runs of steps: `step` (title), `outcome` (`done`, `failed`, `ask`, `error`, `limit`, `stopped`), `text` (short) |

### A card

A job that waits has one card. Answer it with `answer JOB CARD CHOICE`, where `CARD` is its `id`: an answer to an older card is refused.

| Field | Holds |
|---|---|
| `job` | Id of the job |
| `id` | Number of the card in this job |
| `kind` | `ok` (a `human` step asks), `question` (the agent asks), `stuck` (something went wrong), `tab` (the agent needs an answer in its tab), `late` (it takes long), `talk` (a conversation, in its tab) |
| `ask` | The question, one line |
| `brief` | Markdown for somebody who has forgotten the job: what it is about, what was done, what each answer does |
| `why` | The full report |
| `options` | List of answers: `choice`, `label`, and if they are so `primary` (the usual one) and `note` (takes a text) |
| `try` | Only with the kind `ok`: whether there is something to start with `try` |
| `root` | Id of the job that the user started |
| `project`, `title` | Of the job |
| `step` | Title of the step |
| `since` | Since when it waits |
| `terminal` | Address of the tab in Herdr that belongs to it, or null |
| `work` | Path of the copy of the project, or `""` |

`tab` and `late` go away by themselves when the agent goes on. The choices are `yes`, `no`, `reply`, `again`, `change` (below), `go` (let it go on), `on` (go on without it) and `cancel`; a card offers only those that fit.

`change` corrects an input: its text takes the place of the one that the user typed at the start, the step runs again with it, and all later steps get it too. An empty text is refused, and the card stays. Only the card of a failed command (a `check`, or a `route` with `run`) offers it, when the step needs exactly one input of the pipeline and the user started the job, not a caller, a hook or a timer. The `label` names the input, and the `brief` shows its present value, shortened if it is long. The `again` of a failed command takes no `note`.

### The feed

| Field | Holds |
|---|---|
| `at` | When |
| `job` | Id of the job, or null |
| `title`, `project` | What it is about |
| `text` | What happened |
| `level` | `plain`, `good`, `back` (something went wrong or back) or `you` (the user did it, or has to) |

### The timetable

| Field | Holds |
|---|---|
| `key` | Its long id |
| `id` | Its short id |
| `project`, `repo` | Name and folder of the project |
| `when` | Text for people |
| `on` | Whether it is on |
| `last` | When it last pulled, or null |
| `next` | When it pulls next, or null |
| `every`, `between`, `at`, `days`, `hook`, `with` | As in the file |

A `timers.json` with a mistake is one entry with `error` and without what is in the file.

## Pipelines

Each entry of `list` has all fields of the file, and:

| Field | Holds |
|---|---|
| `project` | Name of the project |
| `repo` | Its folder, or null when it is not known |
| `file` | Path of the file |
| `name` | Name of the pipeline |
| `inputs` | Object, name → what it is, also when the file has `input` |
| `graph` | List of nodes |

A file with a mistake has only `project`, `repo`, `file`, `name` and `error`.

### Nodes

| Field | Holds |
|---|---|
| `id`, `title` | Of the step |
| `kind` | That of the step, or `talk` for an agent that talks with the user |
| `at` | `[column, row]` in the drawing |
| `ways` | List of `[word, id of a step or "end"]`: the word is `""`, `else` or a case. The first is the usual one |
| `needs`, `gives` | Of the step; `""` when it gives nothing |
| `back`, `pipeline`, `agent` | Only when the step has them |

## Numbers

What a pipeline takes: the average of its last finished jobs, or one job alone. The price is what Claude Code writes into its conversations (`~/.claude/projects`) and OpenCode into its database.

| Field | Holds |
|---|---|
| `jobs` | How many jobs these are |
| `seconds`, `waited` | From start to end, without the time in line of a `single` pipeline, and of these waiting for the user; null without a job |
| `usd` | Price in dollars, or null when it is not known |
| `priced` | For how many of the jobs a price is known |
| `steps` | List with one entry for each step |

| Field of a step | Holds |
|---|---|
| `id`, `title`, `kind` | Of the step |
| `ran` | In how many of the jobs it ran |
| `seconds`, `waited`, `usd` | As above |
| `share` | Its part of the price, 0 to 1 |
| `written` | Tokens that the agent wrote, or null |
| `models` | List of names |
| `back` | How often it sent back |
| `whys` | The last three times: `why`, `title` of the job, `at` |

## For the commands of a pipeline

What a command in a pipeline finds around it is in [FORMAT.md](FORMAT.md#commands).

## Around the engine

An engine starts agents and shows tabs only through the programs `herdr-core` and `herdr-app`. These variables put others in the place of what it uses; the tests need them:

| Variable | In place of |
|---|---|
| `PIPEFLOWS_HOME` | the data folder |
| `PIPEFLOWS_COMMAND` | the path of the command that agents are told |
| `PIPEFLOWS_HC`, `PIPEFLOWS_APP` | `~/.local/bin/herdr-core` and `herdr-app` |
| `PIPEFLOWS_CLAUDE` | `claude` |
| `PIPEFLOWS_QUIET` | when set, there are no notices on the desktop |

Of `herdr-core` it uses `run --bg --json`, `get --json`, `send`, `read`, `interrupt` and `kill`. A tab gets the labels `herdr.space=<space of the job>` and `herdr.tab=pl-<job>-<step>`, by which the window finds it. When `herdr-core` says `unavailable`, the tabs live on and the engine waits; only `not_found`, or another process in the tab, means that an agent is gone. The window's part, `layout.py`, belongs to the panel and not to the engine.
