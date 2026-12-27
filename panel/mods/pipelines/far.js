// Other computers that Herdr reaches. Each has its own dispatcher, which goes on working when this one sleeps;
// here is only the view of it. Herdr carries the commands there (`on`).
// Ids, files and projects from there get the name of their machine in front, so they never mix with ours and every
// command knows where it belongs. What is read there stays in memory: shared() would write it to the disk of this computer.

import { exec, machines, setShared } from "herdr";

const MARK = "⟫";
export const at = (m, x) => m && x ? `${m}${MARK}${x}` : x;
export const machineOf = (x) => typeof x === "string" && x.includes(MARK) ? x.slice(0, x.indexOf(MARK)) : null;
export const raw = (x) => typeof x === "string" && x.includes(MARK) ? x.slice(x.indexOf(MARK) + 1) : x;

// machine -> { host, state, real, repos, past, there, on, asleep, missed }. `there`: it has a dispatcher. `on`: it answers and its service is alive.
// `asleep`: it answers, but its service does not run. `newer`: this panel cannot read what it shows.
const FAR = new Map();
const HOME = 'data="$HOME/.local/share/agent-pipelines"; ';
export const sh = (m, script, args = [], options = {}) => exec("sh", ["-c", HOME + script, "sh", ...args], { timeout: 15000, ...options, on: m });
export const dispatcherOn = (m, args, options) => sh(m, 'exec "$data/dispatcher" "$@"', args.map(raw), options);
// The machine is the one that the arguments belong to.
export const dispatcher = (args, options) => dispatcherOn(args.map(machineOf).find(Boolean) ?? null, args, options);

export const far = (m) => FAR.get(m);
export const all = () => [...FAR].filter(([, x]) => x.there).map(([name, x]) => ({ name, ...x }));
export const host = (m) => FAR.get(m)?.host ?? m;
export const tick = () => setShared("pipelines.tick", Date.now()); // draws every part again
export const keep = (m, what) => { FAR.set(m, { ...FAR.get(m), ...what }); tick(); };

const mine = (m, s) => {
  const own = (x) => at(m, x), there = (x) => x && `${m}/${x}`; // Herdr's own way to write a terminal or a space of a machine
  return { ...s,
    jobs: s.jobs.map((j) => ({ ...j, id: own(j.id), parent: own(j.parent), child: own(j.child), project: own(j.project), file: own(j.file), space: there(j.space), terms: j.terms.map(there),
      children: Object.fromEntries(Object.entries(j.children).map(([k, x]) => [k, own(x)])) })),
    cards: (s.cards ?? []).map((c) => ({ ...c, job: own(c.job), root: own(c.root), project: own(c.project), terminal: there(c.terminal) })),
    feed: (s.feed ?? []).map((f) => ({ ...f, job: own(f.job), project: own(f.project) })),
    timetable: (s.timetable ?? []).map((x) => ({ ...x, key: own(x.key), project: own(x.project), repo: own(x.repo) })) };
};
export const jobsOf = (m, jobs) => m ? mine(m, { jobs }).jobs : jobs;

// Reads what every machine shows. `fresh` gets the cards that are new since the last look.
// Each machine by itself: one that hangs holds up only its own next look.
const busy = new Set();
let tries = 0;
export async function read(fresh) {
  tries++;
  const names = machines().filter((x) => x.name && x.layout === "ready").map((x) => x.name);
  for (const [m, x] of FAR) if (!names.includes(m) && x.on) keep(m, { on: false, asleep: false });
  await Promise.all(names.filter((m) => !busy.has(m)).map(async (m) => {
    busy.add(m);
    try { await one(m, fresh); } catch { miss(m); } finally { busy.delete(m); }
  }));
}
// One look that fails is a hiccup, the second in a row means that it is gone.
function miss(m) {
  const was = FAR.get(m) ?? { host: m, there: false, on: false }, missed = (was.missed ?? 0) + 1;
  if (was.on && missed > 1) keep(m, { missed, on: false, asleep: false }); else FAR.set(m, { ...was, missed });
}
async function one(m, fresh) {
  const was = FAR.get(m);
  if (was && !was.there && !was.missed && tries % 20) return; // no dispatcher there: look again now and then
  const r = await sh(m, '[ -x "$data/dispatcher" ] || exit 9; cat "$data/state.json" 2>/dev/null || echo "{}"; echo; date +%s; hostname -s', [], { timeout: 8000 });
  if (r.code === 9) { if (!was || was.there || was.missed) keep(m, { host: was?.host ?? m, there: false, on: false, missed: 0 }); return; }
  if (r.code) return miss(m);
  const [name, time, ...text] = r.stdout.trimEnd().split("\n").reverse(), state = JSON.parse(text.reverse().join("\n"));
  if (state.interface > 1) return keep(m, { host: name, there: true, on: false, asleep: false, newer: true, missed: 0 }); // see INTERFACE.md: do not guess
  const on = Boolean(state.jobs) && Number(time) - state.time < 60; // by the clock there
  if (was?.on === on && was.state?.time === state.time) { was.missed = 0; return; }
  const known = was?.state && new Set(was.state.cards.map((c) => `${c.job} ${c.id}`));
  keep(m, { host: name, on, there: true, newer: false, missed: 0, asleep: !on, state: state.jobs ? mine(m, state) : was?.state });
  if (known && on) far(m).state.cards.filter((c) => !known.has(`${c.job} ${c.id}`)).forEach(fresh);
}
export async function list() {
  await Promise.all(all().filter((x) => x.on).map(async ({ name: m, real }) => {
    const r = await sh(m, 'exec "$data/dispatcher" list').catch(() => null);
    if (!r?.stdout || r.code) return;
    const found = JSON.parse(r.stdout).map((p) => ({ ...p, project: at(m, p.project), repo: at(m, p.repo), file: at(m, p.file) }));
    if (JSON.stringify(found) !== JSON.stringify(real ?? [])) keep(m, { real: found });
  }));
}
