"""An engine as others see it: only its command, state.json and open.json, as INTERFACE.md says. With real git, a fake Claude and a fake Herdr.

ENGINE="<command>" says which engine; run.sh runs it all."""
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from fakes import BUILD, FAKE, GOOD, HERDR, OK, ONLY, REVIEW, SPEC, TALK, TEST, agent

HERE = Path(__file__).resolve().parent
ENGINE = shlex.split(os.environ.get("ENGINE", "")) or sys.exit('Which engine? ENGINE="<command>"')
TEXT = (HERE.parent / "INTERFACE.md").read_text()
ASK = {"id": "ok", "title": "Your OK", "kind": "human", "needs": ["build-out"], "gives": "yes", "ask": "Fine?", "try": "true"}
HOOK = {"id": "s", "title": "Look", "kind": "check", "needs": ["n"], "gives": "seen", "run": "echo \"n is $IN_N\""}


def fields(heading):
    """The names in the first column of the first table after a heading."""
    rows = re.search(r"\n\|.*?(?=\n\n)", TEXT[TEXT.index(f"\n{heading}\n"):], re.S)[0].strip().splitlines()[2:]
    return {n for r in rows for n in re.findall(r"`([\w]+)`", r.split("|")[1])}


class Test(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = d = Path(tmp.name).resolve()
        self.home, self.repo = d / "home", d / "shop"
        for name, text in (("claude", FAKE), ("other-agent", FAKE), ("hc", HERDR), ("home/pipeflows", f"#!/bin/sh\nexec {shlex.join(ENGINE)} \"$@\"\n")):
            (d / name).parent.mkdir(exist_ok=True)
            (d / name).write_text(text)
            (d / name).chmod(0o755)
        self.settings()
        self.env = {**{k: v for k, v in os.environ.items() if not k.startswith(("PIPEFLOWS_", "HC_", "CLAUDE"))}, "HOME": str(d / "me"), "FAKE": str(d), "PIPEFLOWS_HOME": str(self.home), "PIPEFLOWS_CLAUDE": str(d / "claude"),
                    "PIPEFLOWS_HC": str(d / "hc"), "PIPEFLOWS_APP": shutil.which("true"), "PIPEFLOWS_QUIET": "1",
                    **{f"GIT_{who}_{what}": "t@t" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")}}
        subprocess.run(f"git init -q --bare -b main r.git && git init -q -b main shop && cd shop && echo bad > a.txt && git add . && git commit -qm i"
                       f" && git remote add origin {d}/r.git && git push -q origin main && git remote set-head origin main", shell=True, cwd=d, check=True, env=self.env)
        (self.repo / ".pipeflows").mkdir()
        self.service = None
        self.addCleanup(self.close)

    def settings(self, **more):
        (self.home / "settings.json").write_text(json.dumps({"quietSeconds": 3, "pollSeconds": 0.03, **more}))

    def close(self):
        self.leave()
        for t in (self.d / "terms").glob("*"):
            subprocess.run([self.d / "hc", "kill", t.name], env=self.env)

    def serve(self):
        self.service = subprocess.Popen([self.home / "pipeflows", "serve"], env=self.env, start_new_session=True, stderr=subprocess.DEVNULL, stdout=subprocess.DEVNULL)

    def leave(self):
        if self.service:
            self.service.send_signal(signal.SIGTERM)
            self.service.wait(15)
            self.service = None

    def run_(self, *args, code=0, text="", **env):
        r = subprocess.run([self.home / "pipeflows", *map(str, args)], input=text, capture_output=True, text=True, cwd=self.repo, env={**self.env, **env})
        self.assertEqual(r.returncode, code, f"{args}: {r.stdout}{r.stderr}")
        return r.stdout.strip() if not code else r.stderr

    def file(self, name, *steps, **more):
        f = self.repo / ".pipeflows" / f"{name}.json"
        f.write_text(json.dumps({"name": name, "about": "x", **({} if "inputs" in more else {"input": "x"}), "steps": list(steps), **more}))
        self.run_("check", f)
        return f

    def answers(self, *a):
        (self.d / "queue.json").write_text(json.dumps(a))

    def calls(self):
        f = self.d / "calls.jsonl"
        return [json.loads(l) for l in f.read_text().splitlines()] if f.exists() else []

    def state(self):
        try:
            return json.loads((self.home / "state.json").read_text())
        except FileNotFoundError:
            return {"stopped": False, "until": 0, "maxParallel": 1, "jobs": [], "cards": [], "feed": [], "timetable": []}  # the service has not written it yet

    def until(self, test, seconds=60):  # what comes by itself (a command that ends, the next time of a timer) has to come later than this, or it hides a failure
        end = time.time() + seconds
        while not (found := test(s := self.state())):
            self.assertLess(time.time(), end, f"it did not come to this: {json.dumps(s)[:3000]}")
            time.sleep(0.05)
        return found

    def job(self, id, *status):
        return self.until(lambda s: next((j for j in s["jobs"] if j["id"] == id and j["status"] in status), None))

    def card(self, id):
        return self.until(lambda s: next((c for c in s["cards"] if c["job"] == id), None))

    # -- what is shown

    def test_a_job_from_its_start_to_its_end(self):
        f = self.file("p", ONLY, TEST, ASK)
        self.answers({"say": "[x] one\n[>] two"}, {**GOOD, "brief": "**New**\n- it is good"})
        id = self.run_("start", "--file", f, "make it good")  # taken while the service is down
        self.serve()
        card = self.card(id)
        s = self.state()
        self.assertEqual(s["interface"], 1)
        self.assertEqual(set(s), fields("## The state"))
        self.assertEqual(set(card), fields("### A card"))
        self.assertEqual((card["kind"], card["ask"], card["try"], [o["choice"] for o in card["options"]]), ("ok", "Fine?", True, ["yes", "no", "cancel"]))
        self.assertIn("it is good", card["brief"])
        j = self.job(id, "waiting")
        self.assertEqual(set(j), fields("### A job"))
        self.assertEqual((j["title"], j["at"], j["states"], j["tries"], j["line"]), ("make it good", 2, ["done", "done", "wait"], {"test": 1}, [0, 1, 2]))
        self.assertEqual((j["loop"]["from"], j["loop"]["to"], j["loop"]["times"]), (1, 0, 1))
        self.assertEqual([r["outcome"] for r in j["results"]], ["done", "failed", "done", "done"])
        self.assertTrue(all(set(n) - {"back", "pipeline", "agent"} | {"back", "pipeline", "agent"} == fields("### Nodes") for n in j["graph"]))
        self.assertTrue(all(set(e) == fields("### The feed") for e in s["feed"]))
        self.assertIn("exit code 1\nlooked", self.calls()[1]["prompt"])
        self.assertIn("already answered", self.run_("answer", id, card["id"] + 1, "yes", code=1))
        self.assertIn("Not an answer", self.run_("answer", id, card["id"], "maybe", code=1))
        self.run_("answer", id, card["id"], "yes")
        j = self.job(id, "done")
        self.assertEqual((j["at"], j["passed"], self.state()["cards"]), (3, {"build": "", "test": "", "ok": ""}, []))
        n = json.loads(self.run_("numbers", "--file", f, "--json"))
        self.assertEqual((set(n), {k for x in n["steps"] for k in x}), (fields("## Numbers"), self.of_a_step()))
        self.assertEqual((n["jobs"], [x["back"] for x in n["steps"]]), (1, [0, 1, 0]))
        past = json.loads(self.run_("past", "shop", 5))
        self.assertEqual((set(past), [x["id"] for x in past["jobs"]], past["more"], set(past["jobs"][0])), ({"jobs", "more"}, [id], False, fields("### A job")))

    @staticmethod
    def of_a_step():
        return {n for r in TEXT[TEXT.index("| Field of a step |"):].split("\n\n")[0].splitlines()[2:] for n in re.findall(r"`(\w+)`", r.split("|")[1])}

    def test_what_can_be_asked_without_the_service(self):
        self.file("p", ONLY)
        (self.repo / ".pipeflows/bad.json").write_text("{")
        bad, p = json.loads(self.run_("list"))
        self.assertEqual(set(bad), {"project", "repo", "file", "name", "error"})
        self.assertEqual(set(p), fields("## Pipelines") | {"about", "input", "steps"})
        self.assertEqual((p["project"], p["repo"], p["inputs"]), ("shop", str(self.repo), {"input": "x"}))
        (self.repo / "new.txt").write_text("x")
        self.assertEqual(json.loads(self.run_("unseen", "--file", p["file"])), {"base": "origin/main", "branch": "main", "commits": 0, "files": 1})
        self.assertIsNone(json.loads(self.run_("numbers", "--file", p["file"], "--json"))["usd"])

    def test_an_idle_service_shows_that_it_runs(self):
        self.serve()
        time.sleep(2)  # what changes at its start is written by then
        before = self.until(lambda s: s.get("time"))
        self.until(lambda s: s["time"] > before, 24)

    def test_what_is_wrong_is_refused(self):
        f = self.file("p", ONLY)
        for args, code in ((["start", "--file", f], 1), (["start", "--file", f, "--set", "nope=1"], 1), (["start", "--file", f, "--from", "nope", "x"], 1), (["cancel", "nope"], 1), (["answer", "nope", "1", "yes"], 1),
                           (["timer", "nope", "on"], 1), (["parallel", "10"], 2), (["nope"], 2), (["hook", "x", "--repo", self.d], 1), (["check", self.d / "nope.json"], 1)):
            self.assertTrue(self.run_(*args, code=code).strip(), args)

    def test_the_format(self):
        """format/, through the command."""
        def check(folder, name, content):
            folder.mkdir()
            shutil.copy(HERE.parent / "format/valid/part.json", folder)
            (folder / name).write_text(json.dumps(content))
            return subprocess.run([self.home / "pipeflows", "check", folder / name], env=self.env, capture_output=True, text=True).returncode
        shutil.copytree(HERE.parent / "format/valid", self.d / "valid")
        for f in (self.d / "valid").glob("*.json"):
            self.run_("check", f)
        refused = [(why, name, p) for name, all_ in json.loads((HERE.parent / "format/refused.json").read_text()).items() for why, p in all_.items()]
        with ThreadPoolExecutor(4) as pool:
            codes = list(pool.map(lambda x: check(self.d / f"refused-{x[0]}", *x[1][1:]), enumerate(refused)))
        self.assertEqual([why for (why, *_), code in zip(refused, codes) if code != 1], [])

    # -- what happens

    def test_ways_and_calls(self):
        self.file("part", {**HOOK, "run": "[ \"$IN_N\" = \"exit code 0\ngood\" ]"}, inputs={"n": "x"})
        f = self.file("p", {"id": "sort", "title": "Sort", "kind": "route", "needs": ["input"], "to": {"long": "make", "short": "end"}, "run": "echo looks; echo $IN_INPUT"},
                      {"id": "make", "title": "Make", "kind": "check", "needs": ["input"], "gives": "made", "run": "if [ -e made ]; then echo good; else touch made; echo bad; fi"},
                      {"id": "part", "title": "Part", "kind": "pipeline", "pipeline": "part", "with": {"n": "made"}, "gives": "parted", "back": {"to": "make", "max": 2}},
                      {"id": "fails", "title": "Fails", "kind": "check", "needs": ["input"], "gives": "no", "run": "exit 3", "else": "last"},
                      {"id": "never", "title": "Never", "kind": "check", "needs": ["input"], "gives": "never", "run": "true", "next": "end"},
                      {"id": "last", "title": "Last", "kind": "check", "needs": ["no"], "gives": "end-of-it", "run": "echo \"$IN_NO\" | grep -q '^exit code 3$'"})
        self.serve()
        a, b = self.run_("start", "--file", f, "long"), self.run_("start", "--file", f, "--set", "input=short")
        j = self.job(a, "done")
        self.assertEqual(j["passed"], {"sort": "long", "make": "", "part": "", "fails": "else", "last": ""})
        self.assertEqual((j["states"], j["tries"]), (["done", "done", "done", "failed", "", "done"], {"part": 1}))
        child = next(x for x in self.state()["jobs"] if x["id"] == j["children"]["part"])
        self.assertEqual((child["parent"], child["pipeline"], child["status"]), (a, "part", "done"))
        self.assertEqual(self.job(b, "done")["passed"], {"sort": "short"})

    def test_hooks(self):
        self.file("part", HOOK, inputs={"n": "x"}, hook="made")
        self.file("other", HOOK, inputs={"n": "x", "more": "y"}, hook="made")
        f = self.file("p", {**HOOK, "needs": ["input"], "run": "echo 5"}, on=[{"when": "done", "hook": "made", "with": {"n": "input"}}, {"when": "ended", "title": "Tell", "needs": ["input"], "run": "echo \"$EVENT_TEXT $IN_INPUT\" > told.txt"}])
        self.serve()
        self.job(self.run_("start", "--file", f, "seven"), "done")
        j = self.until(lambda s: next((j for j in s["jobs"] if j["pipeline"] == "part" and j["status"] == "done"), None))
        self.assertEqual(j["title"], "seven")
        self.assertTrue(any("did not start other" in e["text"] and e["level"] == "back" for e in self.state()["feed"]))
        self.until(lambda s: (self.repo / "told.txt").exists())
        self.assertEqual((self.repo / "told.txt").read_text(), "done seven\n")
        self.run_("hook", "part", "--set", "n=8", "--title", "Eight")  # its own name
        self.until(lambda s: any(j["title"] == "Eight" and j["status"] == "done" for j in s["jobs"]))

    def test_a_hook_with_an_empty_input_starts_nothing(self):
        self.file("part", HOOK, inputs={"n": "x"})
        self.serve()
        self.assertIn("part did not start: it needs n", self.run_("hook", "part", "--set", "n= ", code=1))
        s = self.until(lambda s: s if any("did not start part" in e["text"] and e["level"] == "back" for e in s["feed"]) else None)
        self.assertEqual(s["jobs"], [])
        self.run_("hook", "part", "--set", "n=8")
        self.until(lambda s: [j["status"] for j in s["jobs"]] == ["done"])

    def test_a_hook_says_at_once_what_cannot_start(self):
        self.file("part", HOOK, inputs={"n": "x"}, hook="made")
        self.file("other", HOOK, inputs={"n": "x", "more": "y"}, hook="made")
        why = self.run_("hook", "made", "--set", "record=8", code=1)  # a wrong key
        self.assertIn("part did not start: it needs n\n", why)
        self.assertIn("other did not start: it needs n, more\n", why)
        said = self.run_("hook", "made", "--set", "n=8").splitlines()  # one starts beside one that does not
        self.assertEqual([l for l in said if "Listening:" in l], ["Pulled. Listening: part"])
        self.assertIn("other did not start: it needs more", said)
        self.assertIn("Listening: nothing", self.run_("hook", "nobody", "--set", "n=8"))
        self.serve()
        s = self.until(lambda s: s if [j["status"] for j in s["jobs"]] == ["done"] else None)
        self.assertEqual(s["jobs"][0]["pipeline"], "part")
        told = [e["text"] for e in s["feed"] if "did not start" in e["text"]]
        self.assertEqual((sum("did not start part" in t for t in told), sum("did not start other" in t for t in told)), (1, 2))

    def test_timers(self):
        f = self.file("part", {**HOOK, "run": "echo \"$IN_N\"; exit 1", "else": "end"}, inputs={"n": "x"})
        self.serve()
        (self.home / "open.json").write_text("[]")
        self.run_("timer-save", "--file", f, "on", '{"every": "5m", "hook": "part", "with": {"n": "tick"}}')
        t = self.until(lambda s: next((t for t in s["timetable"] if t["on"]), None))
        self.assertEqual(set(t), fields("### The timetable") - {"between", "at", "days"})
        time.sleep(2.5)
        self.assertEqual(self.state()["jobs"], [], "the project is closed")
        (self.home / "open.json").write_text(json.dumps([str(self.repo)]))
        self.until(lambda s: [j for j in s["jobs"] if j["pipeline"] == "part" and j["status"] == "done"])
        self.run_("timer-save", "--file", f, "--instead", t["id"], "off", '{"at": "09:00", "hook": "part", "with": {"n": "x"}}')
        new = self.until(lambda s: next((t for t in s["timetable"] if t.get("at") == "09:00"), None))
        self.assertEqual((new["on"], new["next"]), (False, None))
        self.assertIn("no such timer", self.run_("timer", t["id"], "on", code=1))
        self.run_("timer", new["key"], "on")
        self.until(lambda s: any(t["on"] and t["next"] for t in s["timetable"]))
        self.run_("timer-delete", new["id"])
        self.until(lambda s: not s["timetable"])
        (self.repo / ".pipeflows/timers.json").write_text("{}")
        self.assertEqual(set(self.until(lambda s: s["timetable"])[0]), {"project", "repo", "key", "error", "on", "last", "next"})

    def test_an_agent_asks_and_may_not_answer_itself(self):
        f = self.file("p", ONLY, REVIEW)
        self.answers({"outcome": "ask", "summary": "Red or blue?", "text": "Which color?"}, {}, {"cmd": ["done", "x"]}, {})
        self.serve()
        id = self.run_("start", "--file", f, "x")
        card = self.card(id)
        self.assertEqual((card["kind"], card["ask"], card["options"][0]["choice"], card["options"][0]["note"]), ("question", "Red or blue?", "reply", True))
        self.assertIn("Only the user", self.run_("answer", id, card["id"], "reply", "red", code=1, HC_TERMINAL_ID=self.calls()[0]["term"]))
        self.run_("answer", id, card["id"], "reply", "red, please")
        self.until(lambda s: len(self.calls()) > 1)
        self.assertIn("red, please", self.calls()[1]["prompt"])
        self.assertEqual(self.calls()[1]["session"], self.calls()[0]["session"])
        self.assertIn("This step is over", self.run_("hand-in", id, 1, "done", "late", code=1, text="x"))

    def test_an_agent_may_not_stop_all_work(self):
        id = self.begin(ONLY, answers=[{"sleep": 6}])
        tab = self.called(1)[0]["term"]
        self.until(lambda s: any(tab in j["terms"] for j in s["jobs"]))  # before that the engine does not know whose tab it is
        for command in (["stop"], ["continue"], ["parallel", 3]):
            self.assertIn("Only the user", self.run_(*command, code=1, HC_TERMINAL_ID=tab))
        self.job(id, "done")
        s = self.state()
        self.assertEqual((s["stopped"], s["maxParallel"]), (False, 1))

    def test_an_agent_may_not_start_jobs_or_change_timers(self):
        id = self.begin(ONLY, answers=[{"sleep": 6}])
        tab = self.called(1)[0]["term"]
        self.until(lambda s: any(tab in j["terms"] for j in s["jobs"]))  # before that the engine does not know whose tab it is
        self.timer("off", at="09:00", hook="p")
        timer = self.until(lambda s: s["timetable"])[0]["id"]
        file = self.repo / ".pipeflows/timers.json"
        before = file.read_text()
        for command in (["start", "--file", self.repo / ".pipeflows/p.json", "more"], ["timer", timer, "on"],
                        ["timer-save", "--file", file, "on", '{"at": "10:00", "hook": "p"}'], ["timer-delete", timer]):
            with self.subTest(command[0]):
                self.assertIn("Only the user", self.run_(*command, code=1, HC_TERMINAL_ID=tab))
        self.job(id, "done")
        s = self.state()
        self.assertEqual(file.read_text(), before)
        self.assertEqual(([t["on"] for t in s["timetable"]], [j["id"] for j in s["jobs"]]), ([False], [id]))

    def test_the_service_starts_again_while_an_agent_works(self):
        f = self.file("p", ONLY)
        self.answers({"sleep": 2.5})
        self.serve()
        id = self.run_("start", "--file", f, "x")
        self.at_work()
        self.leave()
        self.serve()
        self.job(id, "done")
        self.assertEqual(len(self.calls()), 1)
        r = subprocess.run([self.home / "pipeflows", "serve"], env=self.env, capture_output=True, timeout=10)
        self.assertEqual(r.returncode, 1, "a second service in the same folder")

    def test_stop_continue_and_cancel(self):
        f = self.file("p", {**HOOK, "needs": ["input"], "run": "echo begins; sleep 90"})
        self.serve()
        a, b = self.run_("start", "--file", f, "a"), self.run_("start", "--file", f, "b")
        self.job(a, "working")
        self.job(b, "queued")
        self.run_("parallel", 2)
        self.job(b, "working")
        self.assertEqual(self.state()["maxParallel"], 2)
        self.run_("stop")
        self.assertEqual((self.job(a, "stopped")["states"], self.job(b, "stopped")["states"], self.state()["stopped"]), (["next"], ["next"], True))
        self.run_("continue")
        self.job(a, "working")
        self.run_("cancel", a)
        self.assertEqual(self.job(a, "cancelled")["states"], ["cancelled"])
        self.assertTrue(self.run_("log", b))
        self.run_("cancel", b)
        self.job(b, "cancelled")


    # -- agents

    def begin(self, *steps, answers=(), text="make it good", args=(), **more):
        """Starts the service and a job of a pipeline with these steps."""
        self.answers(*answers)
        f = self.file("p", *steps, **more)
        if not self.service:
            self.serve()
        return self.run_("start", "--file", f, *args, text)

    def pick(self, id, choice, note="", kind=None):
        """Answers the card of a job, and waits until it is gone."""
        c = self.card(id)
        if kind:
            self.assertEqual(c["kind"], kind)
        self.run_("answer", id, c["id"], choice, *([note] if note else []))
        self.until(lambda s: not any((x["job"], x["id"]) == (id, c["id"]) for x in s["cards"]))
        return c

    def hand_in(self, call, text, *more):
        """In place of an agent that has agreed with the user in its tab."""
        job = re.search(r"hand-in (\S+) (\d+)", self.calls()[call]["prompt"])
        return self.run_("hand-in", job[1], job[2], "done", "agreed", *more, text=text)

    def called(self, n):
        self.until(lambda s: len(self.calls()) >= n)
        return self.calls()

    def at_work(self):
        """Waits until an agent has its work and the engine knows its tab. An engine that ends before that may start the step again."""
        self.until(lambda s: self.calls() and any(t for j in s["jobs"] for t in j["terms"]))

    def tabs(self):
        """The tabs with a live agent in them."""
        out = []
        for t in sorted((self.d / "terms").glob("*")):
            r = json.loads(subprocess.run([self.d / "hc", "get", t.name], env=self.env, capture_output=True, text=True).stdout)
            out += [t.name] if r["pid"] != 1 else []
        return out

    def test_a_talk_and_a_no(self):
        id = self.begin(SPEC, OK, BUILD, answers=[TALK, TALK, {**GOOD, "text": "BUILT"}])
        self.assertEqual(self.card(id)["kind"], "talk")
        self.until(lambda s: s["cards"][0]["terminal"] == "t1")
        self.called(1)
        self.hand_in(0, "SPEC ONE")
        self.until(lambda s: s["cards"] and s["cards"][0]["kind"] == "ok")
        self.assertIn("SPEC ONE", self.pick(id, "no", "too big")["why"])
        first, second = self.called(2)
        self.assertIn("too big", second["prompt"])
        self.assertEqual((first["session"], first["term"], second["same"]), (second["session"], second["term"], True), "in the same conversation")
        self.hand_in(1, "SPEC TWO")
        self.until(lambda s: s["cards"] and s["cards"][0]["kind"] == "ok")
        self.pick(id, "yes")
        j = self.job(id, "done")
        self.assertIn("SPEC TWO", self.calls()[2]["prompt"])
        self.assertEqual((self.repo / "a.txt").read_text(), "bad\n", "the folder of the user is not touched")
        self.until(lambda s: not self.tabs())
        self.assertEqual(j["terms"], [None] * 3)
        for call, step in ((0, "spec"), (2, "build")):
            labels = json.loads((self.d / "terms" / self.calls()[call]["term"] / "meta").read_text())["labels"]
            self.assertEqual(labels, [f"herdr.space={j['space']}", f"herdr.tab={j['space']}-{step}"])
        self.assertTrue(Path(self.calls()[2]["cwd"]).exists(), "a commit that is on no branch is kept")

    def test_what_is_added_to_a_yes_reaches_the_next_step(self):
        id = self.begin({**ASK, "needs": ["input"]}, agent("paint", ["yes"]), answers=[{}])
        self.pick(id, "yes", "but paint it blue")
        self.job(id, "done")
        self.assertIn("but paint it blue", self.calls()[0]["prompt"])

    def test_after_the_last_round_the_user_decides(self):
        id = self.begin(ONLY, TEST, answers=[{}, {}, GOOD])
        c = self.pick(id, "again", "write good", kind="stuck")
        self.assertIn("looked", c["why"])
        self.job(id, "done")
        self.assertIn("write good", self.calls()[2]["prompt"])
        id = self.begin(ONLY, TEST, answers=[{}, {}])
        self.card(id)
        subprocess.run("echo good > a.txt", shell=True, cwd=self.calls()[4]["cwd"])
        self.pick(id, "again", kind="stuck")
        self.job(id, "done")
        self.assertEqual(len(self.calls()), 5, "the check alone is repeated")

    def test_a_wrong_input_is_corrected_on_the_card(self):
        step = lambda id, needs, run, **kw: {"id": id, "title": id.title(), "kind": "check", "needs": needs, "gives": id + "-out", "run": run, **kw}
        look = step("look", ["n"], 'echo "looked at $IN_N"; [ "$IN_N" = 12 ]')
        last = step("last", ["n", "look-out"], 'echo "$IN_N" > "$FAKE/last"')
        offers = lambda c: [(o["choice"], o.get("note", False)) for o in c["options"]]
        one, two = {"inputs": {"n": "a number"}}, {"inputs": {"n": "a number", "m": "more"}}
        long = "#12 " + "x" * 5000
        id = self.begin(look, agent("build", ["n"]), last, answers=[{}], text=long, **one)
        c = self.card(id)
        self.assertEqual((c["kind"], offers(c)), ("stuck", [("again", False), ("change", True), ("cancel", False)]))
        self.assertIn("n", re.findall(r"\w+", c["options"][1]["label"]))
        shown = c["brief"][c["brief"].index(c["options"][1]["label"]):]
        self.assertIn("#12 xxx", shown)
        self.assertLess(len(shown), 1000, "a long value is shortened")
        for empty in ([], [""], [" \n"]):
            self.assertTrue(self.run_("answer", id, c["id"], "change", *empty, code=1).strip(), "with a reason")
        self.assertEqual(self.card(id)["id"], c["id"], "the card stays")
        self.pick(id, "change", "13")
        c = self.card(id)
        self.assertIn("looked at 13", c["why"])
        self.assertIn("13", c["brief"][c["brief"].index(c["options"][1]["label"]):], "the present value")
        self.pick(id, "change", "12")
        self.job(id, "done")
        self.assertIn("# n\n\n12\n", self.calls()[0]["prompt"])
        self.assertEqual((self.d / "last").read_text(), "12\n")
        self.assertTrue(any(e["job"] == id and "changed" in e["text"] and "12" in e["text"] for e in self.state()["feed"]))
        # A route with a command is the same.
        route = {"id": "way", "title": "Way", "kind": "route", "needs": ["n"], "run": 'echo "$IN_N"', "to": {"12": "last", "no": "end"}}
        id = self.begin(route, step("last", ["n"], 'echo "$IN_N" >> "$FAKE/last"'), text="nope", **one)
        self.assertEqual(offers(self.pick(id, "change", "12")), [("again", False), ("change", True), ("cancel", False)])
        self.job(id, "done")
        self.assertEqual((self.d / "last").read_text(), "12\n12\n")
        # Several inputs, or none.
        no_change = [("again", False), ("cancel", False)]
        id = self.begin(step("look", ["n", "m"], "false"), text="1", args=["--set", "m=2"], **two)
        self.assertEqual(offers(self.card(id)), no_change)
        id = self.begin(step("first", ["n"], "true"), step("look", ["first-out"], "false"), text="1", **one)
        self.assertEqual(offers(self.card(id)), no_change)
        # What did not come from the user.
        self.file("sub", step("look", ["n"], "false"), **one)
        id = self.begin({"id": "call", "title": "Call", "kind": "pipeline", "pipeline": "sub", "with": {"n": "n"}, "gives": "called"}, text="1", **one)
        self.assertEqual(offers(self.card(self.job(id, "waiting")["child"])), no_change)
        self.run_("hook", "sub", "--set", "n=1")
        self.assertEqual(offers(self.until(lambda s: next((c for c in s["cards"] if c["job"].startswith("sub-")), None))), no_change)

    def test_an_agent_that_goes_on_gets_a_changed_input(self):
        test = {**TEST, "needs": ["input", "build-out"], "run": 'echo looked; [ "$IN_INPUT" = right ] && grep -q good a.txt'}
        id = self.begin(ONLY, test, answers=[{}, {}, GOOD], text="wrong")
        self.pick(id, "change", "right", kind="stuck")
        self.job(id, "done")
        last = self.calls()[2]
        self.assertEqual((last["same"], "# input\n\nright\n" in last["prompt"], "looked" in last["prompt"]), (True, True, True))

    def test_a_no_starts_the_counts_anew(self):
        step = lambda id, needs, **kw: {**HOOK, "id": id, "title": id.title(), "needs": [needs], "gives": id + "-out", **kw}
        id = self.begin(step("work", "input", run='echo x >> "$FAKE/work"'),
                        step("test", "work-out", run='case $(grep -c x "$FAKE/work") in 1|3) exit 1;; esac', back={"to": "work", "max": 1}),
                        {**OK, "needs": ["test-out"], "back": {"to": "work", "max": 1}})
        for choice in ("no", "no", "yes"):  # more often than `max`, and the test fails once more after the first
            self.pick(id, choice, kind="ok")
        self.assertEqual(self.job(id, "done")["tries"], {"test": 2, "ok": 2})

    def test_a_question_can_be_answered_in_the_tab(self):
        id = self.begin(ONLY, answers=[{"outcome": "ask", "summary": "Which one?"}])
        old = self.card(id)
        self.assertEqual(old["kind"], "question")
        self.hand_in(0, "B it is")
        self.job(id, "done")
        self.assertIn("already answered", self.run_("answer", id, old["id"], "reply", "late", code=1))

    def test_a_result_after_a_question_is_a_run_of_its_own(self):
        look = {**HOOK, "needs": ["build-out"], "run": "echo LOOKED"}
        id = self.begin(ONLY, ASK, look, answers=[{"outcome": "ask", "summary": "Which one?", "usd": 3, "written": 300}])
        self.card(id)
        self.assertEqual(self.job(id, "waiting")["files"], "")
        time.sleep(3)
        call = self.calls()[0]
        (Path(call["cwd"]) / "a.txt").write_text("good\n")
        with open(self.d / "terms" / call["term"] / "screen", "a") as f:
            f.write("THE LAST SCREEN\n")
        self.hand_in(0, "B it is")
        self.until(lambda s: s["cards"] and s["cards"][0]["kind"] == "ok")
        j = self.until(lambda s: next((j for j in s["jobs"] if j["id"] == id and j["files"]), None))
        self.assertIn("1 file changed", j["files"])
        self.assertEqual([(r["step"], r["outcome"], r["text"]) for r in j["results"]], [("Build", "ask", "Which one?"), ("Build", "done", "agreed")])
        self.pick(id, "yes", kind="ok")
        self.job(id, "done")
        logs = [f.read_text() for f in sorted((self.home / "logs" / id).glob("*"))]
        self.assertEqual([("THE LAST SCREEN" in log, "LOOKED" in log) for log in logs], [(False, False), (True, False), (False, True)])
        n = json.loads(self.run_("numbers", "--file", j["file"], "--json"))
        build = n["steps"][0]
        self.assertEqual((build["ran"], build["usd"], build["written"], n["usd"]), (1, 3, 300, 3))
        self.assertGreaterEqual(build["waited"], 3, "the card has waited")
        self.assertGreaterEqual(build["seconds"], 0)
        self.assertLessEqual(build["waited"] + build["seconds"], n["seconds"], f"that wait is counted twice, or as work: {build}")

    def test_an_answer_is_only_for_the_step_that_asked(self):
        id = self.begin(ONLY, REVIEW, answers=[{"outcome": "ask", "summary": "Red or blue?"}, {}, {}])
        self.pick(id, "reply", "red, please", kind="question")
        self.job(id, "done")
        self.assertEqual(["red, please" in c["prompt"] for c in self.calls()], [False, True, False])

    def test_a_fresh_agent_gets_the_answer_in_its_conversation(self):
        id = self.begin(ONLY, REVIEW, answers=[{}, {"outcome": "ask", "summary": "Red or blue?"}, {}])
        self.pick(id, "reply", "red, please", kind="question")
        self.job(id, "done")
        _, asked, answered = self.calls()
        self.assertIn("red, please", answered["prompt"])
        self.assertEqual((answered["session"], answered["same"]), (asked["session"], True), "a new agent would not know the question")

    def test_why_it_was_sent_back_is_only_for_the_step_it_goes_back_to(self):
        id = self.begin(ONLY, {**REVIEW, "fresh": False}, agent("last", ["review-out"]), answers=[{}, {"outcome": "failed", "text": "THE LED BLINKS"}, {}, {}, {}])
        self.job(id, "done")
        self.assertEqual(["THE LED BLINKS" in c["prompt"] for c in self.calls()], [False, False, True, False, False])

    def test_a_step_does_not_begin_with_the_checklist_of_the_one_before(self):
        id = self.begin(ONLY, REVIEW, answers=[{"say": "[x] one\n[>] two", "sleep": 1}, {"sleep": 3}])
        working = lambda at: self.until(lambda s: next((j for j in s["jobs"] if j["id"] == id and j["status"] == "working" and j["at"] == at and (at or j["plan"])), None))
        self.assertEqual(working(0)["plan"], [["x", "one"], [">", "two"]])
        self.assertEqual(working(1)["plan"], [])

    def test_a_long_result_reaches_the_next_step_whole(self):
        plan = "\n".join(f"line {n} of the plan" for n in range(500))
        id = self.begin(ONLY, REVIEW, answers=[{"text": plan}, {}])
        self.job(id, "done")
        self.assertTrue(plan in self.calls()[1]["prompt"], "a part of the result is missing")  # assertIn would print it all

    def test_an_agent_that_forgets_the_result(self):
        self.settings(quietSeconds=2)
        id = self.begin(ONLY, answers=[{"forget": 1}, {"forget": 1}])
        c = self.card(id)
        self.assertEqual((c["kind"], len(self.calls()), self.calls()[1]["same"]), ("tab", 2, True), "one reminder, then the user")
        self.hand_in(1, "late")
        self.job(id, "done")

    def test_an_agent_that_the_user_talks_with_is_not_reminded(self):
        id = self.begin(ONLY, answers=[{"forget": 1, "sleep": 1}, {"forget": 1}, {}])
        self.until(lambda s: self.calls())
        subprocess.run([self.d / "hc", "send", self.calls()[0]["term"], "Which color do you mean?"], env=self.env, check=True)
        self.assertEqual(self.card(id)["kind"], "tab")
        time.sleep(1)  # a reminder would come by now
        self.assertEqual([c["prompt"] for c in self.calls()[1:]], ["Which color do you mean?"], "its work and what the user wrote, no reminder")
        self.hand_in(0, "blue")
        self.job(id, "done")

    def test_an_agent_that_needs_the_user_in_its_tab(self):
        id = self.begin(ONLY, answers=[{"blocked": "trust this folder", "sleep": 3}])
        c = self.card(id)
        self.assertEqual((c["kind"], "trust this folder" in c["ask"], c["terminal"]), ("tab", True, "t1"))
        j = self.job(id, "done")
        self.assertEqual(self.state()["cards"], [], "it went away by itself")
        n = json.loads(self.run_("numbers", "--file", j["file"], "--job", id, "--json"))
        self.assertGreater(n["steps"][0]["waited"], 0.5, "that time is not work")
        self.assertLessEqual(n["steps"][0]["seconds"] + n["steps"][0]["waited"], n["seconds"], "that time is counted twice")

    def test_an_agent_that_is_silent_for_long(self):
        self.settings(silentMinutes=0.03)
        id = self.begin(ONLY, answers=[{"sleep": 5}])
        self.assertIn("go", [o["choice"] for o in self.pick(id, "go", kind="late")["options"]])
        self.job(id, "done")
        self.assertEqual(len(self.calls()), 1)

    def test_a_late_agent_gets_its_time_again(self):
        self.settings(stepMinutes=0.05)
        id = self.begin(ONLY, answers=[{"sleep": 5}])
        self.assertIn("has worked", self.pick(id, "go", kind="late")["ask"])
        time.sleep(1)  # while it still works
        self.assertEqual(self.state()["cards"], [], "it does not ask again at once")
        self.job(id, "done")
        self.assertEqual(len(self.calls()), 1)

    def test_a_crash_is_tried_twice(self):
        id = self.begin(ONLY, answers=[{"crash": 1}, {"crash": 1}, {}])
        self.pick(id, "again", kind="stuck")
        self.job(id, "done")
        a, b, c = self.calls()
        self.assertEqual((a["same"], b["same"], c["same"], {x["session"] for x in (a, b, c)}), (False, True, True, {a["session"]}), "it goes on in its own conversation")

    def test_the_crashes_of_two_steps_do_not_add_up(self):
        id = self.begin(ONLY, REVIEW, answers=[{"crash": 1}, {}, {"crash": 1}, {}])
        j = self.job(id, "done", "waiting")
        self.assertEqual((j["status"], [r["outcome"] for r in j["results"]]), ("done", ["error", "done", "error", "done"]), "no card")

    def test_a_command_that_takes_too_long(self):
        self.settings(stepMinutes=0.02)
        id = self.begin({**HOOK, "needs": ["input"], "run": "echo begins; sleep 50"}, answers=[])
        self.assertEqual(self.card(id)["kind"], "stuck")
        self.assertEqual([r["outcome"] for r in self.job(id, "waiting")["results"]], ["error", "error"])

    def test_what_a_command_leaves_running_ends_with_it(self):
        id = self.begin({**HOOK, "needs": ["input"], "run": '(sleep 4; touch "$FAKE/late") > /dev/null 2>&1 & echo $! > "$FAKE/left"'})
        self.job(id, "done")
        self.assertTrue((self.d / "left").exists())
        time.sleep(5)
        self.assertFalse((self.d / "late").exists())

    def test_the_limit_is_not_a_failure(self):
        self.settings(limitMinutes=0.05)
        id = self.begin(ONLY, answers=[{"limit": 1}, {}])
        until = self.until(lambda s: s["until"])
        self.assertGreater(until, time.time() - 1)
        self.assertEqual(self.job(id, "queued", "working", "done")["tries"], {})
        self.assertEqual([r["outcome"] for r in self.job(id, "done")["results"]], ["limit", "done"])
        self.assertGreater(time.time(), until, "nothing starts before")
        self.assertTrue(self.calls()[1]["same"])

    def test_the_limit_lasts_its_minutes(self):
        self.settings(limitMinutes=1)
        id = self.begin(ONLY, answers=[{"limit": 1}])
        away = self.until(lambda s: s["until"]) - time.time()
        self.assertGreater(away, 45)
        self.assertLessEqual(away, 60)
        self.job(id, "queued")

    def test_continue_ends_the_wait_for_the_limit(self):
        id = self.begin(ONLY, answers=[{"limit": 1}, {}])
        self.until(lambda s: s["until"])
        self.job(id, "queued")
        self.run_("continue")
        self.job(id, "done")
        self.assertEqual((self.state()["until"], len(self.calls())), (0, 2))

    def test_who_does_a_step(self):
        """The agent of the pipeline, that of a step, another program, and the MCP servers."""
        other = str(self.d / "other-agent")
        id = self.begin({**ONLY, "agent": "claude --model sonnet"}, {**REVIEW, "agent": other}, agent("last", ["build-out"]), agent="claude --model opus", answers=[{}, {}, {}])
        self.job(id, "done")
        a, b, c = self.calls()
        self.assertEqual([x["argv"][x["argv"].index("--model") + 1] for x in (a, c)], ["sonnet", "opus"])
        self.assertEqual((b["argv"], "do review" in b["prompt"]), ([], True), "another program gets its work typed in")
        self.assertNotIn("--strict-mcp-config", a["argv"])
        self.answers({}, {})
        self.file("q", ONLY)
        f = self.file("r", ONLY, {"id": "q", "title": "Q", "kind": "pipeline", "pipeline": "q", "with": {"input": "build-out"}, "gives": "q-out"}, mcp=False)
        self.job(self.run_("start", "--file", f, "x"), "done")
        self.assertEqual(["--strict-mcp-config" in x["argv"] for x in self.calls()[3:]], [True, True], "also in the pipeline that it calls")

    def test_an_agent_is_told_the_skill_of_its_step(self):
        self.job(self.begin({**ONLY, "skill": "paint:walls"}, agent("last", ["build-out"]), answers=[{}, {}]), "done")
        self.assertEqual(["paint:walls" in c["prompt"] for c in self.calls()], [True, False])

    def test_a_route_that_an_agent_decides(self):
        route = {"id": "r", "title": "R", "kind": "route", "needs": ["input"], "to": {"a bug": "x", "no": "end"}, "do": "choose"}
        id = self.begin(route, {**HOOK, "id": "x", "needs": ["input"]}, answers=[{}])
        self.until(lambda s: (self.d / "refused.txt").exists())
        self.assertIn("a bug", (self.d / "refused.txt").read_text())
        self.hand_in(0, "because", "--case", "a bug")
        self.assertEqual(self.job(id, "done")["passed"], {"r": "a bug", "x": ""})

    def test_the_service_dies_and_the_result_comes_meanwhile(self):
        id = self.begin(ONLY, answers=[{"sleep": 1}])
        self.called(1)
        self.until(lambda s: s["jobs"][0]["terms"][0])
        self.service.kill()
        self.service.wait()
        self.service = None
        time.sleep(2)
        self.serve()
        self.job(id, "done")
        self.assertEqual((len(self.calls()), len(list((self.d / "terms").glob("*")))), (1, 1))

    def test_herdr_is_away_for_a_moment(self):
        (self.d / "lost").write_text(str(time.time() + 3))
        id = self.begin(ONLY, answers=[{"sleep": 15}])
        self.called(1)
        (self.d / "lost").write_text(str(time.time() + 13))
        self.assertEqual([r["outcome"] for r in self.job(id, "done")["results"]], ["done"])

    def test_a_start_in_the_middle(self):
        id = self.begin(SPEC, OK, BUILD, TEST, answers=[GOOD], args=["--from", "build"])
        j = self.job(id, "done")
        self.assertEqual((j["from"], j["states"]), (2, ["skipped", "skipped", "done", "done"]))
        self.assertIn("make it good", self.calls()[0]["prompt"])

    def test_the_words_of_a_card(self):
        ok = {**OK, "needs": ["build-out", "review-out"], "back": {"to": "build", "max": 2}, "try": "cat a.txt"}
        id = self.begin(ONLY, REVIEW, ok, answers=[{"brief": "- old", "about": "The LED should be on."}, {"outcome": "failed", "text": "long", "summary": "The LED blinks"}, {**GOOD, "brief": "- new"}, {"brief": "- look at it"}])
        c = self.card(id)
        for words in ("The LED should be on.", "- new", "- look at it", "The LED blinks"):
            self.assertIn(words, c["brief"])
        self.assertNotIn("- old", c["brief"])
        j = self.job(id, "waiting")
        self.assertEqual((j["loop"]["why"], j["loop"]["text"], bool(j["files"])), ("The LED blinks", "long", True))
        tab = self.run_("try", id)
        self.until(lambda s: "good" in (self.d / "terms" / tab / "screen").read_text())

    def test_long_words_for_the_user_are_whole_on_the_card(self):
        words = "\n".join(f"- point {n} to decide by" for n in range(60))
        id = self.begin(ONLY, ASK, answers=[{"outcome": "ask", "summary": "Which one?", "text": words}, {"brief": words}])
        asked = self.pick(id, "reply", "the first", kind="question")
        self.assertTrue(words in asked["brief"], "a part of the question is missing")  # assertIn would print it all
        c = self.card(id)
        self.assertEqual(c["kind"], "ok")
        self.assertTrue(words in c["brief"], "a part of what the agent wrote for the user is missing")

    def test_a_question_and_a_failure_are_whole_on_the_card(self):
        ask = "Should the lamp in the hall stay on at night, or go off as soon as nobody has moved for ten minutes?"
        lines = "\n".join(f"line {i} of the log" for i in range(40))
        fails = {**HOOK, "needs": ["input"], "run": 'for i in $(seq 0 39); do echo "line $i of the log"; done; false'}
        id = self.begin(ONLY, fails, answers=[{"outcome": "ask", "summary": ask}, {}])
        self.assertEqual(self.pick(id, "reply", "off", kind="question")["ask"], ask)
        c = self.card(id)
        self.assertEqual(c["kind"], "stuck")
        self.assertTrue(lines in c["brief"], "a part of what went wrong is missing")  # assertIn would print it all

    def test_the_user_works_in_the_tab_of_the_log(self):
        id = self.begin(ONLY, TEST, {**ASK, "try": "sleep 90"}, answers=[GOOD])
        card = self.card(id)["id"]
        opened = [self.run_("log", id), self.run_("try", id)]
        self.run_("stop")
        self.until(lambda s: s["stopped"])  # so the engine knows of both tabs, as it was told before
        self.assertEqual(set(opened) - set(self.tabs()), set())
        for args in (("answer", id, card, "yes"), ("cancel", id), ("stop",), ("continue",)):
            self.assertIn("Only the user", self.run_(*args, code=1, HC_TERMINAL_ID=self.calls()[0]["term"]))
        for tab in opened:
            self.run_("continue", HC_TERMINAL_ID=tab)
            self.until(lambda s: not s["stopped"])
            self.run_("stop", HC_TERMINAL_ID=tab)
            self.until(lambda s: s["stopped"])
        self.run_("continue")
        self.run_("answer", id, card, "yes", HC_TERMINAL_ID=opened[0])
        self.job(id, "done")
        self.until(lambda s: not self.tabs())
        log = self.run_("log", id)
        self.run_("stop")
        self.until(lambda s: s["stopped"])
        self.assertEqual(self.tabs(), [log], "it is there to be read")

    def test_the_log_shows_the_last_command(self):
        first, second = ({"id": n, "title": n.title(), "kind": "check", "needs": ["input"], "gives": f"{n}-out", "run": f"echo {n.upper()}"} for n in ("first", "second"))
        id = self.begin(first, second)
        self.job(id, "done")
        screen = self.d / "terms" / self.run_("log", id) / "screen"
        self.until(lambda s: re.search("FIRST|SECOND", screen.read_text()))
        self.assertIn("SECOND", screen.read_text())
        self.assertNotIn("FIRST", screen.read_text())

    # -- the copy of the project

    SEE = {"id": "see", "title": "See", "kind": "check", "needs": ["input"], "gives": "seen", "run": "cat .env app/one/.env deps && git status --short", "else": "end"}

    def out(self, id):
        """What the steps of a job printed."""
        return "".join(f.read_text() for f in sorted((self.home / "logs" / id).glob("*")))

    def test_setup(self):
        subprocess.run(["bash", "-c", "printf '.env*\\ndeps\\n' > .gitignore; git add .gitignore; git commit -qm x; git push -q origin main; echo KEY=1 > .env; mkdir -p app/one; echo KEY=2 > app/one/.env; echo x > note"], cwd=self.repo, check=True, env=self.env)
        setup = {"copy": [".env", "app/*/.env"], "run": "test -f .env && echo ran >> deps"}
        self.file("q", self.SEE, setup=setup)
        id = self.begin(self.SEE, {"id": "q", "title": "Q", "kind": "pipeline", "pipeline": "q", "with": {"input": "input"}, "gives": "more"}, setup=setup)
        j = self.job(id, "done")
        self.assertEqual((self.out(id), self.out(j["children"]["q"])), ("KEY=1\nKEY=2\nran\n",) * 2)
        for name, setup, words in (("a", {"copy": ["none"]}, "none"), ("b", {"copy": ["note"]}, "git does not ignore note"), ("c", {"run": "echo no network; exit 4"}, "exit code 4\nno network")):
            id = self.run_("start", "--file", self.file(name, self.SEE, setup=setup), "x")
            c = self.card(id)
            self.assertEqual((c["kind"], words in c["why"]), ("stuck", True), c["why"])

    def test_the_copy_of_a_job(self):
        run = "pwd > \"$FAKE/$IN_INPUT\"; touch \"$TMPDIR/big\"; echo \"$TMPDIR\" > \"$FAKE/tmp-$IN_INPUT\"; until [ $(ls \"$FAKE\"/side-* | wc -l) -ge 2 ]; do sleep 0.05; done; git checkout -q -b \"$IN_INPUT\"; echo \"$IN_INPUT\" > a.txt; git commit -qam x"
        f = self.file("p", {**HOOK, "needs": ["input"], "run": run})
        self.settings(maxParallel=2)
        self.serve()
        for id in [self.run_("start", "--file", f, f"side-{i}") for i in (1, 2)]:
            self.job(id, "done")
        git = lambda *a: subprocess.run(["git", *a], cwd=self.repo, capture_output=True, text=True).stdout
        self.assertEqual((git("show", "side-1:a.txt", "side-2:a.txt"), git("branch", "--show-current"), git("worktree", "list").count("\n")), ("side-1\nside-2\n", "main\n", 1), "the branches stay, the copies go")
        for i in ("side-1", "tmp-side-1"):
            self.assertFalse(Path((self.d / i).read_text().strip()).exists())
        text = "$(touch hacked) `x` 'q' \"a\"\nline"
        id = self.run_("start", "--file", self.file("q", {**HOOK, "needs": ["input"], "run": "printf %s \"$IN_INPUT\"; ls"}), text)
        self.job(id, "done")
        self.assertEqual(self.out(id), text + "a.txt\n", "nothing of it is run")

    def test_many_begin_when_main_has_moved(self):
        """They share one repo, and git lets only one fetch the same branch at a time."""
        self.settings(maxParallel=6)
        fetch = "for i in 1 2 3; do git fetch -q origin; done 2> /dev/null; git show origin/main:a.txt"
        f = self.file("p", {**HOOK, "needs": ["input"], "run": fetch})
        subprocess.run(f"git clone -q {self.d}/r.git {self.d}/other", shell=True, check=True, env=self.env)
        self.serve()
        for round in ("one", "two", "three"):
            subprocess.run(f"echo {round} > a.txt; git commit -qam x; git push -q origin main", shell=True, check=True, cwd=self.d / "other", env=self.env)
            for id in [self.run_("start", "--file", f, i) for i in "abcdef"]:
                self.assertEqual([r["outcome"] for r in self.job(id, "done")["results"]], ["done"])
        subprocess.run("echo four > a.txt; git commit -qam x; git push -q origin main", shell=True, check=True, cwd=self.d / "other", env=self.env)
        lock = self.repo / ".git/refs/remotes/origin/main.lock"  # as git does while it fetches
        lock.touch()
        id = self.run_("start", "--file", f, "x")
        time.sleep(1.5)
        lock.unlink()
        self.assertEqual([r["outcome"] for r in self.job(id, "done")["results"]], ["done"], "it waits for the other one")

    def test_a_job_begins_with_what_is_on_the_remote(self):
        """Not with what the user has committed, and also when they have not fetched the news."""
        subprocess.run("git clone -q r.git other && cd other && echo new > a.txt && git commit -qam x && git push -q origin main"
                       " && cd ../shop && echo x > b.txt && git add b.txt && git commit -qm mine", shell=True, check=True, cwd=self.d, env=self.env)
        id = self.begin({**HOOK, "needs": ["input"], "run": "cat a.txt; ls"})
        self.job(id, "done")
        self.assertEqual(self.out(id), "new\na.txt\n")

    def test_unseen(self):
        f = self.file("p", ONLY)
        def see(command):
            subprocess.run(["bash", "-c", command], cwd=self.repo, check=True, capture_output=True, env=self.env)
            u = json.loads(self.run_("unseen", "--file", f))
            return u["base"], u["branch"], u["commits"], u["files"]
        self.assertEqual(see("true"), ("origin/main", "main", 0, 0))
        self.assertEqual(see("git commit -q --allow-empty -m a; git checkout -q -b mine; git commit -q --allow-empty -m b; echo new > a.txt; echo x > n"), ("origin/main", "mine", 2, 2))
        self.assertEqual(see("git push -q origin mine:main")[2:], (0, 2))
        self.assertEqual(see("git remote remove origin"), (None, "mine", 0, 2))

    # -- pipelines that call others

    CALL = {"id": "sub", "title": "Sub", "kind": "pipeline", "pipeline": "sub", "with": {"n": "input"}, "gives": "subbed"}
    N = {"inputs": {"n": "x"}}
    LAST = agent("last", ["subbed"])
    YES = {"id": "yes", "title": "Yes?", "kind": "human", "needs": ["n"], "gives": "yes-out", "ask": "Fine?"}

    def test_a_no_and_a_cancel_in_a_called_pipeline(self):
        self.file("sub", self.YES, **self.N)
        self.serve()
        for more, choice in (({"else": "last"}, "no"), ({"else": "last"}, "cancel"), ({}, "cancel")):
            with self.subTest(more=more, choice=choice):
                id = self.begin({**self.CALL, **more, "next": "last"}, self.LAST, answers=[{}])
                j = self.job(id, "waiting")
                c = self.card(j["child"])
                self.assertEqual(c["root"], id)
                self.pick(j["child"], choice, "not now")
                if not more:
                    self.assertEqual([o["choice"] for o in self.pick(id, "on")["options"]], ["on", "again", "cancel"])
                self.assertEqual(self.job(id, "done")["passed"]["last"], "")
                self.assertIn("not now", self.calls()[-1]["prompt"])

    def test_a_cancelled_job_takes_all_with_it(self):
        self.file("sub", {**ONLY, "needs": ["n"]}, **self.N)
        id = self.begin({**self.CALL, "else": "last", "next": "last"}, self.LAST, answers=[{"sleep": 90}])
        cwd = self.called(1)[0]["cwd"]
        child = self.until(lambda s: next((j["child"] for j in s["jobs"] if j["child"]), None))
        self.run_("cancel", id)
        self.job(id, "cancelled")
        self.job(child, "cancelled")
        self.until(lambda s: not self.tabs() and not Path(cwd).exists())
        self.assertEqual(len(self.calls()), 1)

    PROVE = {"id": "prove", "title": "Prove", "kind": "pipeline", "pipeline": "sub", "with": {"n": "build-out"}, "gives": "report", "back": {"to": "build", "max": 1}}

    def test_a_no_sends_the_caller_back(self):
        self.file("sub", self.YES, **self.N)
        id = self.begin(ONLY, self.PROVE, answers=[{}, {}])
        self.pick(self.job(id, "waiting")["child"], "no", "too dark")
        self.assertIn("too dark", self.called(2)[1]["prompt"])
        j = self.until(lambda s: next((j for j in s["jobs"] if j["id"] == id and j["child"] and j["status"] == "waiting"), None))
        self.pick(j["child"], "cancel")
        self.assertEqual(self.card(id)["options"][0]["choice"], "on", "a cancel does not send it back")

    def test_a_failure_in_a_called_pipeline(self):
        fails = {**HOOK, "run": "echo looked; grep -q good a.txt"}
        self.file("sub", fails, **self.N)
        id = self.begin(ONLY, self.PROVE, answers=[{}, {}, GOOD])
        self.pick(id, "again", kind="stuck")
        j = self.job(id, "done")
        self.assertEqual((len(self.calls()), j["passed"], len([x for x in self.state()["jobs"] if x["parent"] == id])), (3, {"build": "", "prove": ""}, 4))
        self.assertIn("looked", self.calls()[1]["prompt"])
        id = self.begin(ONLY, {k: v for k, v in self.PROVE.items() if k != "back"}, answers=[{}])
        self.assertEqual(self.card(self.job(id, "waiting")["child"])["kind"], "stuck", "without a way back it is a card there")

    def test_the_last_result_of_a_called_pipeline(self):
        step = lambda id, says: {**HOOK, "id": id, "gives": id + "-out", "run": f"echo {says}"}
        self.file("sub", step("one", "FIRST"), step("two", "SECOND"), **self.N)
        self.job(self.begin(self.CALL, self.LAST, answers=[{}]), "done")
        prompt = self.calls()[0]["prompt"]
        self.assertEqual(("SECOND" in prompt, "FIRST" in prompt), (True, False), "without `gives` it is the result of the last step")

    def test_a_long_output_of_a_command_reaches_the_next_step(self):
        lines = lambda n: "\n".join(f"line {i} of the log" for i in range(n))
        look = lambda n: {**HOOK, "run": f'for i in $(seq 0 {n - 1}); do echo "line $i of the log"; done'}
        self.file("sub", look(150), **self.N)
        id = self.begin({**look(150), "needs": ["input"]}, agent("a", ["seen"]),
                        {**look(20000), "id": "much", "gives": "much-out", "needs": ["input"]}, agent("b", ["much-out"]),
                        self.CALL, self.LAST, answers=[{}, {}, {}])
        self.job(id, "done")
        a, b, c = [x["prompt"] for x in self.calls()]
        self.assertTrue(lines(150) in a, "a part of a short log is missing")  # assertIn would print it all
        self.assertTrue(all(f"line {n} of the log\n" in b for n in (0, 19999)), "of a very long log the beginning or the end is missing")
        self.assertTrue(lines(150) in c, "a part of what a called pipeline gave is missing")

    def test_a_card_shows_what_a_called_pipeline_wrote_for_the_user(self):
        self.file("sub", {**ONLY, "needs": ["n"]}, **self.N)
        id = self.begin(self.CALL, {**ASK, "needs": ["subbed"]}, answers=[{"about": "The LED should be on.", "brief": "- look at the lamp"}])
        brief = self.card(id)["brief"]
        for words in ("The LED should be on.", "- look at the lamp"):
            self.assertIn(words, brief)

    def test_agents_of_a_called_pipeline_get_the_tmpdir_of_the_job(self):
        make = lambda name: {"sh": f"mktemp -d \"$TMPDIR/x.XXXXXX\" > \"$FAKE/{name}\""}  # on a Mac `mktemp -d` alone does not look at TMPDIR
        self.file("sub", {**ONLY, "needs": ["n"]}, **self.N)
        self.job(self.begin(ONLY, self.CALL, answers=[make("tmp-a"), make("tmp-b")]), "done")
        a, b = [(self.d / name).read_text().strip() for name in ("tmp-a", "tmp-b")]
        self.assertTrue(a and b, "each agent could make a folder there")
        self.assertEqual(Path(a).parent, Path(b).parent)
        self.assertEqual([Path(x).exists() for x in (a, b)], [False, False], "they go with the job")

    def test_a_restart_inside_a_called_pipeline(self):
        self.file("sub", {**ONLY, "needs": ["n"]}, **self.N)
        id = self.begin(self.CALL, self.LAST, answers=[{"sleep": 2, "text": "FROM BELOW"}, {}])
        self.at_work()
        self.leave()
        self.serve()
        self.job(id, "done")
        self.assertEqual((len(self.calls()), "FROM BELOW" in self.calls()[1]["prompt"], len({c["cwd"] for c in self.calls()})), (2, True, 1))

    def test_a_called_pipeline_is_as_old_as_the_job_that_called_it(self):
        self.settings(maxParallel=1)
        self.file("sub", {**HOOK, "run": 'echo "sub $IN_N" >> "$FAKE/log"'}, **self.N)
        f = self.file("p", {**HOOK, "id": "work", "title": "Work", "needs": ["input"], "run": f'echo "work $IN_INPUT" >> "$FAKE/log"; {self.HOLD}'}, self.CALL)
        self.serve()
        a = self.run_("start", "--file", f, "a")
        self.job(a, "working")
        b = self.run_("start", "--file", f, "b")
        self.job(b, "queued")
        (self.d / "go").touch()
        for id in (a, b):
            self.job(id, "done")
        self.assertEqual((self.d / "log").read_text().splitlines(), ["work a", "sub a", "work b", "sub b"], "what was started first is finished first")

    def test_a_way_that_is_not_decided(self):
        route = {"id": "r", "title": "R", "kind": "route", "needs": ["input"], "to": {"1": "a", "2": "b"}, "run": "until [ -e \"$FAKE/go\" ]; do sleep 0.05; done; echo 2"}
        step = lambda id, **kw: {**HOOK, "id": id, "title": id.upper(), "needs": ["input"], "gives": id + "-out", **kw}
        id = self.begin(route, step("a", next="c"), step("b", next="c"), step("c"))
        self.assertEqual(self.job(id, "working")["line"], [0, "A / B", 3])
        (self.d / "go").touch()
        self.assertEqual(self.job(id, "done")["line"], [0, 2, 3])

    def test_going_back_takes_the_later_results_away(self):
        route = {"id": "r", "title": "R", "kind": "route", "needs": ["input"], "to": {"1": "x", "2": "j"}, "run": "[ ! -e mark ] || { echo 2; exit; }; touch mark; echo 1"}
        id = self.begin(route, {**HOOK, "id": "x", "needs": ["input"], "gives": "old", "run": "echo old", "next": "j"},
                        {**HOOK, "id": "j", "needs": ["old"], "gives": "new", "run": "[ -z \"$IN_OLD\" ]", "back": {"to": "r", "max": 1}})
        self.assertEqual(self.job(id, "done", "waiting")["passed"], {"r": "2", "j": ""})

    # -- one at a time

    HOLD = 'while [ ! -e "$FAKE/go" ]; do sleep 0.05; done'

    def line_up(self, run, n, **more):
        self.settings(maxParallel=3)
        self.file("sub", {**HOOK, "run": run}, single=True, on=[{"when": "ended", "title": "Down", "run": "sleep 1.5; echo down >> \"$FAKE/log\""}], **self.N)
        f = self.file("p", self.CALL)
        self.serve()
        return [self.run_("start", "--file", f, f"job {i}") for i in range(n)]

    def subs(self, *status):
        return [j for j in self.state()["jobs"] if j["parent"] and j["status"] in status]

    def test_single_lets_the_next_one_in_after_the_last_commands(self):
        ids = self.line_up('echo in >> "$FAKE/log"; sleep 0.2; echo out >> "$FAKE/log"', 3)
        for id in ids:
            self.job(id, "done")
        self.until(lambda s: (self.d / "log").read_text().count("down") == 3)
        self.assertEqual((self.d / "log").read_text().split(), ["in", "out", "down"] * 3)

    def test_the_line_of_a_single_pipeline(self):
        self.line_up(self.HOLD, 3)
        self.until(lambda s: (len(self.subs("working")), len(self.subs("queued"))) == (1, 2))
        self.leave()
        self.serve()
        self.run_("cancel", self.subs("queued")[0]["parent"])
        self.until(lambda s: (len(self.subs("working")), len(self.subs("queued")), len(self.subs("cancelled"))) == (1, 1, 1))
        time.sleep(1.5)
        self.assertEqual(len(self.subs("working")), 1, "also after a restart")
        (self.d / "go").touch()
        self.until(lambda s: len(self.subs("done")) == 2 and (self.d / "log").read_text() == "down\n" * 2)  # none by the one that was never in

    def test_single_keeps_its_place_while_it_waits_for_the_user(self):
        f = self.file("p", {**self.YES, "needs": ["input"]}, single=True)
        self.serve()
        a, b = self.run_("start", "--file", f, "a"), self.run_("start", "--file", f, "b")
        self.card(a)
        self.job(b, "queued")
        time.sleep(1.5)
        self.assertEqual(self.job(b, "queued")["states"], ["next"])
        self.pick(a, "yes")
        self.card(b)

    def test_single_pipelines_of_two_projects_do_not_wait_for_each_other(self):
        f = self.file("deploy", {**self.YES, "needs": ["input"]}, single=True)
        shutil.copytree(self.repo, self.d / "bakery")
        self.serve()
        a, b = self.run_("start", "--file", f, "a"), self.run_("start", "--file", self.d / "bakery/.pipeflows/deploy.json", "b")
        self.card(a)
        self.card(b)
        s = self.state()
        self.assertEqual({(c["job"], c["project"]) for c in s["cards"]}, {(a, "shop"), (b, "bakery")}, "the first still waits for its answer")

    # -- beside the work, hooks and timers

    def test_commands_beside_the_work(self):
        self.file("sub", self.YES, **self.N)
        say = lambda when, **kw: {"when": when, "title": when, "needs": ["input"], "run": 'echo "$EVENT_PIPELINE:$IN_INPUT:$EVENT_TEXT" >> "$FAKE/' + when + '"', **kw}
        id = self.begin(self.CALL, self.LAST, on=[*map(say, ("started", "waiting", "done", "ended")), {"when": "waiting", "title": "Bad", "run": "echo oh no; false"}, {"when": "done", "hook": "sub", "with": {"n": "input"}}], text="hi")
        self.until(lambda s: any("oh no" in e["text"] and e["level"] == "back" for e in s["feed"]))
        self.assertEqual(self.job(id, "waiting")["status"], "waiting", "a failure there holds nothing up")
        self.run_("cancel", id)
        self.job(id, "cancelled")
        self.until(lambda s: (self.d / "ended").exists())
        self.assertEqual([(self.d / w).read_text() if (self.d / w).exists() else "" for w in ("started", "waiting", "done", "ended")], ["p:hi:Sub\n", "p:hi:Fine?\n", "", "p:hi:cancelled\n"])
        ask = self.begin({**self.YES, "needs": ["input"]}, on=[say("done"), say("back")])
        self.pick(ask, "no")
        self.job(ask, "done")
        time.sleep(1.5)
        self.assertEqual(((self.d / "done").exists(), [j["pipeline"] for j in self.state()["jobs"] if not j["parent"]]), (False, ["p", "p"]), "a no at the end is not done, and no hook was pulled")

    def test_two_pipelines_go_round_by_hooks(self):
        step = {**HOOK, "needs": ["input"], "run": "echo $(($(echo \"$IN_INPUT\" | tail -1) + 1))"}
        self.file("build", step, hook="found", on=[{"when": "done", "hook": "measured", "with": {"input": "seen"}}])
        self.file("find", step, hook="measured", on=[{"when": "done", "hook": "found", "with": {"input": "seen"}}])
        self.serve()
        self.run_("hook", "found", "--set", "input=1")
        self.until(lambda s: len(s["jobs"]) >= 4)
        self.assertEqual([j["pipeline"] for j in self.state()["jobs"]][-4:], ["find", "build", "find", "build"])
        self.run_("stop")

    def test_a_hook_from_another_worktree(self):
        self.file("docs", {**HOOK, "needs": ["input"], "run": "printf %s \"$IN_INPUT\" > \"$FAKE/got\""})
        subprocess.run(["git", "worktree", "add", "-q", "--detach", self.d / "tree"], cwd=self.repo, check=True)
        self.serve()
        self.run_("hook", "docs", "--repo", self.d / "tree", "--set", "input=a=b", GIT_DIR="/nowhere")
        self.until(lambda s: (self.d / "got").exists() and (self.d / "got").read_text() == "a=b")

    def timer(self, what="on", **timer):
        self.run_("timer-save", "--file", self.repo / ".pipeflows/timers.json", what, json.dumps(timer))

    def test_a_look_that_finds_nothing_leaves_nothing(self):
        self.file("found", {**HOOK, "needs": ["input"]})
        self.file("look", {**HOOK, "needs": ["input"], "run": 'touch "$FAKE/looked"; [ ! -e "$FAKE/new" ] || pipeflows hook found --set input=7 --title Seven'})
        self.file("fails", {**HOOK, "needs": ["input"], "run": "false"})
        # `pipeflows` on the PATH of a command is that of the engine; here it is this one.
        self.env["PATH"] = f"{self.home}:{self.env['PATH']}"
        self.serve()
        self.timer(every="2h", hook="look")
        self.until(lambda s: (self.d / "looked").exists() and not s["jobs"] and s["timetable"][0]["last"])
        self.until(lambda s: not list((self.home / "logs").glob("*")))
        self.assertEqual([e for e in self.state()["feed"] if e["job"]], [])
        (self.d / "new").touch()
        self.timer(every="3h", hook="look")
        self.until(lambda s: any(j["title"] == "Seven" and j["status"] == "done" for j in s["jobs"]))
        self.timer(every="4h", hook="fails")
        self.until(lambda s: s["cards"])
        time.sleep(4)
        self.assertEqual(sorted(j["pipeline"] for j in self.state()["jobs"]), ["fails", "found", "look"])

    def due(self, *ids):
        """Lets these timers with `every` be due once more, and waits until they have pulled."""
        last = lambda s: {t["id"]: t["last"] for t in s["timetable"] if t["id"] in ids}
        before = last(self.state())
        for on in (False, True):
            for id in ids:
                self.run_("timer", id, "on" if on else "off")
            self.until(lambda s: all(t["on"] == on for t in s["timetable"] if t["id"] in ids))
        return self.until(lambda s: s if all(t != before[id] for id, t in last(s).items()) else None)

    def look(self, word):
        """A pipeline that writes down how it ran, and then holds its place."""
        step = {**HOOK, "title": word, "run": f'echo "{word} $IN_N" >> "$FAKE/log"; {self.HOLD}'}
        return self.file("look", step, single=True, hook="tick", **self.N)

    @staticmethod
    def in_line(s):
        """The jobs of it that have not begun, the oldest first: what each is called, and its step."""
        return [(j["title"], *j["steps"]) for j in reversed(s["jobs"]) if j["pipeline"] == "look" and j["status"] == "queued"]

    def hold_up(self):
        """One job of it holds its place, and two timers have pulled. Returns their ids."""
        self.settings(maxParallel=3)
        f = self.look("Old")
        self.serve()
        self.job(self.run_("start", "--file", f, "first"), "working")
        ids = []
        for every, n in (("2h", "a"), ("3h", "b")):
            self.timer(every=every, hook="tick", **{"with": {"n": n, "more": every}})
            ids.append(self.until(lambda s: next((t["id"] for t in s["timetable"] if t["every"] == every and t["last"]), None)))
        self.assertEqual(self.in_line(self.state()), [("a", "Old"), ("b", "Old")], "two timers with different inputs, two jobs")
        return f, *ids

    def test_one_job_of_a_timer_in_line_is_enough(self):
        self.file("other", {**HOOK, "run": 'echo x >> "$FAKE/other"; false', "else": "end"}, hook="tick", **self.N)
        f, a, b = self.hold_up()
        told = lambda s: [e["text"] for e in s["feed"] if "look" in e["text"] or "nothing" in e["text"]]
        before = told(self.state())
        for _ in range(3):
            s = self.due(a, b)
            self.assertEqual(self.in_line(s), [("a", "Old"), ("b", "Old")])
        self.assertTrue(all(t["next"] > t["last"] + 7000 for t in s["timetable"]), "a skipped time counts as pulled")
        self.assertEqual(told(s), before)
        self.until(lambda s: (self.d / "other").read_text().count("x") == 8)  # another one that listens is not in line
        self.run_("hook", "look", "--set", "n=a")
        self.run_("start", "--file", f, "a")
        self.until(lambda s: [n for n, _ in self.in_line(s)] == ["a", "b", "a", "a"])  # only timers skip

    def test_a_job_of_a_timer_in_line_runs_as_its_file_is_now(self):
        f, a, b = self.hold_up()
        self.run_("start", "--file", f, "user")
        self.until(lambda s: len(self.in_line(s)) == 3)
        f.write_text(json.dumps({"name": "look", "hook": "tick"}))
        self.assertEqual(self.in_line(self.due(a, b)), [("a", "Old"), ("b", "Old"), ("user", "Old")], "it is not valid now")
        self.look("New")
        self.assertEqual(self.in_line(self.due(a)), [("a", "New"), ("b", "Old"), ("user", "Old")])
        self.look("Newer")  # no timer is due after this
        (self.d / "go").touch()
        self.until(lambda s: (self.d / "log").read_text().splitlines() == ["Old first", "Newer a", "Newer b", "Old user"])

    def test_the_list_of_the_timers(self):
        import datetime as dt
        file = self.repo / ".pipeflows/timers.json"
        self.file("p", {**HOOK, "needs": ["input"]})
        self.serve()
        self.run_("stop")
        self.until(lambda s: s["stopped"])
        now = dt.datetime.now()
        day = lambda n: ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][(now + dt.timedelta(days=n)).weekday()]
        at = lambda n, h, m=0: (now + dt.timedelta(days=n)).replace(hour=h, minute=m, second=0, microsecond=0).timestamp()
        due = {}
        for t, next_ in (({"at": "00:00"}, at(1, 0)), ({"at": ["23:59", "00:00"], "days": [day(1)]}, at(1, 0)), ({"at": "12:30", "days": [day(3), day(5)]}, at(3, 12, 30)), ({"at": "00:00", "days": [day(0)]}, at(7, 0))):
            self.timer(hook="p", **t)
            due[json.dumps(t)] = next_
        shown = self.until(lambda s: s["timetable"] if len(s["timetable"]) == 4 and all(t["on"] for t in s["timetable"]) else None)
        self.assertEqual({json.dumps({k: t[k] for k in ("at", "days") if k in t}): t["next"] for t in shown}, due)
        for bad in ({"at": "00:00", "hook": "p"}, {"at": "9", "hook": "p"}, {"every": "1h"}):
            self.assertTrue(self.run_("timer-save", "--file", file, "on", json.dumps(bad), code=1))
        all_ = json.loads(file.read_text())
        file.write_text(json.dumps([{**all_[0], "at": "01:00"}, *all_[1:]]))
        self.until(lambda s: [t["on"] for t in s["timetable"]] == [False, True, True, True])  # changed by hand: off
        file.write_text("{")
        self.run_("timer-save", "--file", file, "on", '{"every": "9h", "hook": "p"}', code=1)
        self.assertEqual(file.read_text(), "{", "a list with a mistake is left as it is")
        self.assertEqual(self.state()["jobs"], [])

    @unittest.skipUnless(os.environ.get("SLOW"), "takes more than a minute: SLOW=1")
    def test_a_timer_makes_up_once_for_what_it_missed(self):
        self.file("p", {**HOOK, "needs": ["input"], "run": "echo x >> \"$FAKE/log\"; false", "else": "end"})
        count = lambda: (self.d / "log").read_text().count("x") if (self.d / "log").exists() else 0
        self.serve()
        self.timer(every="1m", hook="p")
        self.until(lambda s: count() == 1)
        self.leave()
        time.sleep(62)
        self.serve()
        self.until(lambda s: count() == 2, 40)  # the next regular time comes about 57 seconds from here, and must not be taken for the missed one
        time.sleep(3)
        self.assertEqual(count(), 2)

    def test_a_timer_only_at_some_hours(self):
        import datetime as dt
        self.file("p", {**HOOK, "needs": ["input"], "run": "echo \"$IN_INPUT\" >> \"$FAKE/log\""})
        self.serve()
        moment = dt.datetime.now()
        if moment.minute == 59:
            time.sleep(61 - moment.second)  # the hour must not end meanwhile
            moment = dt.datetime.now()
        hour = lambda n: (moment + dt.timedelta(hours=n)).strftime("%H:00")
        self.timer(every="1h", between=[hour(2), hour(4)], hook="p", **{"with": {"input": "later"}})
        self.timer(every="1h", between=[hour(0), hour(1)], hook="p", **{"with": {"input": "now"}})
        self.until(lambda s: (self.d / "log").exists())
        time.sleep(2)
        self.assertEqual((self.d / "log").read_text(), "now\n")
        later, now = self.state()["timetable"]
        opens = lambda n: (moment.replace(minute=0, second=0, microsecond=0) + dt.timedelta(hours=n)).timestamp()
        self.assertEqual((later["between"], later["next"]), ([hour(2), hour(4)], opens(2)))
        self.assertFalse(later["last"], "it has not pulled yet")
        self.assertEqual(now["next"], opens(24), "an hour later its hours are over")
        self.run_("timer-save", "--file", self.repo / ".pipeflows/timers.json", "on", json.dumps({"at": "09:00", "between": ["09:00", "10:00"], "hook": "p"}), code=1)

    # -- numbers and the past

    def test_the_price(self):
        id = self.begin(ONLY, REVIEW, answers=[{"usd": 3, "written": 300}, {"outcome": "failed", "summary": "It blinks", "usd": 1, "written": 10}, {"usd": 4, "written": 100}, {"usd": 1, "written": 30}])
        f = self.job(id, "done")["file"]
        n = json.loads(self.run_("numbers", "--file", f, "--json"))
        build, review = n["steps"]
        self.assertEqual((n["usd"], n["priced"], build["usd"], build["written"], build["models"], review["usd"], review["back"], review["whys"][0]["why"]), (6, 1, 4, 400, ["claude-x"], 2, 1, "It blinks"))
        self.assertAlmostEqual(build["share"], 4 / 6)

    def test_the_numbers_are_about_the_newest_jobs(self):
        f = self.file("p", {**HOOK, "needs": ["input"]},
                      {"id": "test", "title": "Test", "kind": "check", "needs": ["seen"], "gives": "tested", "run": "[ -e again ] || { touch again; exit 1; }", "back": {"to": "s", "max": 1}})
        self.serve()
        for title in "abcd":  # one after the other, so that it is sure which is the newest
            self.job(self.run_("start", "--file", f, title), "done")
        def numbers(*last):
            n = json.loads(self.run_("numbers", "--file", f, *last, "--json"))
            return n["jobs"], [w["title"] for w in n["steps"][1]["whys"]]
        self.assertEqual(numbers("--last", 1), (1, ["d"]))
        self.assertEqual(numbers(), (4, ["d", "c", "b"]))

    def test_the_past_comes_in_parts(self):
        f = self.file("p", {**HOOK, "needs": ["input"]})
        self.serve()
        ids = [self.run_("start", "--file", f, i) for i in "abc"]
        for id in ids:
            self.job(id, "done")
        past = lambda n: json.loads(self.run_("past", "shop", n))
        self.assertEqual((len(past(2)["jobs"]), past(2)["more"], {j["id"] for j in past(3)["jobs"]}, past(3)["more"], past(1)["jobs"][0]["id"] in ids), (2, True, set(ids), False, True))
        self.assertEqual(json.loads(self.run_("past", "nothing", 5)), {"jobs": [], "more": False})


if __name__ == "__main__":
    unittest.main()
