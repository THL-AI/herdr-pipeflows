// Draws a pipeline as a graph: where its nodes go, the wires between them, and a canvas to move about in.
// It knows nothing of the engine: it is given a pipeline, maybe a job of it, and what to do on a click.

import { div, PathBuilder } from "gpui-kit";
import { h_flex } from "gpui-base";

const W = 196, GAP = 76, HEAD = 30, ROW = 20;
const START = "(start)", END = "(end)";
// Headers have white text on their own colors, in every theme.
export const KINDS = {
  event: { mark: "◆", name: "Event", color: "#8d6fb8" }, agent: { mark: "○", name: "Agent", color: "#4d7ea8" }, talk: { mark: "◐", name: "Agent that talks with you", color: "#4d7ea8" },
  check: { mark: "›_", name: "Command, no AI", color: "#5f686f" }, human: { mark: "●", name: "You decide", color: "#c0573d" }, route: { mark: "⇉", name: "Chooses a way", color: "#8b8f5a" },
  pipeline: { mark: "ƒ", name: "Another pipeline", color: "#4660b5" },
};
const DATA = ["#6fa8a0", "#c58fd0", "#d0a65f", "#8fa7e0", "#8fb996", "#d08f8f", "#b9b36a", "#7fbfd0"]; // one for each value, by turns
const WHEN = { started: "A pipeline starts", waiting: "Waits for you", back: "Sent back", done: "It is finished", ended: "It is over" };

// Nodes with their places, and wires as pairs of points. `def` is the file, `job` may be null.
export function plan(def, job) {
  const steps = job?.graph ?? def.graph, inputs = Object.keys(def?.inputs ?? {}), gives = def?.gives ?? [];
  const nodes = [{ id: START, kind: "event", title: def?.hook ? "Hook or + Start" : "Start", at: [0, 0], ins: [], outs: [""], data: inputs, note: def?.hook ? `hook ${def.hook}` : "" }];
  for (const s of steps) {
    nodes.push({ ...s, at: [s.at[0] + 1, s.at[1]], ins: ["", ...s.needs], outs: s.ways.map(([w]) => w || (s.kind === "human" ? "yes" : "done")).map((w) => w === "else" ? (s.kind === "human" ? "no" : s.kind === "pipeline" ? "cancelled" : "failed") : w)
      .concat(s.back ? [s.kind === "human" ? "no" : "failed"] : []), data: s.gives && (s.kind !== "route" || steps.some((x) => x.needs.includes(s.gives))) ? [s.gives] : [] });
  }
  const last = Math.max(...nodes.map((n) => n.at[0])) + 1;
  const ends = nodes.filter((n) => n.ways?.some(([, to]) => to === "end"));
  nodes.push({ id: END, kind: "event", title: "End", at: [last, Math.min(...ends.map((n) => n.at[1]))], ins: ["", ...gives], outs: [], data: [], note: gives.length ? "gives back" : "" });
  const tall = (n) => HEAD + 8 + Math.max(n.ins.length, n.outs.length + n.data.length) * ROW + (n.kind === "pipeline" || n.note ? 22 : 4);
  const rows = Math.max(...nodes.map((n) => n.at[1])) + 1, top = [0];
  for (let r = 0; r < rows; r++) top.push(top[r] + Math.max(0, ...nodes.filter((n) => n.at[1] === r).map(tall)) + 48);
  for (const n of nodes) Object.assign(n, { x: n.at[0] * (W + GAP), y: top[n.at[1]], w: W, h: tall(n) });
  const by = new Map(nodes.map((n) => [n.id, n]));
  const right = (n, i) => [n.x + W, n.y + HEAD + 4 + (i + 0.5) * ROW], left = (n, i) => [n.x, n.y + HEAD + 4 + (i + 0.5) * ROW];
  // A long wire runs straight where no node is in the way: along the row it leaves ("late"), the row it goes to ("early"), or above both.
  const free = (row, a, b) => !nodes.some((n) => n.at[1] === row && n.at[0] > a && n.at[0] < b);
  const bend = (n, m) => m.at[0] - n.at[0] < 2 ? {} : free(n.at[1], n.at[0], m.at[0]) ? { late: true } : free(m.at[1], n.at[0], m.at[0]) ? { early: true } : { over: top[Math.min(n.at[1], m.at[1])] - 18 };
  const wires = [], labels = [], been = (id) => job && (id === START || id in job.passed);
  // The way that was taken is known for each step that is over.
  const wire = (n, i, m, word) => wires.push({ from: right(n, i), to: left(m, 0), kind: "way", took: Boolean(job) && been(n.id) && (n.id === START || job.passed[n.id] === word), ...bend(n, m) });
  wire(by.get(START), 0, by.get(steps[job?.from ?? 0].id));
  for (const s of steps) s.ways.forEach(([word, to], i) => wire(by.get(s.id), i, by.get(to === "end" ? END : to), word));
  const backs = [];
  for (const s of steps.filter((x) => x.back)) {
    const n = by.get(s.id), m = by.get(s.back.to), times = job?.tries?.[s.id] ?? 0, a = m.at[0], b = n.at[0];
    // Below the nodes that it passes, and below the other ways back there.
    const low = 30 + Math.max(...nodes.filter((x) => x.at[0] >= a && x.at[0] <= b && x.at[1] >= Math.min(n.at[1], m.at[1])).map((x) => x.y + x.h), ...backs.filter((x) => x.a <= b && x.b >= a).map((x) => x.low));
    backs.push({ a, b, low });
    wires.push({ from: right(n, s.ways.length), to: left(m, 0), kind: "back", took: times > 0, low });
    labels.push({ x: m.x + 30, y: low - 17, text: `${s.title}: ${n.outs.at(-1)}, back at most ${s.back.max}×${times ? `, ${times} so far` : ""}`, loud: times > 0 });
  }
  const low = Math.max(top[rows] - 14, ...backs.map((x) => x.low + 16));
  const givers = [...nodes].reverse(), names = [...new Set(nodes.flatMap((n) => n.data))], tint = Object.fromEntries(names.map((x, i) => [x, DATA[i % DATA.length]]));
  for (const n of nodes) n.ins.forEach((need, i) => {
    if (!need) return;
    const g = givers.find((x) => x.data.includes(need) && (x.at[0] < n.at[0]));
    if (g) wires.push({ from: right(g, g.outs.length + g.data.indexOf(need)), to: left(n, i), kind: "data", color: tint[need], ends: [g.id, n.id], ...bend(g, n) });
  });
  // Commands beside the work, below everything else.
  (def?.on ?? []).forEach((e, i) => {
    const y = low + 30 + Math.floor(i / 2) * 120, x = (i % 2) * 3 * (W + GAP);
    const a = { id: `(on-${i})`, kind: "event", title: WHEN[e.when], x, y, w: W, ins: [], outs: [""], data: [], note: "runs beside the work" }; a.h = tall(a);
    const b = { id: `(do-${i})`, kind: e.hook ? "event" : "check", title: e.title ?? e.hook, run: e.hook ? `The hook ${e.hook}` : e.run, x: x + W + GAP, y, w: W, ins: ["", ...(e.needs ?? Object.keys(e.with ?? {}))], outs: [], data: [] }; b.h = tall(b);
    nodes.push(a, b); wires.push({ from: right(a, 0), to: left(b, 0), kind: "way" });
  });
  return { nodes, wires, labels, tint, width: Math.max(...nodes.map((n) => n.x + W)), height: Math.max(low, ...nodes.map((n) => n.y + n.h)) };
}

// One path for all wires of a color, so a big graph is still a handful of elements.
function paths(wires, v) {
  const X = (x) => x * v.z + v.x, Y = (y) => y * v.z + v.y, out = {};
  for (const w of wires) {
    const key = w.color ?? `${w.kind}${w.took ? "+" : ""}`, thick = w.kind === "data" ? 1.3 : w.took ? 3.2 : w.kind === "back" ? 1.5 : 2;
    const p = out[key] ??= w.kind === "back" ? PathBuilder.stroke(thick).dash_array([5, 4]) : PathBuilder.stroke(thick);
    const [a, b] = w.from, [c, d] = w.to, m = Math.max(28, Math.min(120, Math.abs(c - a) / 2));
    const curve = (x1, y1, cx1, cx2, x2, y2) => p.cubic_bezier_to(X(x2), Y(y2), X(cx1), Y(y1), X(cx2), Y(y2));
    p.move_to(X(a), Y(b));
    if (w.kind === "back") { curve(a, b, a + 34, a + 34, a - 14, w.low); p.line_to(X(c + 14), Y(w.low)); curve(c + 14, w.low, c - 34, c - 34, c, d); }
    else if (w.late) { p.line_to(X(c - GAP), Y(b)); curve(c - GAP, b, c - GAP / 2, c - GAP / 2, c, d); }
    else if (w.early) { curve(a, b, a + GAP / 2, a + GAP / 2, a + GAP, d); p.line_to(X(c), Y(d)); }
    else if (w.over != null) { curve(a, b, a + 40, a + 14, a + 60, w.over); p.line_to(X(c - 60), Y(w.over)); curve(c - 60, w.over, c - 14, c - 40, c, d); }
    else curve(a, b, a + m, c - m, c, d);
  }
  return out;
}

// The white arrows where the ways go in and out, all in one path.
function arrows(nodes, v) {
  const p = PathBuilder.fill(), z = v.z;
  for (const n of nodes) {
    const at = (x, i) => { const X = (x - 4) * z + v.x, Y = (n.y + HEAD + 4 + (i + 0.5) * ROW) * z + v.y; p.move_to(X, Y - 5 * z); p.line_to(X + 9 * z, Y); p.line_to(X, Y + 5 * z); p.close(); };
    n.ins.forEach((x, i) => { if (!x) at(n.x, i); }); n.outs.forEach((_x, i) => at(n.x + W, i));
  }
  return p;
}

// A row of dots is one dashed line. Drawn one by one they took so long in a big window that Herdr stopped the drawing.
function dots(v) {
  let gap = 24 * v.z; while (gap < 20) gap *= 2;
  const p = PathBuilder.stroke(2).dash_array([2, gap - 2]);
  for (let y = ((v.y % gap) + gap) % gap; y < v.size.height; y += gap) p.move_to(((v.x % gap) + gap) % gap, y + 1).line_to(v.size.width, y + 1);
  return p;
}

// view: { x, y, z, size } kept by the caller. on: { pick(id), into(id), moved(cx) }
export function canvas(t, g, view, { job, selected, data, on, sub, spin }) {
  const z = view.z, px = (n) => n * z, color = { way: job ? `${t.muted}70` : t.muted, "way+": t.done, back: t.dim, "back+": t.blocked };
  const lines = paths(g.wires.filter((w) => data || w.kind !== "data" || w.ends.includes(selected)), view), zoom = (f, at) => {
    const next = Math.min(1.6, Math.max(0.3, view.z * f)), p = at ?? { x: view.size.width / 2, y: view.size.height / 2 };
    view.x = p.x - (p.x - view.x) * next / view.z; view.y = p.y - (p.y - view.y) * next / view.z; view.z = next;
  };
  const paint = (path, c) => globalThis.window.paint_path(path.build(), c).absolute().top(0).left(0).size_full();
  const chip = (state) => {
    const c = { done: t.done, run: t.working, wait: t.blocked, failed: t.blocked, back: t.blocked, cancelled: t.dim, next: t.dim }[state];
    const full = ["done", "wait"].includes(state), text = { done: "✓", run: spin[0], wait: "!", failed: "↩", back: "↩", cancelled: "✕", next: "·" }[state];
    return h_flex().absolute().top(px(-8)).right(px(-8)).size(px(17)).rounded(px(9)).items_center().justify_center().text_size(px(10)).font_semibold().border_1().border_color(c)
      .bg(full ? c : t.background).text_color(full ? t.background : c).child(div().when(state === "run", (x) => x.frames(spin, 90)).child(text));
  };
  const pin = (text, i, side, way) => h_flex().absolute().top(px(HEAD + 4 + i * ROW)).h(px(ROW)).items_center().gap(px(5)).text_size(px(10.5)).text_color(way ? t.foreground : t.muted)
    .map((el) => side === "left" ? el.left(px(-4)).child(dot(way, text)).child(text) : el.right(px(-4)).child(text).child(dot(way, text)));
  const dot = (way, name) => way ? div().flex_none().size(px(8)) : div().flex_none().size(px(7)).rounded(px(3.5)).bg(g.tint[name] ?? t.dim); // the arrows are drawn above
  const dull = (n) => { const i = job ? job.graph.findIndex((s) => s.id === n.id) : -1; return i >= 0 && !job.states[i]; };
  const box = (n) => {
    const k = KINDS[n.kind], c = k.color, i = job ? job.graph.findIndex((s) => s.id === n.id) : -1, state = i >= 0 ? job.states[i] : "";
    const faint = dull(n), note = n.kind === "pipeline" ? sub(n, state) : n.note;
    return div().id(`n-${n.id}`).absolute().left(px(n.x) + view.x).top(px(n.y) + view.y).w(px(n.w)).h(px(n.h)).rounded(px(8)).border_1().bg(t.background).cursor_pointer()
      .border_color(selected === n.id ? t.foreground : state === "run" ? t.working : state === "wait" ? t.blocked : state === "done" ? t.done : t.input)
      .when(state === "run" || state === "wait", (el) => el.border_2()).hover((x) => x.border_color(t.foreground))
      .on_click((e, cx) => {
        if (view.dragged) return;
        if (e.click_count > 1 && n.kind === "pipeline") on.into(n.id); else on.pick(n.id);
        cx.notify();
      })
      // Pale, but never see-through: the wires pass behind.
      .child(div().relative().size_full().rounded(px(7)).bg(t.raised).when(faint, (el) => el.opacity(0.5))
      .child(h_flex().h(px(HEAD)).px(px(9)).gap(px(7)).items_center().rounded_t(px(7)).bg(c).text_size(px(12.5)).font_semibold().text_color("#ffffff")
        .child(div().flex_none().child(k.mark)).child(div().flex_1().min_w(0).truncate().child(n.title)))
      .children(n.ins.map((p, r) => pin(p, r, "left", !p))).children(n.outs.map((p, r) => pin(p, r, "right", true))).children(n.data.map((p, r) => pin(p, n.outs.length + r, "right", false)))
      .when(Boolean(note), (el) => el.child(div().absolute().left(px(10)).right(px(10)).bottom(px(5)).truncate().text_size(px(10.5)).text_color(state === "wait" ? t.blocked : state === "run" ? t.working : t.dim).child(note))))
      .when(Boolean(state) && state !== "skipped", (el) => el.child(chip(state)));
  };
  return div().id("canvas").relative().size_full().overflow_hidden().bg(t.background)
    .on_size_change((size, cx) => { const first = !view.size; view.size = size; if (first || view.fresh) on.moved(cx); })
    .on_mouse_down("left", (e) => { view.drag = { x: e.position.x - view.x, y: e.position.y - view.y, from: e.position }; view.dragged = false; })
    .on_window_mouse_move((e, cx) => {
      if (!view.drag) return;
      if (e.pressed_button !== "left") { view.drag = null; return; }
      if (!view.dragged && Math.hypot(e.position.x - view.drag.from.x, e.position.y - view.drag.from.y) < 4) return;
      view.dragged = true; view.x = e.position.x - view.drag.x; view.y = e.position.y - view.drag.y; cx.notify();
    })
    .on_window_mouse_up("left", () => { view.drag = null; })
    .on_scroll_wheel((e, cx) => { zoom(Math.exp(e.delta.y * 0.0025), e.local_position); cx.notify(); })
    .when(Boolean(view.size), (el) => el.child(paint(dots(view), t.input)))
    .children([...Object.keys(lines).filter((k) => k[0] === "#"), "back", "back+", "way", "way+"].filter((k) => lines[k]).map((k) => paint(lines[k], color[k] ?? `${k}b0`)))
    .children(g.labels.map((l) => div().absolute().left(px(l.x) + view.x).top(px(l.y) + view.y).whitespace_nowrap().text_size(px(10.5)).text_color(l.loud ? t.blocked : t.dim).child(l.text)))
    .children(g.nodes.map(box))
    .child(paint(arrows(g.nodes.filter(dull), view), t.dim)).child(paint(arrows(g.nodes.filter((n) => !dull(n)), view), t.foreground))
    .child(h_flex().absolute().right(14).bottom(14).gap(6).children([["−", () => zoom(1 / 1.2)], ["Fit", () => fit(g, view)], ["+", () => zoom(1.2)]].map(([text, act]) =>
      h_flex().id(`z-${text}`).h(28).px(11).items_center().rounded(8).border_1().border_color(t.input).bg(t.raised).text_size(12.5).text_color(t.foreground).cursor_pointer().hover((x) => x.bg(t.hover))
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation()).on_click((_e, cx) => { act(); cx.notify(); }).child(text))));
}

export function fit(g, view) {
  const { width, height } = view.size, z = Math.min(1.1, (width - 50) / g.width, (height - 100) / g.height);
  Object.assign(view, { z: Math.max(0.3, z), fresh: false });
  view.x = Math.max(24, (width - g.width * view.z) / 2); view.y = 56 + Math.max(16, (height - 72 - g.height * view.z) / 2);
}

// At first: all of it if that can be read, else the part where the work is.
export function open(g, view, id) {
  fit(g, view);
  if (view.z >= 0.75) return;
  const n = g.nodes.find((x) => x.id === id), { width, height } = view.size;
  view.z = 0.85;
  view.x = n ? Math.min(24, Math.max(width - g.width * view.z - 24, width / 2 - (n.x + W / 2) * view.z)) : 24;
  view.y = Math.max(72, (height - g.height * view.z) / 2);
}
