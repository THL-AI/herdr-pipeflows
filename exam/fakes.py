"""Stand-ins for Claude and for Herdr's core, and some steps to test with. An engine is told where they are by variables, see INTERFACE.md."""
FAKE = r'''#!/usr/bin/env python3
# An agent in a tab: takes its first message as an argument, the others from Herdr, and hands in like a real one.
import json, os, pathlib, re, subprocess, sys, time
d = pathlib.Path(os.environ["FAKE"]); a = sys.argv[1:]; me = pathlib.Path(os.environ["TERM_DIR"]); resumed = "--resume" in a
sid = a[a.index("--resume" if resumed else "--session-id") + 1] if "--session-id" in a or resumed else ""
if sid: s = pathlib.Path.home() / ".claude/projects/x"; s.mkdir(parents=True, exist_ok=True); (s / (sid + ".jsonl")).touch()
turn = 0
def status(state, msg=""): t = me / "status.tmp"; t.write_text(json.dumps({"status": {"state": state, "msg": msg}, "turn": turn})); t.rename(me / "status")
def nap(s):
    end = time.time() + s
    while time.time() < end:
        if (me / "interrupt").exists(): (me / "interrupt").unlink(); return False
        time.sleep(0.01)
    return True
def work(text, first):
    global turn
    q = json.loads((d / "queue.json").read_text()); r = q.pop(0); t = d / "queue.tmp"; t.write_text(json.dumps(q)); t.rename(d / "queue.json")
    with open(d / "calls.jsonl", "a") as f: f.write(json.dumps({"prompt": text, "same": not first or resumed, "session": sid, "cwd": os.getcwd(), "term": me.name, "argv": a}) + "\n")
    status("working", r.get("msg", "Reading")); job = re.search(r"(\S+) hand-in (\S+) (\d+)", text)
    def tell(what, *args, text): return subprocess.run([job[1], what, job[2], job[3], *args], input=text, text=True, capture_output=True, env={**os.environ, "HC_TERMINAL_ID": me.name})
    if r.get("say"): tell("plan", text=r["say"])
    if r.get("blocked"): status("blocked", r["blocked"]); nap(r["sleep"]); status("working")
    elif not nap(r.get("sleep", 0)): turn += 1; return status("idle")
    if r.get("crash"): sys.exit(3)
    if r.get("sh"): os.system(r["sh"])
    if "usd" in r:  # what Claude Code writes down about itself: an answer, and the price of the whole conversation until now
        folder = pathlib.Path.home() / ".claude/projects" / re.sub(r"[^A-Za-z0-9]", "-", os.getcwd()); folder.mkdir(parents=True, exist_ok=True)
        said = {"type": "assistant", "timestamp": time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(time.time())) + ".999Z", "message": {"id": str(time.time()), "model": "claude-x", "usage": {"input_tokens": 0, "output_tokens": r["written"]}}}
        with open(folder / (sid + ".jsonl"), "a") as f: f.write(json.dumps(said) + "\n" + json.dumps({"type": "cost-state", "totalCostUSD": r["usd"]}) + "\n")
    if r.get("limit"): print("You've hit your session limit", flush=True)
    elif r.get("forget"): pass
    elif r.get("cmd"): p = tell(*r["cmd"], text=""); (d / "cmd.txt").write_text(p.stderr)
    else:
        case = ["--case", r["case"]] if "case" in r else []
        p = tell("hand-in", r.get("outcome", "done"), r.get("summary", "did it"), *case, text=r.get("text", "ok") + ("\n--- what this is about ---\n" + r["about"] if r.get("about") else "") + ("\n--- for the user ---\n" + r["brief"] if r.get("brief") else ""))
        if p.returncode: (d / "refused.txt").write_text(p.stderr)
    turn += 1; status("done")
status("idle"); n = 0
if "--" in a: work(a[a.index("--") + 1], True); n = 1
while True:
    for f in sorted(me.glob("*.msg")): text = f.read_text(); f.unlink(); work(text, not n); n += 1
    time.sleep(0.02)
'''
HERDR = r'''#!/usr/bin/env python3
import json, os, pathlib, signal, subprocess, sys, time
d = pathlib.Path(os.environ["FAKE"]) / "terms"; d.mkdir(exist_ok=True); a = sys.argv[1:]
def live(p):
    if not os.path.isdir("/proc"): return subprocess.run(["ps", "-o", "stat=", "-p", str(p)], capture_output=True, text=True).stdout.strip()[:1] not in ("", "Z")
    try: return open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError: return False
lost = d.parent / "lost"
if lost.exists() and time.time() < float(lost.read_text()): sys.exit(json.dumps({"error": {"kind": "unavailable", "message": "lost the core"}}))
if a[0] == "run":
    i = a.index("--")
    while True:  # several may start at the same moment
        n = f"t{len(list(d.iterdir())) + 1}"; me = d / n
        try: me.mkdir(); break
        except FileExistsError: pass
    p = subprocess.Popen(a[i + 1:], cwd=a[a.index("--cwd") + 1], env={**os.environ, "TERM_DIR": str(me)}, stdout=open(me / "screen", "w"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
    (me / "new").write_text(json.dumps({"pid": p.pid, "name": a[a.index("--name") + 1], "labels": [a[k + 1] for k in range(i) if a[k] == "--label"], "argv": a[i + 1:]})); (me / "new").rename(me / "meta"); print(json.dumps({"address": n})); sys.exit()
if a[1].startswith("pl-"): a[1] = next((t.name for t in d.iterdir() if (t / "meta").exists() and json.loads((t / "meta").read_text())["name"] == a[1]), "") or sys.exit(json.dumps({"error": {"kind": "not_found"}}))
me = d / a[1]
meta = json.loads((me / "meta").read_text())
if a[0] == "get":
    # Herdr puts a shell in the place of a dead agent.
    s = json.loads((me / "status").read_text()) if (me / "status").exists() else {}
    print(json.dumps({"state": "live", "pid": meta["pid"], "argv": meta["argv"], **s} if live(meta["pid"]) else {"state": "live", "pid": 1, "argv": ["bash"]}))
elif a[0] == "send": (me / f"{time.time_ns()}.tmp").write_text(a[2]); [f.rename(f.with_suffix(".msg")) for f in me.glob("*.tmp") if f.stem.isdigit()]
elif a[0] == "read": print((me / "screen").read_text())
elif a[0] == "interrupt": (me / "interrupt").touch()
elif a[0] == "kill":
    try: os.killpg(meta["pid"], signal.SIGKILL)
    except ProcessLookupError: pass
'''


def agent(id, needs, **kw):
    return {"id": id, "title": id.title(), "kind": "agent", "needs": needs, "gives": id + "-out", "do": f"do {id}", **kw}


SPEC = agent("spec", ["input"], talk=True)
OK = {"id": "ok", "title": "Ok", "kind": "human", "needs": ["input", "spec-out"], "gives": "ok-out", "ask": "Fine?", "back": {"to": "spec", "max": 2}}
BUILD = agent("build", ["spec-out"])
ONLY = agent("build", ["input"])
TEST = {"id": "test", "title": "Test", "kind": "check", "needs": ["build-out"], "gives": "test-out", "run": "echo looked; grep -q good a.txt", "back": {"to": "build", "max": 1}}
REVIEW = agent("review", ["build-out"], fresh=True, back={"to": "build", "max": 1})
TALK = {"forget": 1}
GOOD = {"sh": "echo good > a.txt; git commit -qam x"}
