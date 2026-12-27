// The pipelines panel: what waits for me, what is being done, what happened.
// One mod, several parts: switch | side | top | main | feed in the window (see layout.py), ask | start | timer | report | agents in dialogs.
// Opened without a part, from the palette, it shows the Pipelines view.

import { View, div } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextView } from "gpui-base";
import { theme, props, shared, setShared, openOverlay, closeOverlay, run, exec, home, notify, nextCommand, spaces, panes, knownAgents, layout, window as win } from "herdr";
import { KINDS, plan, canvas, open as openAt } from "./graph.js";
import { at, raw, machineOf, sh, dispatcher, dispatcherOn, far, all as others, host, keep, jobsOf, read, list, tick } from "./far.js";

const UI = "pipelines.ui"; // what is picked and unfolded
// Herdr ends a drawing that takes too long, and each read of a shared value unpacks all of it again. So while one part is drawn,
// what it reads and makes out of that is kept. Outside of a drawing nothing is kept.
let frame = null;
const once = (key, make) => { if (!frame) return make(); if (!frame.has(key)) frame.set(key, make()); return frame.get(key); };
const stored = (key) => once(`shared ${key}`, () => shared(key));
const REAL = "pipelines.real"; // what `dispatcher list` found, kept by the switch
const STATE = "pipelines.state"; // what the dispatcher shows, kept by the switch
const PAST = "pipelines.past"; // the finished jobs of the picked project, also old ones
const REPOS = "pipelines.repos"; // folder -> its repo, or false
const DATA = () => `${home()}/.local/share/agent-pipelines`; // here; other computers are in far.js
const SPIN = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const KIND = { talk: { mark: "◐", word: "Let's talk" }, question: { mark: "?", word: "Question" }, ok: { mark: "●", word: "Your OK" }, stuck: { mark: "↩", word: "Stuck" }, tab: { mark: "◐", word: "In its tab" }, late: { mark: "◷", word: "Take a look" } };

const saved = () => stored(UI) ?? { project: null };
// A picked project that is closed now is not picked any more.
const ui = () => { const s = saved(); return s.project && !projects().some((x) => x.project === s.project) ? { ...s, project: null } : s; };
const change = (fn) => { const s = JSON.parse(JSON.stringify(ui())); fn(s); setShared(UI, s); };
const PART = 10; // so many finished jobs of a picked project at first, and with each "Load more"
const NONE = { time: 0, stopped: false, until: 0, maxParallel: 1, jobs: [], cards: [], feed: [], timetable: [] };
// This computer and the others as one. What a computer showed before it was lost is not shown: it may be long over.
const together = () => {
  const own = stored(STATE) ?? NONE, away = others(), there = away.filter((x) => x.on).map((x) => ({ name: x.name, ...x.state }));
  if (!away.length) return own;
  const every = [{ name: null, ...own }, ...there], join = (key) => every.flatMap((x) => x[key] ?? []);
  return { ...own, jobs: join("jobs"), cards: join("cards").sort((a, b) => a.since - b.since), feed: join("feed").sort((a, b) => b.at - a.at), timetable: join("timetable"),
    stopped: every.every((x) => x.stopped), some: every.filter((x) => x.stopped).map((x) => x.name ? host(x.name) : "this computer"), until: Math.max(...every.map((x) => x.until)), lost: away.filter((x) => !x.on).map((x) => x.name) };
};
const pastOf = (project) => machineOf(project) ? far(machineOf(project))?.past : stored(PAST);
const live = () => once("live", liveNow);
const liveNow = () => {
  const v = together(), project = ui().project, past = pastOf(project);
  if (!past || past.project !== project) return v;
  const here = new Set(v.jobs.map((j) => j.id));
  return { ...v, jobs: [...v.jobs, ...past.jobs.filter((j) => !here.has(j.id))] };
};
// The dispatcher shows what ended in the last day. For a picked project the older ones are read too, again when one more has ended.
let asked = null;
async function older() {
  const { project, limit = PART } = ui();
  if (!project) return;
  const key = JSON.stringify([project, limit, together().jobs.filter((j) => j.project === project && ended(j)).map((j) => j.id)]);
  if (key === asked || key === pastOf(project)?.key) return;
  asked = key;
  const r = await dispatcher(["past", project, String(limit)]).catch(() => null), m = machineOf(project);
  if (asked === key) asked = null;
  if (r?.stdout && !r.code && ui().project === project && (ui().limit ?? PART) === limit) {
    const got = JSON.parse(r.stdout), past = { key, project, ...got, jobs: jobsOf(m, got.jobs) };
    m ? keep(m, { past }) : setShared(PAST, past);
  }
}
const gone = (x) => Boolean(machineOf(x)) && !far(machineOf(x))?.on; // it is on a computer that does not answer now
// What the steps of the open pipeline take, on average or in the open job. Asked again when a job of it has ended or gone on.
// Kept in memory, for all computers alike.
let sums = null, summing = null;
async function sum(g = ui().graph?.at(-1)) {
  if (!g) return;
  const jobs = together().jobs, job = jobs.find((j) => j.id === g.job), what = `${g.file} ${g.job}`;
  // The agents write their price down when they end, a moment after the job.
  const late = sums?.what === what && job && sums.usd === null && Math.floor(Date.now() / 20000);
  const key = JSON.stringify([what, job ? [job.at, job.status, late] : jobs.filter((j) => j.file === g.file && ended(j)).map((j) => j.id)]);
  if (sums?.key === key || summing === key) return;
  summing = key;
  const r = await dispatcher(["numbers", "--json", "--file", g.file, ...(g.job ? ["--job", g.job] : [])]).catch(() => null);
  if (summing === key) summing = null;
  if (r?.stdout && !r.code) { sums = { ...JSON.parse(r.stdout), key, what }; setShared("pipelines.tick", Date.now()); }
}
const money = (x) => x === null ? "" : x < 0.01 ? "<$0.01" : `$${x.toFixed(2)}`;
const alive = (v) => Date.now() / 1000 - v.time < 60;
// The panel changes nothing itself: every click is a command to the dispatcher.
async function tell(...args) {
  const m = args.map(machineOf).find(Boolean), r = await dispatcher(args).catch((e) => ({ code: 1, stderr: String(e), lost: m }));
  if (r.lost) notify({ title: `No answer from ${host(m)}`, body: "It is not sure that this arrived. Look at the job before you do it again.", level: "error" });
  else if (r.code) notify({ title: "That did not work", body: (r.stderr || r.stdout || "").trim().slice(-300), level: "error" });
  return !r.code;
}
const halt = (what) => Promise.all([null, ...others().filter((x) => x.on).map((x) => x.name)].map((m) => dispatcherOn(m, [what]).catch((e) => ({ code: 1, stderr: String(e) }))
  .then((r) => { if (r.code) notify({ title: `That did not work${m ? ` on ${host(m)}` : ""}`, body: (r.stderr || "").trim().slice(-300), level: "error" }); })));
// How many jobs work at once, on each computer that answers. A click shows at once, and its machine confirms it a moment later.
const wanted = new Map(); // machine or null -> { n, until }
const slots = () => [{ name: null, n: (stored(STATE) ?? NONE).maxParallel }, ...others().filter((x) => x.on).map((x) => ({ name: x.name, n: x.state.maxParallel }))].map(({ name, n }) => {
  const w = wanted.get(name);
  if (w && (w.n === n || Date.now() > w.until)) wanted.delete(name);
  return { name, n: wanted.get(name)?.n ?? n };
});
async function atOnce(m, n) {
  if (n < 1 || n > 9) return;
  wanted.set(m, { n, until: Date.now() + 15000 });
  tick();
  const r = await dispatcherOn(m, ["parallel", String(n)]).catch((e) => ({ code: 1, stderr: String(e) }));
  if (!r.code) return;
  wanted.delete(m);
  tick();
  notify({ title: `That did not work${m ? ` on ${host(m)}` : ""}`, body: (r.stderr || "").trim().slice(-300), level: "error" });
}
const ago = (at) => {
  const m = Math.floor((Date.now() / 1000 - at) / 60);
  return m < 1 ? "just now" : m < 60 ? `${m} min` : m < 1440 ? `${Math.floor(m / 60)} h` : `${Math.floor(m / 1440)} d`;
};
const took = (s) => s < 60 ? `${Math.max(5, Math.round(s / 5) * 5)} s` : s < 3600 ? `${Math.round(s / 60)} min` : `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min`;
const clock = (at) => { const d = new Date(at * 1000); return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`; };
const due = (at) => !at || at * 1000 <= Date.now() ? "now" : at * 1000 - Date.now() < 20 * 3600e3 ? clock(at) : new Date(at * 1000).toDateString().slice(0, 10);
// The person's spaces, in their order, on this computer and on others that have a dispatcher. Not the spaces of jobs.
const places = () => spaces().filter((s) => (s.machine === null || far(s.machine)?.on) && !s.id.replace(`${s.machine}/`, "").startsWith("pl-"))
  .map((s) => ({ id: s.id, name: s.name, machine: s.machine, folder: s.folder, terminals: panes().filter((p) => p.terminal && s.tabs.some((x) => x.id === p.tab)).map((p) => p.cwd).filter(Boolean) }));
// The projects that are open: a repo is, while a space shows it. Closed means that nobody wants to work on it.
// Where its terminals are decides. The folder of a space is often only where the person was when they made it, so it counts when no terminal is in a repo.
const reposOf = (m) => (m ? far(m)?.repos : stored(REPOS)) ?? {};
const projects = () => once("projects", openNow);
const openNow = () => {
  const out = [];
  for (const { id, name, machine: m, folder, terminals } of places()) {
    const repos = reposOf(m);
    const inside = [...new Set(terminals.map((f) => repos[f]).filter(Boolean))];
    const here = inside.length ? inside : [repos[folder]].filter(Boolean);
    for (const repo of here) {
      const project = repo.split("/").pop();
      if (!out.some((x) => x.repo === at(m, repo))) out.push({ repo: at(m, repo), space: id, name: here.length > 1 ? project : name, project: at(m, project), machine: m });
    }
  }
  return out;
};
// What can be started: the pipelines of open projects.
const startable = () => { const open = projects(); return catalog().filter((p) => !p.error && open.some((x) => x.repo === p.repo)); };
const catalog = () => once("catalog", () => [...(stored(REAL) ?? []), ...others().filter((x) => x.on).flatMap((x) => x.real ?? [])].map((p) => ({ key: p.file, project: p.project, repo: p.repo, name: p.name, error: p.error, timer: p.timer, when: p.when, steps: p.steps ?? [],
  about: p.about, inputs: p.inputs ?? {}, gives: p.gives ?? [], on: p.on ?? [], hook: p.hook, setup: p.setup, single: p.single, graph: p.graph ?? [], agent: p.agent ?? "claude",
  needs: (p.steps ?? []).map((x) => x.needs.map((n) => p.inputs?.[n] ?? n).join(" and ")) })));
// Colors are handed out in the order projects became known, so neighbours never share one.
const HUES = ["ansi6", "ansi3", "ansi5", "ansi2", "ansi4", "ansi1"];
const hue = (t, project) => {
  const known = [...new Set([...catalog(), ...live().jobs].map((p) => p.project))];
  return t[HUES[Math.max(0, known.indexOf(project)) % HUES.length]];
};
const badge = (t, project) => h_flex().flex_none().gap(6).px(7).py(2).items_center().rounded(6).border_1().border_color(t.input).bg(t.raised)
  .text_size(11).font_medium().text_color(t.foreground)
  .child(div().size(7).rounded(2).flex_none().bg(hue(t, project))).child(raw(project))
  .when(Boolean(machineOf(project)), (el) => el.id(`far-${project}`).tooltip(`On ${host(machineOf(project))}`).child(div().text_color(t.dim).child("↗")));
// The graph that is open: a stack, because one can go into a pipeline that is called. The last one shows.
const top = (s) => s.graph?.at(-1);
const openGraph = (...stack) => change((x) => { x.graph = stack; x.sel = null; });
const backTo = (n) => change((x) => { x.graph = n ? x.graph.slice(0, n) : null; x.sel = null; });
const jobGraph = (v, id) => { const stack = []; for (let j = v.jobs.find((x) => x.id === id); j; j = v.jobs.find((x) => x.id === j.parent)) stack.unshift({ file: j.file, job: j.id }); return stack; };
const only = (s, x) => !s.project || x.project === s.project;
// What is finished in a closed project is hidden until it is open again. Unfinished work always shows.
const ended = (j) => ["done", "cancelled"].includes(j.status);
const relevant = (v) => {
  const open = new Set(projects().map((x) => x.project)), going = new Set(v.jobs.filter((j) => !ended(j)).map((j) => j.id));
  return (x) => open.has(x.project) || going.has(x.job ?? x.id);
};

function button(t, id, text, primary, action) {
  return h_flex().id(id).h(30).px(13).flex_none().items_center().rounded(8).border_1()
    .border_color(primary ? t.solid : t.input).bg(primary ? t.solid : t.raised).text_color(primary ? t.solid_foreground : t.foreground)
    .text_size(12.5).font_medium().cursor_pointer().hover((x) => x.opacity(0.85))
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation()).on_click(action).child(text);
}

const heading = (t, text, count) => h_flex().gap(8).items_center().text_size(12).font_semibold().text_color(t.muted)
  .child(text).when(count !== undefined, (el) => el.child(div().text_color(t.dim).child(String(count))));

// Goes to the tab of an agent. A new one needs a moment to appear.
async function show(terminal) {
  for (let i = 0; i < 50; i++) {
    const p = panes().find((x) => x.terminal === terminal);
    if (p) { await view(false); run("tab.select", { id: p.tab }); run("pane.focus", { pane: p.pane }); return; }
    await new Promise((r) => setTimeout(r, 200));
  }
  notify({ title: "Its tab is closed", level: "warning" });
}
// A card: what it is about and the answers. When an agent waits in its tab, a click goes there.
const ask = (card) => ["talk", "tab"].includes(card.kind) && card.terminal ? show(card.terminal)
  : openOverlay({ mod: "pipelines", props: { part: "ask", job: card.job, card: card.id }, kind: "dialog", modal: true, width: 820 });
async function inTab(command, job) {
  const r = await dispatcher([command, job]).catch((e) => ({ code: 1, stderr: String(e) }));
  if (r.code) { notify({ title: "It did not open", body: (r.stderr || "").trim().slice(-300), level: "error" }); return false; }
  show(machineOf(job) ? `${machineOf(job)}/${r.stdout.trim()}` : r.stdout.trim());
  return true;
}
const tryIt = (card) => inTab("try", card.job);
// Where a step can be seen: the tab of its agent, or for a command that runs now, a tab with its output.
const look = (j, i) => j.terms[i] ? () => show(j.terms[i]) : j.status === "working" && i === j.at ? () => inTab("log", j.id) : null;
const app = async (command, args) => {
  const r = await exec(`${home()}/.local/bin/herdr-app`, ["do", command, JSON.stringify(args)]);
  if (r.code) throw new Error(r.stderr || r.stdout);
  return r.stdout;
};
// The window has two views, terminals and pipelines, in the same frame.
const node = (id, n = layout()) => n?.id === id ? n : (n?.children ?? []).reduce((found, c) => found ?? node(id, c), undefined);
const onDesk = () => node("pl-view")?.active === "pl-desk";
async function view(pipelines) {
  if (!node("pl-view")) run("layout.switch", { name: "pipelines" });
  for (let i = 0; i < 20 && !node("pl-view"); i++) await new Promise((r) => setTimeout(r, 100));
  run("layout.select", { stack: "pl-lists", child: pipelines ? "pl-side" : "sidebar-lists" });
  run("layout.select", { stack: "pl-view", child: pipelines ? "pl-desk" : "work" });
}
// A conversation in a new tab of the project, with the agent that will also run the pipeline.
const pick = (project, repo, space) => openOverlay({ mod: "pipelines", props: { part: "agents", project, repo, space }, kind: "dialog", width: 460 });
async function create({ repo, space, project, change: old }, agent) {
  const command = agent.run.join(" "), with_ = `Every step of this pipeline is run by the agent \`${command}\`: write it as \`agent\` in the file.`;
  const what = old ? `Change the pipeline ${old}. Ask me what should be different.` : with_;
  const task = agent.key === "claude" ? `/new-pipeline ${what}` : `Read ~/.claude/skills/new-pipeline/SKILL.md and do what it says for this project. ${what}`;
  const about = { folder: raw(repo), argv: agent.run, task };
  try { await (space ? app("tab.new", { ...about, space, name: old ? `Change ${old}` : "New pipeline" }) : app("space.new", { ...about, name: raw(project), machine: machineOf(repo) ?? "" })); }
  catch (e) { notify({ title: "The tab did not open", body: String(e), level: "error" }); }
}
const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
// Every pipeline listens to a hook with its own name, and to the one in its file.
const hears = (repo, hook) => catalog().filter((x) => x.repo === repo && !x.error && (x.name === hook || x.hook === hook));
const startsOf = (c) => hears(c.repo, c.hook).map((x) => x.name).join(", ") || `↯ ${c.hook}`;
// What a timer can start: each pipeline, and each hook that several listen to. `now` is the hook that the timer has: a name of
// its own for one pipeline is shown as that pipeline.
const targets = (repo, now) => {
  const all = catalog().filter((x) => x.repo === repo && !x.error), inputs = (hook) => Object.assign({}, ...hears(repo, hook).map((x) => x.inputs));
  const make = (hook, label) => ({ hook, label, file: hears(repo, hook)[0]?.key, names: hears(repo, hook).map((x) => x.name), inputs: inputs(hook) });
  const only = now && !all.some((x) => x.name === now) && hears(repo, now).length === 1;
  const own = all.map((x) => make(only && x.hook === now ? now : x.name, x.name));
  const more = [...new Set(all.map((x) => x.hook).filter((h) => h && hears(repo, h).length > 1)), ...(now ? [now] : [])].filter((h, i, l) => l.indexOf(h) === i && !own.some((x) => x.hook === h));
  return [...own, ...more.map((h) => make(h, `↯ ${h}`))];
};
// The form of a timer: one that is there, by its key, or a new one for { repo, hook }.
const timer = (key, fresh) => openOverlay({ mod: "pipelines", props: { part: "timer", key, ...fresh }, kind: "dialog", width: 620 });
const details = (job) => openOverlay({ mod: "pipelines", props: { part: "details", job: job.id }, kind: "dialog", width: 900 });
const report = (job) => openOverlay({ mod: "pipelines", props: { part: "report", job: job.id }, kind: "dialog", width: 820 });

const openStart = (file) => { openOverlay({ mod: "pipelines", props: { part: "start", file }, kind: "dialog", width: 620 }); };

export default class Pipelines extends View {
  init(_props, cx) {
    const part = props()?.part;
    if (!part) { const me = props()?.overlay; if (me) cx.spawn(async () => { await view(true); closeOverlay(me); }); return; } // not when herdr-app only checks this file
    if (part === "agents") { cx.spawn(async () => { this.agentList = await knownAgents({ on: machineOf(props().repo) }).catch(() => []); setShared("pipelines.looked", Date.now()); }); return; }
    if (part === "switch") {
      cx.spawn(() => exec("python3", [`${DATA()}/layout.py`]).catch(() => null)); // follows Herdr's own layout
      this.open = {};
      this.look(cx); this.where(cx); this.state(cx); this.away(cx);
      cx.timer.every(300, () => {
        const all = spaces(), space = all.find((x) => x.active), tab = space?.tabs.find((x) => x.active)?.id, was = this.was;
        if (!tab) return;
        this.was = { space: space.id, tab };
        if (!was || tab === was.tab) return;
        // The job that was looked at has ended and its space is gone: back to its project, not to whatever is next in the list.
        const job = !all.some((x) => x.id === was.space) && live().jobs.find((x) => x.space === was.space && !x.parent);
        const home = job && projects().find((x) => x.project === job.project);
        if (home && home.space !== space.id) { this.sent = home.space; run("space.select", { id: home.space }); return; }
        if (this.sent === space.id) { this.sent = null; return; }
        // Whoever goes to a tab, by a key or a notification, wants to see it.
        if (all.some((x) => x.tabs.some((y) => y.id === was.tab)) && onDesk()) view(false);
      });
      cx.timer.every(4000, (cx) => { this.where(cx); if (win()?.visible) this.look(cx); });
      let n = 0;
      cx.timer.every(3000, (cx) => { if (win()?.visible || n++ % 5 === 0) this.away(cx); });
      cx.timer.every(1500, (cx) => { if (win()?.visible) this.state(cx); });
      // For keys and the palette: pipelines:next opens the oldest card, pipelines:start the start dialog.
      cx.spawn(async () => {
        for (;;) {
          const c = await nextCommand();
          if (c === "start" && startable().length) openStart();
          if (c === "next" && live().cards[0]) ask(live().cards[0]);
        }
      });
    }
    if (part === "timer") { this.openTimer(cx); return; }
    if (part !== "start" && part !== "ask") return;
    this.input = InputState.new({ value: "" });
    this.input.on("change", (_e, cx) => cx.notify());
    if (part === "ask") return;
    const s = ui(), all = startable();
    this.pipeline = (all.find((p) => p.key === props().file) ?? all.find((p) => p.project === s.project) ?? all[0])?.key;
    this.step = 0; this.fields = {};
    this.input.on("submit", (_e, cx) => cx.spawn(() => this.submit()));
    this.fill();
    this.check(cx);
    cx.timer.after(150, () => this.boxes().at(0)?.[1].focus());
  }

  // What the user has in the folder and the job would not see.
  check(cx) {
    const key = this.pipeline;
    this.unseen = null;
    if (key) cx.spawn(async (cx) => {
      const r = await dispatcher(["unseen", "--file", key]).catch(() => null);
      if (this.pipeline !== key || !r || r.code) return;
      this.unseen = JSON.parse(r.stdout);
      cx.notify();
    });
  }

  // A text box for every input after the first, which has this.input. Never from render(): Herdr allows no new box there.
  fill() {
    const def = startable().find((p) => p.key === this.pipeline);
    for (const name of Object.keys(def?.inputs ?? {}).slice(1)) {
      if (this.fields[name]) continue;
      this.fields[name] = InputState.new({ value: "" });
      this.fields[name].on("submit", (_e, cx) => cx.spawn(() => this.submit()));
    }
  }

  // What the start dialog asks for: every input of the pipeline, or one text when it starts in the middle.
  boxes() {
    const def = startable().find((p) => p.key === this.pipeline);
    if (!def) return [];
    if (this.step) return [[def.needs[this.step], this.input]];
    // An input added to the file while the dialog is open has no box until submit() makes one.
    return Object.entries(def.inputs).map(([name, what], i) => [what, i ? this.fields[name] : this.input, name]).filter(([, box]) => box);
  }

  state(cx) {
    cx.spawn(async () => {
      const r = await exec("cat", [`${DATA()}/state.json`]).catch(() => null);
      if (!r?.stdout) return;
      const next = JSON.parse(r.stdout);
      if (next.time !== stored(STATE)?.time) setShared(STATE, next);
      await older();
      await sum();
    });
  }

  // The other computers. A new card there is told here: whoever sits here does not see the notice over there.
  away(cx) {
    cx.spawn(() => read((c) => notify({ title: `${raw(c.project)}: needs you`, body: c.ask, level: "warning", action: { name: "pipelines.next" } })).then(older).then(sum));
  }

  look(cx) {
    cx.spawn(list);
    cx.spawn(async () => {
      const r = await dispatcherOn(null, ["list"]).catch(() => null);
      if (!r?.stdout) return;
      const found = JSON.parse(r.stdout);
      if (JSON.stringify(found) !== JSON.stringify(stored(REAL) ?? [])) setShared(REAL, found);
    });
  }

  // Which repo each space is in. A worktree counts as its repo. Also while the window is out of sight: the timers go by it.
  where(cx) {
    for (const m of [null, ...others().filter((x) => x.on).map((x) => x.name)]) cx.spawn(async () => {
      const known = reposOf(m), fresh = {}, near = places().filter((x) => x.machine === m);
      for (const f of new Set(near.flatMap((x) => [x.folder, ...x.terminals]).filter(Boolean))) {
        if (known[f] || (known[f] === false && !win()?.visible)) continue; // a folder can become a repo, that is seen when somebody looks
        const r = await exec("git", ["-C", f, "rev-parse", "--path-format=absolute", "--git-common-dir"], { on: m }).catch(() => null);
        const dir = r && !r.code ? r.stdout.trim() : "";
        const repo = dir.endsWith("/.git") ? dir.slice(0, -5) : false;
        if (known[f] !== repo) fresh[f] = repo;
      }
      if (Object.keys(fresh).length) m ? keep(m, { repos: { ...known, ...fresh } }) : setShared(REPOS, { ...known, ...fresh });
      // The dispatcher starts nothing by a timer in a project that is closed. With this window closed the last word holds.
      const open = JSON.stringify(projects().filter((x) => x.machine === m).map((x) => raw(x.repo)));
      if (!spaces().length || open === this.open[m]) return;
      const w = await sh(m, 'printf %s "$1" > "$data/open.tmp" && mv "$data/open.tmp" "$data/open.json"', [open]).catch(() => null);
      if (w && !w.code) this.open[m] = open;
    });
  }

  render(cx) {
    const t = theme(), part = props()?.part;
    if (!part) return div();
    frame = new Map();
    try { return this[part](t, ui(), live(), cx); } finally { frame = null; }
  }

  // ---------------------------------------------------------------- top bar

  // Terminals | Pipelines, in the sidebar. Folded to a rail there is only room for one sign.
  switch(t, _s, v) {
    const here = onDesk(), n = v.cards.length, narrow = (node("sidebar")?.size?.px ?? 268) < 150;
    const count = () => div().px(5).rounded(8).bg(t.blocked).text_color(t.background).text_size(10.5).font_semibold().child(String(n));
    if (narrow) return h_flex().size_full().items_center().justify_center().child(h_flex().id("flip").size(28).items_center().justify_center().rounded(7).cursor_pointer()
      .bg(here ? t.selected : "#00000000").hover((x) => x.bg(t.hover)).text_color(t.muted).tooltip(here ? "Terminals" : "Pipelines").on_click(() => view(!here)).child(n && !here ? count() : here ? "›_" : "◇"));
    const half = (label, on, pipelines) => h_flex().id(`v-${label}`).flex_1().h(26).gap(6).items_center().justify_center().rounded(6).cursor_pointer().text_size(12.5)
      .bg(on ? t.selected : "#00000000").text_color(on ? t.foreground : t.dim).when(!on, (el) => el.hover((x) => x.text_color(t.foreground))).on_click(() => view(pipelines))
      .child(label).when(pipelines && n > 0, (el) => el.child(count()));
    return h_flex().size_full().px(10).items_center().child(h_flex().flex_1().p(2).gap(2).rounded(8).bg(t.hover)
      .child(half("Terminals", !here, false)).child(half("Pipelines", here, true)));
  }

  top(t, s, v) {
    const n = v.cards.length, w = win()?.buttons, on = alive(v);
    const doing = v.jobs.filter((j) => j.status === "working" && !j.parent);
    const text = !on ? "The dispatcher is not running" : v.stopped ? "Everything is stopped"
      : v.lost?.length ? `${v.lost.map((m) => far(m)?.newer ? `${host(m)} has a newer agent-pipelines` : far(m)?.asleep ? `The dispatcher on ${host(m)} is not running` : `No connection to ${host(m)}`).join(", ")}` : v.some?.length ? `Stopped on ${v.some.join(", ")}`
      : v.until > Date.now() / 1000 ? `The subscription limit is reached, continues at ${clock(v.until)}`
      : doing.length ? `Working: ${doing.map((j) => `${j.title} · ${j.note}`).join(", ")}` : "Nobody is working";
    return h_flex().size_full().px(16).gap(14).items_center().text_size(13)
      .child(div().text_color(n ? t.blocked : t.muted).font_medium().child(n ? `${n} waiting for you` : "Nothing waits for you"))
      .child(div().text_color(t.dim).child("·"))
      .child(div().flex_1().min_w(0).truncate().text_color(!on || v.stopped || v.lost?.length ? t.blocked : t.muted).child(text))
      .when(!on, (el) => el.child(button(t, "wake", "Start the dispatcher", true, (_e, cx) => cx.spawn(async () => { await dispatcherOn(null, ["wake"]); }))))
      .child(div().when(!startable().length, (el) => el.opacity(0.4)).child(button(t, "start", "+ Start", false, () => { if (startable().length) openStart(top(s)?.file); })))
      .child(button(t, "stop", v.stopped ? "Continue" : "Stop all", v.stopped, (_e, cx) => cx.spawn(async () => { await halt(v.stopped ? "continue" : "stop"); })))
      .when(Boolean(node("sidebar")?.hidden), (el) => el.child(button(t, "back", "Terminals", false, () => view(false))))
      .when(Boolean(w), (el) => el.child(div().id("close").px(6).text_color(t.dim).cursor_pointer().hover((x) => x.text_color(t.foreground))
        .on_click(() => run("window.close")).child("✕")));
  }

  // ---------------------------------------------------------------- left

  side(t, s, v) {
    if ((node("sidebar")?.size?.px ?? 268) < 150) return div();
    const all = catalog(), open = projects();
    const row = (id, label, on, count, action, add) => h_flex().id(id).h(30).px(10).gap(8).items_center().rounded(7).cursor_pointer()
      .bg(on ? t.selected : "#00000000").hover((x) => x.bg(t.hover)).text_size(13).text_color(on ? t.foreground : t.muted).on_click(action)
      .child(div().flex_1().truncate().child(label))
      .when(count > 0, (el) => el.child(div().px(6).rounded(8).bg(t.blocked).text_color(t.background).text_size(11).font_semibold().child(String(count))))
      .when(Boolean(add), (el) => el.child(h_flex().id(`${id}-add`).size(20).flex_none().items_center().justify_center().rounded(5).text_size(15).text_color(t.dim)
        .hover((x) => x.bg(t.raised).text_color(t.foreground)).on_click((_e, cx) => { cx.stop_propagation(); add(); }).child("+")));
    const waiting = (p) => v.cards.filter((c) => !p || c.project === p).length;
    // The projects scroll, the places below them stay.
    return v_flex().size_full().child(v_flex().id("side-list").flex_1().min_h(0).overflow_y_scrollbar().child(v_flex().p(10).gap(2)
      .child(row("all", "All projects", !s.project && !s.graph, waiting(null), () => change((x) => { x.project = null; x.graph = null; })))
      .children(open.map(({ name, project: p, repo, space, machine }, i) => v_flex().pt(8).gap(4)
        .when(machine !== (open[i - 1]?.machine ?? null), (el) => el.child(div().px(10).pt(4).pb(2).truncate().text_size(11).text_color(t.dim).child(machine ? `↗ ${host(machine)}` : "This computer")))
        // One frame around all that belongs to the project.
        .child(v_flex().p(4).gap(1).rounded(10).border_1().border_color(s.project === p && !s.graph ? t.accent : t.border).bg(t.background)
        .child(row(`p-${repo}`, name, s.project === p && !s.graph, waiting(p), (_e, cx) => { change((x) => { if (x.project !== p) x.limit = PART; x.project = x.project === p && !x.graph ? null : p; x.graph = null; }); cx.spawn(older); }, () => pick(p, repo, space)))
        .children(all.filter((x) => x.repo === repo).map(({ key, name, error, hook }) => {
          const mine = v.jobs.filter((j) => j.file === key && !["done", "cancelled"].includes(j.status));
          const busy = mine.some((j) => j.status === "working");
          const here = top(s)?.file === key;
          return h_flex().id(`pl-${key}`).rounded(6).when(!error, (el) => el.cursor_pointer().hover((x) => x.bg(t.hover)).on_click(() => { const j = mine.at(-1); j ? change((x) => { x.graph = jobGraph(v, j.id); x.sel = null; }) : openGraph({ file: key, job: null }); }))
            .bg(here ? t.selected : "#00000000").h(24).pl(22).pr(12).gap(8).items_center().text_size(12).text_color(t.dim)
            .child(div().size(6).rounded(3).flex_none().bg(busy ? t.working : mine.length ? t.dim : t.border))
            .child(div().flex_1().truncate().text_color(error ? t.blocked : here ? t.foreground : t.dim).child(error ? `${name}: ${error}` : name))
            .when(mine.length > 0, (el) => el.child(String(mine.length)))
            .when(Boolean(hook), (el) => el.child(div().flex_none().text_size(11).child("↯ hook")));
        }))
        // The timers of the project, a part of its own: when they are due, "off", or red when their file has a mistake.
        .children([(v.timetable ?? []).filter((c) => c.repo === repo)].filter((all_) => all_.length || targets(repo).length).map((all_) => v_flex().mt(4).pt(5).gap(2).border_t_1().border_color(t.border)
          .child(h_flex().h(22).pl(10).pr(10).items_center().text_size(11).font_semibold().text_color(t.muted).child(div().flex_1().child("◷  Timers"))
            .when(targets(repo).length > 0, (el) => el.child(h_flex().id(`tm-new-${repo}`).size(20).items_center().justify_center().rounded(5).text_size(15).text_color(t.dim).cursor_pointer()
              .hover((x) => x.bg(t.hover).text_color(t.foreground)).on_click(() => timer(null, { repo })).child("+"))))
          .when(!all_.length, (el) => el.child(div().pl(10).pb(2).text_size(11.5).text_color(t.dim).child("None yet")))
          .children(all_.map((c) => c.error ? div().px(10).pb(2).text_size(11.5).text_color(t.blocked).child(c.error)
            : h_flex().id(`tm-${c.key}`).pl(10).pr(8).py(4).gap(8).items_center().rounded(6).cursor_pointer().hover((x) => x.bg(t.hover)).on_click(() => timer(c.key))
              .child(v_flex().flex_1().min_w(0).child(div().truncate().text_size(12).text_color(c.on ? t.foreground : t.muted).child(startsOf(c))).child(div().truncate().text_size(11).text_color(t.dim).child(c.when)))
              .child(div().flex_none().px(7).py(1).rounded(8).text_size(11).font_medium().border_1().border_color(c.on && !v.stopped ? t.done : t.border).text_color(c.on && !v.stopped ? t.done : t.dim).child(!c.on ? "off" : v.stopped ? "stopped" : due(c.next))))))))))
      // A computer that is gone keeps its place in the list, so nobody wonders where the projects went.
      .children((v.lost ?? []).map((m) => v_flex().id(`lost-${m}`).px(10).pt(16).gap(3)
        .child(div().truncate().text_size(11).text_color(t.dim).child(`↗ ${host(m)}`))
        .child(div().text_size(12).text_color(t.blocked).child(far(m)?.newer ? "It has a newer agent-pipelines" : far(m)?.asleep ? "Its dispatcher is not running" : "No connection"))
        .child(far(m)?.asleep ? button(t, `wake-${m}`, "Start it", false, (_e, cx) => cx.spawn(async () => { await dispatcherOn(m, ["wake"]); }))
          : div().text_size(11).text_color(t.dim).child(`What runs there goes on. It shows here when ${far(m)?.newer ? "this computer is updated too" : "the connection is back"}.`))))
      .when(!open.length, (el) => el.child(div().p(10).text_size(12).text_color(t.dim).child("Open a project (a git folder) as a space, and it shows here.")))))
      .child(v_flex().flex_none().px(20).pt(6).pb(10).gap(4).text_size(11.5).text_color(t.dim).child("Jobs that work at once")
        .children(slots().map(({ name, n }, _i, all_) => {
          const step = (sign, to) => h_flex().id(`places-${name ?? "here"}-${sign}`).size(20).flex_none().items_center().justify_center().rounded(5).text_size(14)
            .when(to < 1 || to > 9, (el) => el.opacity(0.3)).when(to >= 1 && to <= 9, (el) => el.cursor_pointer().hover((x) => x.bg(t.hover).text_color(t.foreground)).on_click((_e, cx) => cx.spawn(async () => { await atOnce(name, to); }))).child(sign);
          return h_flex().h(22).gap(4).items_center().child(div().flex_1().min_w(0).truncate().child(all_.length < 2 ? "" : name ? `↗ ${host(name)}` : "This computer"))
            .child(step("−", n - 1)).child(div().w(14).flex_none().text_center().text_color(t.foreground).child(String(n))).child(step("+", n + 1));
        })).child("Waiting for you takes no place"));
  }

  // ---------------------------------------------------------------- middle

  main(t, s, v) {
    if (s.graph) return this.graph(t, s, v);
    this.view = null;
    const cards = v.cards.filter((c) => only(s, c)), order = { working: 0, stopped: 0, waiting: 1, queued: 2, done: 3, cancelled: 4 };
    const all = v.jobs.filter((j) => !j.parent && only(s, j)).filter(relevant(v)).sort((a, b) => order[a.status] - order[b.status]);
    // One project: what goes on, and the last finished ones, however old. All projects: what ended in the last day.
    const last = all.filter(ended).sort((a, b) => b.since - b.total - a.since + a.total), limit = s.limit ?? PART;
    const busy = all.filter((j) => !ended(j)), past = s.project ? last.slice(0, limit) : last;
    const more = s.project && (last.length > limit || (pastOf(s.project)?.project === s.project && pastOf(s.project).more));
    return v_flex().id("main").size_full().overflow_y_scrollbar().child(v_flex().p(20).gap(12)
      .child(heading(t, "Needs you", cards.length || undefined))
      .child(cards.length
        ? h_flex().flex_wrap().items_start().gap(12).children(cards.map((c) => this.card(t, c)))
        : div().text_size(13).text_color(t.dim).child("Nothing."))
      .child(div().h(8))
      .child(heading(t, "Jobs", busy.length || undefined))
      .when(!busy.length, (el) => el.child(div().text_size(13).text_color(t.dim).child(past.length ? "Nobody is working." : startable().length ? "None yet. + Start begins one." : projects().length ? "Make a pipeline first: the + beside a project, on the left." : "Open a project as a space to work on it.")))
      .child(h_flex().flex_wrap().items_start().gap(12).children(busy.map((j) => this.job(t, s, j, v))))
      // What is over matters only when somebody looks into something, so it is folded until a click.
      .when(past.length > 0, (el) => el.child(div().h(8))
        .child(h_flex().id("past").gap(8).items_center().cursor_pointer().hover((x) => x.opacity(0.75)).on_click(() => change((x) => { x.past = !x.past; }))
          .child(heading(t, "Finished", past.length)).child(div().text_size(12).text_color(t.dim).child(s.past ? "▾" : "▸")))
        .when(Boolean(s.past), (x) => x.child(v_flex().rounded(10).border_1().border_color(t.border).bg(t.surface).overflow_hidden().children(past.map((j, i) => this.past(t, s, j, i))))))
      .when(Boolean(more && s.past), (el) => el.child(h_flex().justify_center().child(button(t, "more", "Load more", false, (_e, cx) => { change((x) => { x.limit = limit + PART; }); cx.spawn(older); })))));
  }

  card(t, c) {
    const k = KIND[c.kind];
    return v_flex().id(`card-${c.job}-${c.id}`).w(272).h(132).p(14).gap(6).rounded(10).border_1().border_color(t.blocked).bg(t.raised)
      .cursor_pointer().hover((x) => x.bg(t.hover)).on_click((_e, cx) => cx.spawn(async () => { await ask(c); }))
      .child(h_flex().gap(8).items_center().text_size(11.5)
        .child(div().text_color(t.blocked).font_semibold().child(`${k.mark}  ${k.word}`)).child(div().flex_1())
        .child(div().text_color(t.dim).child(ago(c.since))))
      .child(div().flex_1().overflow_hidden().text_size(13.5).font_medium().text_color(t.foreground).child(c.ask))
      .child(h_flex().gap(8).items_center().child(badge(t, c.project))
        .child(div().flex_1().min_w(0).truncate().text_size(11.5).text_color(t.muted).child(c.title)));
  }

  // The steps of a job in a row. What a route has not decided yet is one place with the names of what may come.
  // `leave`: what to do before a click goes to another place.
  track(t, j, leave) {
    const color = { working: t.working, waiting: t.blocked, stopped: t.blocked, queued: t.dim, done: t.done, cancelled: t.dim }[j.status], last = j.line.length - 1;
    const step = (i, n) => {
      const open = typeof i === "string", s = open ? null : j.graph[i], state = open ? "" : j.states[i], here = i === j.at;
      const past = state === "done" || state === "failed", next = j.states[j.line[n + 1]], call = s?.kind === "pipeline";
      const dot = h_flex().h(18).min_w(18).px(call || open ? 5 : 0).flex_none().rounded(call || open ? 5 : 9).items_center().justify_center().gap(3).text_size(11).font_semibold().when(call || open, (x) => x.child("ƒ"));
      const mark = state === "done" ? dot.bg(t.done).text_color(t.background).child("✓")
        : state === "failed" || state === "back" ? dot.border_1().border_color(t.blocked).text_color(t.blocked).child("↩")
        : !here ? dot.border_1().border_color(t.input).text_color(t.dim).when(state === "skipped", (x) => x.child("–"))
        : j.status === "working" ? dot.border_1().border_color(color).text_color(color).child(div().frames(SPIN, 90).child(SPIN[0]))
        : j.status === "waiting" ? dot.bg(color).text_color(t.background).child("!")
        : dot.border_1().border_color(color).text_color(color).child(j.status === "stopped" ? "■" : j.status === "cancelled" ? "✕" : "·");
      const line = (show, done) => div().flex_1().h(2).rounded(1).bg(!show ? "#00000000" : done ? t.done : t.border);
      const tab = open ? null : look(j, i), way = s?.kind === "route" && j.passed[s.id];
      return v_flex().id(`step-${j.id}-${n}`).flex_1().min_w(0).gap(5).items_center()
        // A step with an agent in a tab: a click goes there.
        .when(Boolean(tab), (el) => el.hover((x) => x.opacity(0.75)).on_click((_e, cx) => { cx.stop_propagation(); leave(); tab(); }))
        .child(h_flex().w_full().gap(4).items_center().child(line(n > 0, (past || here) && j.states[j.line[n - 1]] !== "skipped")).child(mark).child(line(n < last, past && Boolean(next))))
        .child(div().w_full().px(4).text_center().text_size(11.5).text_color(here ? t.foreground : t.dim).child(open ? i : way ? `${s.title} → ${way}` : j.steps[i]))
        .when(!open && j.spent[i] > 0, (el) => el.child(div().text_size(10.5).text_color(t.dim).child(took(j.spent[i]))));
    };
    const b = j.loop, from = j.line.indexOf(b?.from), to = j.line.indexOf(b?.to), part = (n) => div().flex_grow(n).flex_basis(0);
    return v_flex().child(h_flex().items_start().children(j.line.map(step)))
      // A step that was sent back: a loop under the steps it went over, with how often and why. A click shows the whole report.
      .when(Boolean(b) && from >= 0 && to >= 0, (el) => el
        .child(h_flex().mt(4).child(part(to + 0.5))
          .child(part(from - to).h(9).border_color(b.times > 1 ? t.blocked : t.dim).border_l_1().border_b_1().border_r_1().rounded_b(7))
          .child(part(last - from + 0.5)))
        .child(h_flex().mt(5).child(part(to + 0.5))
          .child(h_flex().id(`loop-${j.id}`).flex_grow(last - to + 0.5).flex_basis(0).min_w(0).text_size(12).text_color(b.times > 1 ? t.blocked : t.muted)
            .cursor_pointer().hover((x) => x.text_color(t.foreground)).on_click((_e, cx) => { cx.stop_propagation(); report(j); })
            .child(div().truncate().child(`↩ ${b.times}×  ${b.why}`)))));
  }

  // The pipelines that a job called: the one at work always, the others when the job is unfolded.
  called(t, j, v, open, leave) {
    return j.line.map((i) => j.graph[i]).filter((s) => s?.kind === "pipeline").map((s) => v.jobs.find((x) => x.id === j.children[s.id])).filter((c) => c && (open || c.id === j.child))
      .map((c) => v_flex().px(8).py(9).gap(8).rounded(9).bg(t.background).border_1().border_color(t.border)
        .child(h_flex().px(6).gap(8).text_size(11.5).child(div().text_color(t.muted).font_semibold().child(`ƒ ${c.pipeline}`)).child(div().text_color(t.dim).child(took(c.total))))
        .child(this.track(t, c, leave)).children(this.called(t, c, v, open, leave)));
  }

  // The innermost pipeline at work: its step and its plan are the ones to show.
  deepest(j, v) { let deep = j; while (deep.child) deep = v.jobs.find((x) => x.id === deep.child) ?? { ...deep, child: null }; return deep; }

  // A job that is not over, like an instrument in a cockpit: only what goes on now. A click shows the rest.
  job(t, s, j, v) {
    // A color in words only when it is my turn. That it works is seen by the turning circle.
    const loud = j.status === "waiting" || j.status === "stopped", deep = this.deepest(j, v), works = j.status === "working";
    return v_flex().id(`job-${j.id}`).w(272).h(142).p(14).gap(6).rounded(10).border_1().border_color(loud ? t.blocked : t.border).bg(t.surface)
      .cursor_pointer().hover((x) => x.bg(t.hover)).on_click(() => details(j))
      .child(h_flex().gap(8).items_center().text_size(11.5).text_color(t.dim)
        .when(!s.project, (x) => x.child(badge(t, j.project))).child(div().flex_1().min_w(0).truncate().child(j.pipeline))
        .when(Boolean(j.loop), (x) => x.child(div().flex_none().text_color(j.loop.times > 1 ? t.blocked : t.dim).child(`↩ ${j.loop.times}×`)))
        .child(div().flex_none().child(took(j.total))))
      .child(div().flex_none().truncate().text_size(12.5).text_color(t.muted).child(j.title))
      .child(h_flex().flex_1().min_h(24).gap(8).items_center().text_size(15).font_medium()
        .child(works ? div().flex_none().text_color(t.working).child(div().frames(SPIN, 90).child(SPIN[0])) : div().flex_none().text_color(loud ? t.blocked : t.dim).child(loud ? "!" : "·"))
        .child(div().flex_1().min_w(0).truncate().text_color(works || loud ? t.foreground : t.muted).child(deep.steps[deep.at] ?? "")))
      .child(div().flex_none().truncate().text_size(11.5).text_color(loud ? t.blocked : t.dim).child(j.note || " "))
      .child(h_flex().flex_none().gap(3).children(j.line.map((i) => div().flex_1().h(3).rounded(1)
        .bg(i === j.at ? (loud ? t.blocked : works ? t.working : t.dim) : j.states[i] === "done" ? t.done : t.border))));
  }

  // A job that is over is a line.
  past(t, s, j, n) {
    return h_flex().id(`job-${j.id}`).px(14).py(7).gap(8).items_center().text_size(12.5).when(n > 0, (x) => x.border_t_1().border_color(t.border))
      .cursor_pointer().hover((x) => x.bg(t.hover)).on_click(() => details(j))
      .child(div().w(12).flex_none().text_color(j.status === "done" ? t.done : t.dim).child(j.status === "done" ? "✓" : "✕"))
      .child(div().w(90).flex_none().truncate().text_color(t.dim).child(j.pipeline))
      .when(!s.project, (x) => x.child(badge(t, j.project)))
      .child(div().flex_1().min_w(0).truncate().text_color(t.muted).child(j.title))
      .when(j.note !== "finished", (x) => x.child(div().flex_none().max_w(260).truncate().text_size(12).text_color(t.dim).child(j.note)))
      .when(Boolean(j.loop), (x) => x.child(div().flex_none().text_size(12).text_color(t.dim).child(`↩ ${j.loop.times}×`)))
      .child(div().flex_none().text_size(12).text_color(t.dim).child(took(j.total)))
      .child(div().w(64).flex_none().text_right().text_size(12).text_color(t.dim).child(ago(j.since)));
  }

  // All of one job, in a dialog: its steps, what they gave, and the plan of the agent at work.
  details(t, _s, v) {
    const p = props(), j = v.jobs.find((x) => x.id === p.job), shut = () => closeOverlay(p.overlay);
    if (!j) return h_flex().w_full().p(20).gap(12).items_center().bg(t.popover).text_color(t.muted).child(div().flex_1().child("This job is not in the list any more.")).child(button(t, "x", "Close", false, shut));
    const over = ended(j), loud = j.status === "waiting" || j.status === "stopped", deep = this.deepest(j, v), tab = look(deep, deep.at);
    const card = v.cards.find((c) => c.job === j.id || c.job === deep.id);
    const time = `${took(j.total)}${j.waited >= 60 ? `, ${took(j.waited)} of it with you` : ""}`;
    return v_flex().w_full().p(20).gap(14).bg(t.popover)
      .child(h_flex().gap(8).items_center()
        .child(badge(t, j.project)).child(div().flex_1().min_w(0).truncate().text_size(15).font_semibold().text_color(t.foreground).child(j.title))
        .child(div().flex_none().text_size(12).text_color(t.dim).child(`${j.pipeline} · ${time}`)))
      .when(Boolean(j.note), (el) => el.child(div().text_size(12.5).text_color(loud ? t.blocked : t.muted).child(j.note)))
      .child(v_flex().id("all").max_h(560).overflow_y_scrollbar().gap(14)
        .child(this.track(t, j, shut)).children(this.called(t, j, v, true, shut))
        .when(j.results.length > 0, (el) => el.child(v_flex().pt(12).gap(6).border_t_1().border_color(t.border).text_size(12.5).children(j.results.map((r) => h_flex().gap(9).pl(4)
          .child(div().w(12).flex_none().text_color(r.outcome === "failed" ? t.working : t.dim).child(r.outcome === "failed" ? "↩" : r.outcome === "done" ? "✓" : "·"))
          .child(div().w(110).flex_none().truncate().text_color(t.dim).child(r.step))
          .child(div().flex_1().min_w(0).text_color(t.muted).child(r.text))))))
        .when(deep.plan.length > 0, (el) => el.child(v_flex().p(12).gap(6).rounded(8).bg(t.background).text_size(12.5).children(deep.plan.map(([state, text]) => h_flex().gap(9)
          .child(div().w(12).flex_none().text_color(state === "x" ? t.done : state === ">" ? t.working : t.dim)
            .when(state === ">" && deep.status === "working", (y) => y.frames(SPIN, 90)).child(state === "x" ? "✓" : state === ">" ? SPIN[0] : "○"))
          .child(div().flex_1().min_w(0).text_color(state === ">" ? t.foreground : t.muted).child(text)))))))
      .child(h_flex().gap(8).items_center()
        .when(!over, (el) => el.child(button(t, "c", this.sure ? "Really cancel this job?" : "Cancel the job", false, (_e, cx) => { if (!this.sure) { this.sure = true; cx.notify(); return; } this.sure = false; cx.spawn(async () => { if (await tell("cancel", j.id)) shut(); }); })))
        .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(t.dim).child(j.files ?? ""))
        .when(Boolean(tab), (el) => el.child(button(t, "w", deep.terms[deep.at] ? "Open its tab" : "Show its output", false, () => { shut(); tab(); })))
        .child(button(t, "g", "Graph", false, () => { change((x) => { x.graph = jobGraph(v, j.id); x.sel = null; }); shut(); }))
        .when(Boolean(card), (el) => el.child(button(t, "a", "Answer", true, (_e, cx) => { shut(); cx.spawn(async () => { await ask(card); }); })))
        .child(button(t, "x", "Close", !card, shut)));
  }

  shown(s, v) {
    const g = top(s), job = v.jobs.find((x) => x.id === g.job) ?? null, def = catalog().find((x) => x.key === g.file);
    return { job, def: def && !def.error ? def : null };
  }

  // Into a pipeline that is called: the run of it if there is one, else the file.
  into(v, job, id, from, target) {
    const child = job && v.jobs.find((x) => x.id === job.children[id]);
    change((x) => { x.graph.push({ file: from.replace(/[^/]+$/, `${target}.json`), job: child?.id ?? null }); x.sel = null; });
  }

  graph(t, s, v) {
    const { job, def } = this.shown(s, v), g = top(s), name = (x) => x.file.split("/").pop().replace(".json", "");
    const crumb = (id, text, action, last) => div().id(id).px(7).py(3).rounded(6).text_color(last ? t.foreground : t.muted).when(last, (x) => x.font_semibold()).cursor_pointer().hover((x) => x.bg(t.hover)).on_click(action).child(text);
    const bar = h_flex().absolute().left(14).top(12).gap(8).text_size(12.5)
      .child(h_flex().px(5).h(30).gap(2).rounded(8).border_1().border_color(t.border).bg(t.surface).child(crumb("c-home", "← Jobs", () => backTo(0)))
        .children(s.graph.flatMap((x, i) => [div().text_color(t.dim).child(i ? "›" : "/"), crumb(`c-${i}`, i ? `ƒ ${name(x)}` : name(x), () => backTo(i + 1), i === s.graph.length - 1)])));
    const file = def ?? (job && { graph: job.graph, inputs: {}, gives: [], on: [] });
    if (!file) return div().size_full().relative().bg(t.background).child(div().p(20).pt(60).text_size(13).text_color(t.dim).child(gone(g.file) ? `No connection to ${host(machineOf(g.file))}.` : "This pipeline is gone or its file has a mistake.")).child(bar);
    const key = `${g.file} ${g.job}`, p = plan(file, job);
    if (this.view?.key !== key) this.view = { key, x: 24, y: 72, z: 0.85, size: this.view?.size, fresh: true };
    const view = this.view, at = job && job.at < job.graph.length ? job.graph[job.at].id : null;
    if (view.size && view.fresh) openAt(p, view, at);
    // Other runs of the same pipeline, and the file itself.
    const runs = v.jobs.filter((x) => x.file === g.file).slice(0, 4);
    const chip = (id, text, on, action) => h_flex().id(id).max_w(220).h(30).px(10).items_center().rounded(8).border_1().border_color(on ? t.accent : t.border).bg(on ? t.selected : t.surface).text_color(on ? t.foreground : t.muted).cursor_pointer().hover((x) => x.bg(t.hover)).on_click(action).child(div().truncate().child(text));
    bar.when(Boolean(def), (el) => el.child(chip("r-file", "The pipeline", !job, () => openGraph({ file: g.file, job: null }))))
      .children(runs.map((x) => chip(`r-${x.id}`, x.title, job?.id === x.id, () => change((y) => { y.graph = jobGraph(v, x.id); y.sel = null; }))))
      .child(chip("r-data", "All data", Boolean(s.allData), () => change((x) => { x.allData = !x.allData; })));
    return div().size_full().relative().child(canvas(t, p, view, { job, selected: s.sel, data: Boolean(s.allData), spin: SPIN,
      sub: (n, state) => { const c = job && v.jobs.find((x) => x.id === job.children[n.id]); return c && ["run", "wait", "next"].includes(state) ? `${c.steps[c.at] ?? ""} · ${c.at + 1} of ${c.steps.length}` : "double-click to look inside"; },
      on: { pick: (id) => change((x) => { x.sel = x.sel === id ? null : id; }), into: (id) => this.into(v, job, id, g.file, p.nodes.find((n) => n.id === id).pipeline), moved: (cx) => cx.notify() } })).child(bar);
  }

  // Beside the graph: the node that is picked, or the pipeline as a whole.
  inspect(t, s, v) {
    const { job, def } = this.shown(s, v), g = top(s), p = def || job ? plan(def ?? { graph: job.graph, inputs: {}, on: [] }, job) : null, n = p?.nodes.find((x) => x.id === s.sel);
    const label = (x) => div().text_size(11.5).font_semibold().text_color(t.dim).child(x), words = (x) => div().text_size(12.5).text_color(t.muted).child(x);
    const part = (title, ...rest) => v_flex().p(10).gap(4).rounded(8).border_1().border_color(t.border).bg(t.background).child(label(title)).children(rest.filter(Boolean));
    const pair = (a, b) => h_flex().gap(8).items_start().text_size(12.5).child(div().w(74).flex_none().text_color(t.dim).child(a)).child(div().flex_1().min_w(0).text_color(t.muted).child(b));
    const buttons = (...all) => h_flex().flex_wrap().gap(8).children(all.filter(Boolean));
    const frame = (...rest) => v_flex().id("inspect").size_full().overflow_y_scrollbar().child(v_flex().px(16).pt(20).pb(16).gap(12).children(rest.filter(Boolean)));
    const n20 = sums?.what === `${g.file} ${g.job}` && sums.jobs ? sums : null, of = g.job ? "This job" : n20?.jobs === 1 ? "The last job" : `Average of the last ${n20?.jobs} jobs`;
    if (!n) return frame(
      v_flex().gap(3).child(div().text_size(15).font_semibold().text_color(t.foreground).child(def?.name ?? job?.pipeline ?? "")).child(words(def?.about ?? "")),
      def && part("Takes", ...Object.entries(def.inputs).map(([k, x]) => k === "input" ? words(x) : pair(k, x))),
      def?.gives.length > 0 && part("Gives back", words(def.gives.join(", "))),
      def && [(v.timetable ?? []).filter((c) => c.repo === def.repo && [def.name, def.hook].includes(c.hook))].map((all_) => (def.hook || all_.length > 0) && part("Starts by itself", def.hook && words(`↯ hook ${def.hook}`),
        ...all_.map((c) => div().id(`t-${c.key}`).text_size(12.5).text_color(t.muted).cursor_pointer().hover((x) => x.text_color(t.foreground)).on_click(() => timer(c.key)).child(`◷ ${c.when}${c.on ? "" : " · off"}`))))[0],
      Boolean(def?.single) && part("One at a time", words("Others wait in line until it is over.")),
      Boolean(def?.setup) && part("Its copy of the project gets", def.setup.copy && pair("Files", def.setup.copy.join(", ")), def.setup.run && pair("Command", def.setup.run)),
      def && buttons(button(t, "alone", "Start it", true, () => openStart(def.key)), button(t, "clock", "New timer", false, () => timer(null, { repo: def.repo, hook: def.name })),  button(t, "edit", "Change it", false, (_e, cx) => { const o = projects().find((x) => x.repo === def.repo); cx.spawn(() => create({ repo: def.repo, space: o?.space, project: def.project, change: def.name }, { key: def.agent.split(" ")[0], run: def.agent.split(" ") })); })),
      // Where the time and the money go. The line under a step is its share of the price.
      Boolean(n20) && part(of, words([took(n20.seconds), n20.waited >= 5 && `${took(n20.waited)} of it waiting for you`, money(n20.usd)].filter(Boolean).join(" · ")),
        ...n20.steps.filter((x) => x.ran).map((x) => v_flex().id(`sum-${x.id}`).pt(5).gap(3).cursor_pointer().hover((y) => y.opacity(0.8)).on_click(() => change((y) => { y.sel = x.id; }))
          .child(h_flex().gap(6).items_center().text_size(12).child(div().flex_1().min_w(0).truncate().text_color(t.foreground).child(x.title))
            .when(x.back > 0, (el) => el.child(div().flex_none().text_color(t.working).child(`↩ ${x.back}`)))
            .child(div().w(44).flex_none().text_right().text_color(t.muted).child(took(x.seconds || x.waited)))
            .child(div().w(46).flex_none().text_right().text_color(t.muted).child(money(x.usd))))
          .when(x.share > 0, (el) => el.child(div().h(3).w(Math.max(3, Math.round(x.share * 220))).rounded(2).bg(t.accent)))),
        n20.usd !== null && div().pt(6).text_size(11).text_color(t.dim).child("Price as the agents count it, at API rates. A subscription does not pay it.")),
      words("Click a node to see what it gets and gives."),
      label("Kinds of nodes"),
      ...Object.values(KINDS).map((k) => h_flex().gap(9).text_size(12.5).child(div().w(16).text_center().text_color(k.color).child(k.mark)).child(div().text_color(t.muted).child(k.name))));
    const sum_ = n20?.steps.find((x) => x.id === n.id);
    const k = KINDS[n.kind], i = job ? job.graph.findIndex((x) => x.id === n.id) : -1, step = def?.steps.find((x) => x.id === n.id), state = i >= 0 ? job.states[i] : "";
    const card = state === "wait" && v.cards.find((c) => c.job === job.id), child = job && v.jobs.find((x) => x.id === job.children?.[n.id]), tab = i >= 0 && look(job, i);
    const name = (id) => id === "end" ? "End" : p.nodes.find((x) => x.id === id)?.title ?? id, last = i >= 0 && [...job.results].reverse().find((r) => r.step === n.title);
    const does = step ? { agent: step.do, check: step.run, human: step.ask, route: step.do ?? step.run ?? "Decides which case it is.", pipeline: null }[step.kind] : n.run ?? (n.id === "(start)" && def?.hook ? `By the hook ${def.hook}` : null);
    const doing = { done: "done", run: "at work", wait: "waits for you", failed: "went the other way", back: "sent back", cancelled: "cancelled", next: "is next", skipped: "left out" }[state];
    return frame(
      h_flex().gap(8).items_center().child(div().text_color(k.color).child(k.mark)).child(div().flex_1().min_w(0).text_size(15).font_semibold().text_color(t.foreground).child(n.title))
        .child(div().id("unpick").px(6).text_color(t.muted).cursor_pointer().hover((x) => x.text_color(t.foreground)).on_click(() => change((x) => { x.sel = null; })).child("✕")),
      words([k.name, doing, i >= 0 && job.spent[i] > 0 && took(job.spent[i])].filter(Boolean).join(" · ")),
      Boolean(does) && part(["check", "event"].includes(n.kind) || step?.run ? "Runs" : n.kind === "human" ? "Asks you" : "Does", div().text_size(12.5).text_color(t.muted).child(does)),
      step && !step.run && ["agent", "route"].includes(step.kind) && part("Agent", words(step.agent ?? def.agent)),
      step?.try && part("To try", words(step.try)),
      n.ins.length > 1 && part("Gets", ...n.ins.slice(1).map(words)), n.data.length > 0 && part("Gives", ...n.data.map(words)),
      n.ways?.length + (n.back ? 1 : 0) > 1 && part("Ways out", ...n.ways.map(([, to], x) => pair(n.outs[x], `→ ${name(to)}`)), n.back ? pair(n.outs.at(-1), `↩ ${name(n.back.to)}, at most ${n.back.max}×, then it asks you`) : div()),
      Boolean(sum_?.ran) && part(of, sum_.seconds >= 1 && pair("Works", took(sum_.seconds)), sum_.waited >= 1 && pair("Waits", took(sum_.waited)), sum_.usd !== null && pair("Price", `${money(sum_.usd)}, ${Math.round(sum_.share * 100)}% of all`),
        sum_.written > 0 && pair("Writes", `${(sum_.written / 1000).toFixed(1)}k tokens`), sum_.models.length > 0 && pair("Model", sum_.models.map((x) => x.replace("claude-", "")).join(", ")),
        !g.job && sum_.ran < n20.jobs && pair("Used", `in ${sum_.ran} of ${n20.jobs} jobs`), sum_.back > 0 && pair("Sent back", `${sum_.back}×`), ...sum_.whys.map((x) => div().text_size(12).text_color(t.dim).child(`↩ ${x.why}`))),
      Boolean(last) && part("Last result", words(last.text || last.outcome)),
      buttons(card && button(t, "answer", "Answer", true, (_e, cx) => cx.spawn(async () => { await ask(card); })),
        tab && button(t, "tab", job.terms[i] ? "Open its tab" : "Show its output", false, () => tab()),
        n.kind === "pipeline" && button(t, "into", "Look inside", !card, () => this.into(v, job, n.id, g.file, n.pipeline)),
        n.kind === "pipeline" && !child && button(t, "alone", "Run it alone", false, () => openStart(g.file.replace(/[^/]+$/, `${n.pipeline}.json`)))));
  }

  // ---------------------------------------------------------------- right

  feed(t, s, v) {
    if (s.graph) return this.inspect(t, s, v);
    const color = { good: t.done, back: t.working, you: t.blocked, plain: t.dim };
    return v_flex().size_full().child(div().px(16).pt(20).pb(10).child(heading(t, "Live feed")))
      .child(v_flex().id("feed").flex_1().min_h(0).overflow_y_scrollbar().px(16).pb(16).gap(12)
        .children(v.feed.filter((f) => only(s, f)).filter(relevant(v)).map((f) => h_flex().items_start().gap(9)
          .child(div().size(7).mt(6).rounded(4).flex_none().bg(color[f.level]))
          .child(v_flex().flex_1().min_w(0).gap(1)
            .child(div().text_size(12.5).text_color(t.foreground).child(f.text))
            .child(div().truncate().text_size(11.5).text_color(t.dim).child([clock(f.at), f.title].filter(Boolean).join(" · ")))))));
  }

  // ---------------------------------------------------------------- dialogs

  // The boxes of a timer for the parameters of its hook. Like fill(), never from render().
  params(cx) {
    const f = this.form, asked = targets(f.repo, f.hook).find((x) => x.hook === f.hook)?.inputs ?? {};
    f.with = Object.fromEntries([...new Set([...Object.keys(asked), ...Object.keys(f.old && f.hook === f.old.hook ? f.old.with ?? {} : {})])]
      .map((k) => [k, { what: asked[k] ?? k, box: f.with?.[k]?.box ?? this.box(cx, f.old?.with?.[k] ?? "") }]));
  }

  box(_cx, value) { const x = InputState.new({ value }); x.on("change", (_e, cx) => cx.notify()); return x; }

  openTimer(cx) {
    const p = props(), old = p.key ? live().timetable?.find((x) => x.key === p.key) : null;
    if (p.key && !old) return;
    const [, n, unit] = /^(\d+)([mh])$/.exec(old?.every ?? "30m"), repo = old?.repo ?? p.repo, all = targets(repo);
    this.form = { old, repo, on: old ? old.on : true, daily: Boolean(old?.at), unit, days: old?.days ?? [], hook: old?.hook ?? p.hook ?? all[0]?.hook,
      hours: Boolean(old?.between), from: this.box(cx, old?.between?.[0] ?? "09:00"), to: this.box(cx, old?.between?.[1] ?? "19:00"),
      n: this.box(cx, n), at: this.box(cx, [old?.at ?? "09:00"].flat().join(", ")) };
    this.params(cx);
  }

  // What the form says, as it stands in the file, or null when a box is empty or wrong.
  said() {
    const f = this.form, n = f.n.value().trim(), clocks = (x) => x.value().split(/[\s,;]+/).filter(Boolean).map((y) => y.padStart(5, "0")), at = clocks(f.at);
    const no = (x) => !/^([01]\d|2[0-3]):[0-5]\d$/.test(x), between = [...clocks(f.from), ...clocks(f.to)];
    if (f.daily ? !at.length || at.some(no) : !/^[1-9]\d{0,3}$/.test(n)) return { bad: "time" };
    if (!f.daily && f.hours && (between.length !== 2 || between.some(no) || between[0] === between[1])) return { bad: "hours" };
    const with_ = Object.entries(f.with).map(([k, x]) => [k, x.box.value().trim()]);
    const empty = with_.find(([k, x]) => !x && k !== "input");
    if (empty) return { bad: empty[0] };
    const days = DAYS.filter((d) => f.days.includes(d)), times = [...new Set(at)].sort(), given = with_.filter(([, x]) => x);
    return { timer: { ...(f.daily ? { at: times.length > 1 ? times : times[0], ...(days.length % 7 ? { days } : {}) } : { every: `${n}${f.unit}`, ...(f.hours ? { between } : {}) }), hook: f.hook, ...(given.length ? { with: Object.fromEntries(given) } : {}) } };
  }

  async saveTimer() {
    const f = this.form, said = this.said();
    if (said.bad) { this.missing = said.bad; (said.bad === "hours" ? f.from : said.bad === "time" ? (f.daily ? f.at : f.n) : f.with[said.bad].box).focus(); return; }
    const file = f.old ? f.old.key.slice(0, f.old.key.lastIndexOf("#")) : targets(f.repo, f.hook).find((x) => x.hook === f.hook).file;
    if (await tell("timer-save", "--file", file, ...(f.old ? ["--instead", f.old.key] : []), f.on ? "on" : "off", JSON.stringify(said.timer))) closeOverlay(props().overlay);
  }

  timer(t, _s, v) {
    const p = props(), f = this.form, shut = () => closeOverlay(p.overlay), said = f && this.said();
    if (!f) return h_flex().w_full().p(20).gap(12).items_center().bg(t.popover).text_color(t.muted).child(div().flex_1().child("This timer is gone or was changed.")).child(button(t, "x", "Close", false, shut));
    const c = f.old && v.timetable?.find((x) => x.key === f.old.key), all = targets(f.repo, f.old?.hook);
    const now = all.find((x) => x.hook === f.hook);
    if (!all.length) return v_flex().w_full().p(20).gap(12).bg(t.popover).text_size(13).text_color(t.muted)
      .child("There is no pipeline in this project yet. Make one with the + beside its name.").child(h_flex().justify_end().child(button(t, "x", "Close", false, shut)));
    const set = (fn) => (_e, cx) => { fn(cx); cx.notify(); };
    const chip = (id, text, on, action) => div().id(id).px(11).py(5).rounded(8).border_1().border_color(on ? t.accent : t.input).text_size(12.5)
      .text_color(on ? t.foreground : t.muted).bg(on ? t.selected : t.raised).cursor_pointer().hover((x) => x.bg(t.hover)).on_click(action).child(text);
    const label = (text) => div().pt(8).text_size(11.5).text_color(t.dim).child(text);
    const input = (box, bad) => Input.new(box).h(36).px(10).rounded(9).border_1().border_color(bad ? t.blocked : t.input).bg(t.background).text_size(13).text_color(t.foreground);
    const wrong = (what) => this.missing === what && said.bad === what;
    return v_flex().w_full().p(20).gap(8).bg(t.popover)
      .child(h_flex().gap(8).items_center().child(badge(t, c?.project ?? catalog().find((x) => x.repo === f.repo)?.project ?? "")).child(div().flex_1().text_size(16).font_semibold().text_color(t.foreground).child(f.old ? "Timer" : "New timer"))
        .child(chip("on", "On", f.on, set(() => { f.on = true; }))).child(chip("off", "Off", !f.on, set(() => { f.on = false; }))))
      .child(label("When"))
      .child(h_flex().gap(8).items_center()
        .child(chip("every", "Every so often", !f.daily, set(() => { f.daily = false; }))).child(chip("daily", "At a time of the day", f.daily, set(() => { f.daily = true; }))))
      .when(!f.daily, (el) => el.child(h_flex().gap(8).items_center().text_size(13).text_color(t.muted).child("every").child(div().w(80).child(input(f.n, wrong("time"))))
        .child(chip("m", "minutes", f.unit === "m", set(() => { f.unit = "m"; }))).child(chip("h", "hours", f.unit === "h", set(() => { f.unit = "h"; }))))
        .child(h_flex().h(36).gap(8).items_center().text_size(13).text_color(t.muted)
          .child(chip("always", "All day", !f.hours, set(() => { f.hours = false; }))).child(chip("hours", "Only from … to", f.hours, set(() => { f.hours = true; })))
          .when(f.hours, (row) => row.child(div().w(80).child(input(f.from, wrong("hours")))).child("to").child(div().w(80).child(input(f.to, wrong("hours")))))))
      .when(f.daily, (el) => el.child(input(f.at, wrong("time"))).child(div().text_size(11.5).text_color(t.dim).child("One or several times, such as 09:00, 18:00"))
        .child(h_flex().flex_wrap().gap(6).items_center().children(DAYS.map((d) => chip(`d-${d}`, d[0].toUpperCase() + d.slice(1), f.days.includes(d), set(() => { f.days = f.days.includes(d) ? f.days.filter((x) => x !== d) : [...f.days, d]; }))))
          .child(div().text_size(11.5).text_color(t.dim).child(f.days.length % 7 ? "" : "every day"))))
      .child(label("Starts"))
      .child(h_flex().flex_wrap().gap(8).children(all.map((x) => chip(`hk-${x.label}`, x.label, f.hook === x.hook, set((cx) => { f.hook = x.hook; this.params(cx); })))))
      .when(now?.names.length !== 1, (el) => el.child(div().text_size(12).text_color(now?.names.length ? t.dim : t.blocked).child(now?.names.length ? `All that listen to it: ${now.names.join(", ")}` : "Nothing listens to it")))
      .children(Object.entries(f.with).flatMap(([k, x]) => [label(k === "input" ? `Starts with: ${x.what} (may stay empty)` : `${k}: ${x.what}`), input(x.box, wrong(k))]))
      .when(Boolean(c?.on), (el) => el.child(div().pt(6).text_size(12).text_color(t.dim).child([`next ${due(c.next)}`, c.last && `last ${clock(c.last)}`].filter(Boolean).join(" · "))))
      .child(h_flex().pt(12).gap(8).items_center()
        .when(Boolean(f.old), (el) => el.child(button(t, "del", this.sure ? "Really delete it?" : "Delete", false, (_e, cx) => { if (!this.sure) { this.sure = true; cx.notify(); return; } cx.spawn(async () => { if (await tell("timer-delete", f.old.key)) shut(); }); })))
        .child(div().flex_1().text_size(12).text_color(t.blocked).child(this.missing && said.bad === this.missing ? (said.bad === "hours" ? "Write two times like 09:00" : said.bad === "time" ? (f.daily ? "Write times like 09:00" : "Write a number, from 1") : `Say what ${said.bad} is`) : ""))
        .child(button(t, "x", "Cancel", false, shut))
        .child(button(t, "save", f.on && !f.old?.on && !f.daily && !f.hours ? "Save and begin now" : "Save", true, (_e, cx) => cx.spawn(async () => { await this.saveTimer(); cx.notify(); }))));
  }

  waiting(v) { const p = props(); return v.cards.find((c) => c.job === p.job && c.id === p.card); }

  // Text that may be long, in a box that scrolls. The scroll area needs a definite height around it, so guess one from the text.
  text(t, id, text) {
    const rows = text.split("\n").reduce((n, l) => n + Math.max(1, Math.ceil(l.length / 105)), 0);
    return div().h(Math.min(460, Math.max(64, rows * 23 + 30))).rounded(9).border_1().border_color(t.border).bg(t.background).overflow_hidden()
      .child(div().id(id).size_full().overflow_y_scrollbar()
        .child(div().p(12).text_size(13).text_color(t.muted).child(TextView.markdown(`${id}-text`, text).raw_html(false))));
  }

  report(t, _s, v) {
    const p = props(), j = v.jobs.find((x) => x.id === p.job), b = j?.loop;
    if (!b) return div().w_full().p(20).bg(t.popover).text_color(t.muted).child("Nothing was sent back.");
    return v_flex().w_full().p(20).gap(10).bg(t.popover)
      .child(h_flex().gap(8).items_center().text_size(12).child(badge(t, j.project)).child(div().flex_1().truncate().text_color(t.dim).child(`${j.title} · ${j.steps[b.from]} → ${j.steps[b.to]}, ${b.times}×`))
        .child(button(t, "x", "Close", false, () => closeOverlay(p.overlay))))
      .child(div().text_size(15).font_semibold().text_color(t.foreground).child(b.why))
      .child(this.text(t, "report", b.text ?? b.why));
  }

  ask(t, _s, v) {
    const p = props(), c = this.waiting(v), shut = () => closeOverlay(p.overlay);
    if (!c) return h_flex().w_full().p(20).gap(12).items_center().bg(t.popover).text_color(t.muted).child(div().flex_1().child(gone(p.job) ? `No connection to ${host(machineOf(p.job))}. The question waits there.` : "Answered.")).child(button(t, "x", "Close", false, shut));
    const k = KIND[c.kind], full = Boolean(c.brief) && !c.brief.includes(c.why.trim()), text = this.input.value().trim();
    const answer = async (o) => {
      // An answer without words is not one, and neither is a "no" that does not say why.
      if (!text && (o.choice === "reply" || (o.choice === "no" && o.note))) { this.missing = o.choice === "no" ? "Say in a few words what is wrong" : "Write the answer first"; this.input.focus(); return; }
      if (await tell("answer", c.job, String(c.id), o.choice, text)) shut();
    };
    return v_flex().w_full().p(20).gap(10).bg(t.popover)
      .child(h_flex().items_center().gap(8).text_size(12)
        .child(div().text_color(t.blocked).font_semibold().child(`${k.mark}  ${k.word}`)).child(badge(t, c.project))
        .child(div().flex_1().truncate().text_color(t.dim).child(`${c.title} · ${c.step}`))
        .child(div().id("x").px(6).text_color(t.muted).cursor_pointer().hover((x) => x.text_color(t.foreground)).on_click(shut).child("✕")))
      .child(div().text_size(17).font_semibold().text_color(t.foreground).child(c.ask))
      .child(this.text(t, this.full || !c.brief ? "why" : "brief", this.full || !c.brief ? c.why : c.brief))
      .when(full || Boolean(c.try), (el) => el.child(h_flex().gap(8).items_center()
        .when(Boolean(c.try && c.work), (x) => x.child(button(t, "try", "▶  Try it", false, (_e, cx) => cx.spawn(async () => { if (await tryIt(c)) shut(); }))))
        .when(full, (x) => x.child(button(t, "full", this.full ? "Short" : "Full report", false, (_e, cx) => { this.full = !this.full; cx.notify(); })))))
      .when(Boolean(c.work) && !c.try, (el) => el.child(div().text_size(11.5).text_color(t.dim).child(`To try it: ${c.work}`)))
      .child(Input.new(this.input).h(36).px(10).rounded(9).border_1().border_color(this.missing && !text ? t.blocked : t.input).bg(t.background).text_size(13).text_color(t.foreground))
      .child(h_flex().gap(8).items_center()
        .children(c.options.map((o) => button(t, `o-${o.choice}`, o.label, Boolean(o.primary), (_e, cx) => cx.spawn(async () => { await answer(o); cx.notify(); }))))
        .child(div().flex_1().truncate().text_size(12).text_color(this.missing && !text ? t.blocked : t.dim).child(!text && this.missing ? this.missing : "your words go along with the answer"))
        .when(Boolean(c.terminal), (el) => el.child(button(t, "talk", "Open its tab", false, () => { shut(); show(c.terminal); }))));
  }

  // Which agent makes the pipeline and runs its steps: the ones Herdr knows and finds on this computer.
  agents(t) {
    stored("pipelines.looked");
    const p = props(), list = this.agentList?.filter((a) => a.installed), shut = () => closeOverlay(p.overlay);
    return v_flex().w_full().p(20).gap(8).bg(t.popover)
      .child(h_flex().gap(8).items_center().child(badge(t, p.project)).child(div().text_size(16).font_semibold().text_color(t.foreground).child("New pipeline")))
      .child(div().text_size(12.5).text_color(t.muted).child(!list ? "Looking for agents…" : list.length ? "Which agent runs it? The same one asks you about the steps now." : "Herdr finds no agent on this computer."))
      .children((list ?? []).map((a) => h_flex().id(`a-${a.key}`).h(38).px(12).gap(10).items_center().rounded(8).border_1().border_color(t.input).bg(t.raised)
        .cursor_pointer().hover((x) => x.bg(t.hover)).text_size(13).text_color(t.foreground)
        .on_click((_e, cx) => { shut(); cx.spawn(() => create(p, a)); })
        .child(div().flex_1().child(a.name)).child(div().text_size(11.5).text_color(t.dim).child(a.run.join(" ")))))
      .child(h_flex().pt(6).justify_end().child(button(t, "x", "Close", false, shut)));
  }

  async submit() {
    this.fill();
    const def = catalog().find((p) => p.key === this.pipeline), boxes = this.boxes(), empty = boxes.find(([, box]) => !box.value().trim());
    if (!def || empty) return empty?.[1].focus();
    const args = this.step ? ["--from", def.steps[this.step].id, "--", this.input.value().trim()] : boxes.flatMap(([, box, name]) => ["--set", `${name}=${box.value().trim()}`]);
    if (await tell("start", "--file", def.key, ...args)) closeOverlay(props().overlay);
  }

  warning(t, u) {
    const some = (n, what) => n > 0 && `${n} ${what}${n > 1 ? "s" : ""}`;
    const what = [some(u.commits, "commit") && `${some(u.commits, "commit")} of ${u.branch} that ${u.commits > 1 ? "are" : "is"} not in ${u.base}`, some(u.files, "changed file") && `${some(u.files, "changed file")} not committed`].filter(Boolean).join(", and ");
    return v_flex().mt(10).p(10).gap(3).rounded(8).border_1().border_color(t.working).text_size(12.5)
      .child(div().text_color(t.working).child("The job will not see all of your work"))
      .child(div().text_color(t.muted).child(`Your folder has ${what}. The job starts from ${u.base ?? "your last commit"}${u.base ? " as it is on the remote" : ""}, and what it merges may conflict with yours.`));
  }

  start(t) {
    const all = startable(), def = all.find((p) => p.key === this.pipeline) ?? all[0];
    if (!def) return div().w_full().p(20).bg(t.popover).text_color(t.muted).child("There is no pipeline yet. Make one with the + beside a project, on the left.");
    const chip = (id, text, on, action) => div().id(id).px(11).py(5).rounded(8).border_1().border_color(on ? t.accent : t.input).text_size(12.5)
      .text_color(on ? t.foreground : t.muted).bg(on ? t.selected : t.raised).cursor_pointer().hover((x) => x.bg(t.hover)).on_click(action).child(text);
    const label = (text) => div().pt(8).text_size(11.5).text_color(t.dim).child(text);
    return v_flex().w_full().p(20).gap(8).bg(t.popover)
      .child(div().text_size(16).font_semibold().text_color(t.foreground).child("Start a pipeline"))
      .child(label("Pipeline"))
      .child(h_flex().flex_wrap().gap(8).children(all.map((p) => chip(`pl-${p.key}`, `${raw(p.project)}${machineOf(p.project) ? " ↗" : ""} · ${p.name}`, def === p, (_e, cx) => { this.pipeline = p.key; this.step = 0; this.fill(); this.check(cx); cx.notify(); }))))
      .child(label("Start from"))
      .child(h_flex().flex_wrap().gap(8).children(def.steps.map((n, i) => chip(`st-${i}`, n.title, this.step === i, (_e, cx) => { this.step = i; cx.notify(); }))))
      .children(this.boxes().flatMap(([what, box]) => [label(this.step ? `${def.steps[this.step].title} needs: ${what}` : what),
        Input.new(box).h(36).px(10).rounded(9).border_1().border_color(t.input).bg(t.background).text_size(13).text_color(t.foreground)]))
      .when(Boolean(this.unseen?.commits || this.unseen?.files), (el) => el.child(this.warning(t, this.unseen)))
      .child(h_flex().pt(14).gap(8).justify_end()
        .child(button(t, "no", "Cancel", false, () => closeOverlay(props().overlay)))
        .child(button(t, "go", "Start", true, (_e, cx) => cx.spawn(() => this.submit()))));
  }
}
