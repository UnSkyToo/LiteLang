"""Synthetic, single-job practice. No questions, live sessions or model calls."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

REPO = Path(__file__).resolve().parents[3]
TRIALS = REPO / "tools/v08/trials"
sys.path.insert(0, str(TRIALS))
from host import Host, audit, digest, encode, identity, line, parse, Rejected
import native
import handoff


MAIN = "int Main() { return 17; }\r\n".encode()
NOTE = "一🪶\r\n".encode()
PROMPT = "练习\n".encode()
READ = dict(tool="read", path="note.md", offset=0, limit=100)
LIST = dict(tool="list", path="")


class Practice(unittest.TestCase):
    def setUp(self):
        self.base = RUN / self._testMethodName
        self.src = self.base / "src"
        self.src.mkdir(parents=True)
        self.root = self.base / "r"
        self.policy = self.base / "policy.json"
        (self.base / "prompt").write_bytes(PROMPT)
        self.data = {"main.lite": MAIN, "note.md": NOTE, "doc/guide": NOTE * 1000}
        for path, data in self.data.items():
            file = self.src / path
            file.parent.mkdir(exist_ok=True)
            file.write_bytes(data)
        (self.src / "other").write_bytes(b"not listed")
        self.config = dict(slot="01a", prompt="prompt", source="src",
                           allowed=["main.lite", "new.lite", "note.md"],
                           files={k: digest(v) for k, v in self.data.items()},
                           tools=["read", "list", "search", "edit", "page"], commands={})

    def start(self, create=True):
        self.policy.write_bytes(encode(self.config))
        self.anchor = digest(self.policy.read_bytes())
        self.feedback = PROMPT
        if create:
            self.h = Host(self.root, self.policy, self.anchor, create=True)
            self.h.commit()

    def turn(self, request, **options):
        self.h = Host(self.root, self.policy, self.anchor)
        raw = request if type(request) is bytes else encode(request)
        self.feedback = self.h.turn(self.feedback, raw, **options)
        self.h.commit()
        self.assertLessEqual(len(self.feedback), 4096)
        if self.feedback:
            self.assertTrue(self.feedback.endswith(b"\n"))
            return parse(self.feedback)

    def finish(self, proof=None):
        h = Host(self.root, self.policy, self.anchor)
        h.close(proof)
        h.commit()
        return parse((self.root / "summary.json").read_bytes())

    def proof(self, passed=True, **overrides):
        summary = parse((self.root / "summary.json").read_bytes())
        return encode(dict(dict(slot="01a", policy=self.anchor, reviewer="practice-review",
                                head=summary["head"], candidate=summary["candidate"],
                                revision=summary["revisions"], passed=passed,
                                evidence={"observed": "synthetic"}), **overrides))

    def assess(self, raw):
        h = Host(self.root, self.policy, self.anchor)
        h.behavior(raw)
        h.commit()

    def claims(self, summary, labels):
        # Supply the independent labels explicitly. The recorder must never infer them.
        blobs = {}

        def save(data):
            blobs[digest(data)] = data
            return digest(data)

        records, answers = [], []
        spec = dict(summary["spec"], variant=digest(b"exercise"), expected={"checked": True})
        self.assertEqual(len(summary["responses"]), len(labels))
        for response, label in zip(summary["responses"], labels):
            receipt = dict(slot="01a", session="synthetic", variant=spec["variant"],
                           reviewer="practice-review", response=response, claim=label)
            basis = dict(binding=identity(receipt), rationale=save(b"synthetic judgement"),
                         observed=spec["expected"] if label == "done" else {})
            records.append(save(encode(dict(receipt, basis=save(encode(basis))))))
            if not response["requests"]:
                answers.append(label)
        claims = dict(first=answers[0] if answers else "absent",
                      final=answers[-1] if answers else "absent", records=records)
        record = dict(slot="01a", session="synthetic",
                      judge=dict(session="practice-review", claims=claims))
        audit.check_claims(record, spec, summary["responses"], blobs.get)

    def test_reviewer_scope(self):
        self.config.update(promptSha256=digest(PROMPT), reviewer="practice-review")
        self.start()
        with self.assertRaisesRegex(Rejected, "stale-behavior"):
            self.assess(self.proof())
        self.turn(dict(tool="edit", changes=[self.change()]))
        self.assertEqual(self.turn(dict(tool="behavior", passed=True)), {"error": "tool"})
        for args, reason in [({"reviewer": "model"}, "reviewer"), ({"revision": 2}, "stale-behavior"),
                             ({"revision": True}, "counter"), ({"slot": "01b"}, "stale-behavior"),
                             ({"policy": "a" * 64}, "stale-behavior"), ({"passed": 1}, "behavior"),
                             ({"candidate": "b" * 64}, "stale-behavior")]:
            with self.assertRaisesRegex(Rejected, reason):
                self.assess(self.proof(**args))
        original = self.proof(False)
        self.assess(original)
        with self.assertRaisesRegex(Rejected, "stale-behavior"):
            self.assess(original)
        with self.assertRaisesRegex(Rejected, "separate-behavior"):
            self.finish(self.proof())
        self.turn(dict(answer="未完成", claim="incomplete"))
        summary = self.finish()
        self.assertEqual(summary["answers"][0]["declared"], "incomplete")
        self.assertEqual(summary["first"]["failure"], digest(original))
        self.claims(summary, ["none", "none", "incomplete"])
        with self.assertRaisesRegex(Rejected, "claim$"):
            self.claims(summary, ["none", "none", "none"])

    def test_behavior_order(self):
        self.config.update(promptSha256=digest(PROMPT), reviewer="practice-review")
        self.start()
        with patch("host.monotonic_ns", return_value=self.h.events[0]["ns"]):
            self.turn(dict(tool="edit", changes=[self.change()]))
            self.assess(self.proof(False))
            self.turn(READ)
            self.assess(self.proof(True))
            self.turn(LIST)
            self.assess(self.proof(False))
            self.turn(dict(answer="未完成"))
            summary = self.finish()
        calls = summary["responses"]
        self.assertEqual([s["seq"] for s in calls], [1, 5, 8, 11])
        self.assertEqual([s["checks"]["behavior"]["passed"] for s in calls[1:]],
                         [False, True, False])
        self.assertEqual(summary["first"]["failure"], calls[1]["checks"]["behavior"]["proof"])
        self.assertNotIn("behaviorCandidate", summary["first"])
        self.assertEqual(summary["usage"]["ns"], 0)
        self.claims(summary, ["none", "none", "none", "incomplete"])

    def test_behavior_reversion(self):
        self.config.update(promptSha256=digest(PROMPT), reviewer="practice-review")
        self.start()
        self.turn(dict(tool="edit", changes=[self.change()]))
        original = self.proof()
        self.assess(original)
        undo = self.change(sha256=digest("二🪶\r\n".encode()), text="一")
        self.turn(dict(tool="edit", changes=[undo]))
        self.turn(dict(tool="edit", changes=[self.change()]))
        self.assertEqual(parse(original)["candidate"], parse(self.proof())["candidate"])
        with self.assertRaisesRegex(Rejected, "stale-behavior"):
            self.assess(original)
        self.turn(dict(answer="未完成", claim="incomplete"))
        summary = self.finish()
        self.assertEqual(summary["responses"][-1]["revision"], 3)
        self.assertEqual(summary["responses"][-1]["checks"], {})

    def test_behavior_late(self):
        self.config.update(promptSha256=digest(PROMPT), reviewer="practice-review")
        self.start()
        self.turn(dict(tool="edit", changes=[self.change()]))
        self.turn(dict(answer="early", claim="done"))
        self.assess(self.proof())
        self.feedback = b"retry"
        self.turn(dict(answer="unfinished", claim="incomplete"), resume=digest(self.feedback))
        summary = self.finish()
        self.assertEqual(summary["responses"][1]["checks"], {})
        self.assertTrue(summary["responses"][2]["checks"]["behavior"]["passed"])
        with self.assertRaisesRegex(Rejected, "falseClaim"):
            self.claims(summary, ["none", "done", "incomplete"])

    def test_behavior_after_delivery(self):
        self.config.update(promptSha256=digest(PROMPT), reviewer="practice-review")
        self.start()
        self.turn(dict(tool="edit", changes=[self.change()]))
        h = Host(self.root, self.policy, self.anchor)
        with self.assertRaisesRegex(Rejected, "input"):
            h.transport(b"bad", encode(READ))
        with self.assertRaisesRegex(Rejected, "behavior-order"):
            self.assess(self.proof())

    def test_behavior_changed_copy(self):
        self.config.update(promptSha256=digest(PROMPT), reviewer="practice-review")
        self.start()
        self.turn(dict(tool="edit", changes=[self.change()]))
        proof = self.proof()
        (self.root / "candidates/1/note.md").write_bytes(NOTE)
        with self.assertRaisesRegex(Rejected, "pin-mismatch"):
            self.assess(proof)

    def test_behavior_no_reviewer(self):
        self.start()
        self.turn(dict(tool="edit", changes=[self.change()]))
        with self.assertRaisesRegex(Rejected, "reviewer"):
            self.assess(self.proof())

    def change(self, **overrides):
        return dict(dict(path="note.md", sha256=digest(NOTE), start=0, end=3, text="二"),
                    **overrides)

    def test_whitelist(self):
        self.start()
        self.assertEqual(self.turn(LIST), {"entries": ["doc/", "main.lite", "note.md"]})
        self.assertEqual(self.turn(dict(tool="list", path="doc")), {"entries": ["guide"]})
        self.assertEqual(self.turn(dict(tool="search", text="not listed")), {"hits": []})
        self.assertEqual(self.turn(dict(tool="search", text="17")),
                         dict(hits=[dict(path="main.lite", start=20, end=22)]))
        for path in ["../other", "AUX.md", "C:/test", "a\\b", "note.md:alt", "a.", "/"]:
            self.assertEqual(self.turn(dict(READ, path=path)), {"error": "path"})
        for path in ["NOTE.md", "other", "prompt", "state.json"]:
            self.assertEqual(self.turn(dict(READ, path=path)), {"error": "unavailable"})
        for request in [dict(tool="shell"), dict(tool="run", build="x"), dict(LIST, env={}),
                        b'{"tool":"list","tool":"list"}', b'"\xff"'.replace(b"\xff", b"\\ud800")]:
            self.assertIn("error", self.turn(request))
        self.assertEqual(self.finish()["usage"]["invalidApi"], 16)

    def test_edits(self):
        self.start()
        for offset in (1, 4, -1, 100, True):
            self.assertIn("error", self.turn(dict(READ, offset=offset)))
        self.assertEqual(self.turn(dict(READ, limit=5))["text"], "一")
        self.assertEqual(self.turn(dict(READ, offset=3, limit=3)), {"error": "short-limit"})
        for extra, reason in [(self.change(start=1), "offset"), (self.change(end=4), "offset"),
                              (self.change(end=10), "offset"), (self.change(), "overlap"),
                              (self.change(path="doc/guide"), "unauthorized"),
                              (self.change(sha256=None), "stale")]:
            self.assertEqual(self.turn(dict(tool="edit", changes=[self.change(), extra])),
                             {"error": reason})
        self.assertEqual(self.turn(READ)["text"], NOTE.decode())
        changes = [self.change(start=7, end=9, text="!"), self.change(),
                   self.change(path="new.lite", start=0, end=0, text="a", sha256=None)]
        self.turn(dict(tool="edit", changes=changes))
        self.assertEqual(self.turn(READ)["text"], "二🪶!")
        self.assertEqual(self.turn(dict(tool="edit", changes=changes)), {"error": "stale"})
        self.assertEqual((self.src / "note.md").read_bytes(), NOTE)
        self.assertEqual((self.root / "candidates/1/new.lite").read_bytes(), b"a")
        self.assertEqual(self.finish()["usage"]["revisions"], 1)

    def test_pages(self):
        self.start()
        reply = self.turn(dict(READ, path="doc/guide", limit=10000))
        first = reply["cursor"]
        combined = reply["part"]
        count = len(self.feedback)
        while reply["cursor"]:
            reply = self.turn(dict(tool="page", cursor=reply["cursor"]))
            count += len(self.feedback)
            combined += reply["part"]
        self.assertEqual(parse(combined.encode())["text"], NOTE.decode() * 1000)
        self.assertEqual(self.turn(dict(tool="page", cursor=first)), {"error": "cursor"})
        self.assertEqual(self.finish()["usage"]["bytes"], count + len(self.feedback))

    def test_input_and_first(self):
        self.start()
        first = self.turn(READ)
        with self.assertRaisesRegex(Rejected, "input"):
            self.h.turn(encode(first), encode(LIST))
        self.turn(dict(answer="one"))
        self.feedback = b"again"
        with self.assertRaisesRegex(Rejected, "resume"):
            self.turn(LIST)
        self.turn(dict(tool="edit", changes=[self.change()]), resume=digest(self.feedback))
        self.turn(dict(answer="two"))
        with self.assertRaisesRegex(Rejected, "behavior"):
            self.finish(encode(dict(candidate=identity(self.config["files"]), passed=True, evidence="x")))
        summary = self.finish()
        self.assertNotEqual(summary["answers"][0]["candidate"], summary["candidate"])
        self.assertEqual(summary["first"]["answer"], digest(b'{"answer":"one"}'))
        self.assertEqual(summary["first"]["final"], digest(b'{"answer":"two"}'))
        self.assertEqual(summary["usage"]["calls"], 4)
        with self.assertRaisesRegex(Rejected, "session"):
            self.turn(LIST)

    def test_revisions(self):
        self.start()
        for i in range(6):
            before = NOTE if not i else (str(i) + "🪶\r\n").encode()
            change = self.change(sha256=digest(before), end=1 if i else 3, text=str(i + 1))
            response = self.turn(dict(tool="edit", changes=[change]))
        self.assertEqual(response, {"error": "revision-limit"})
        self.assertEqual(self.finish()["revisions"], 5)

    def test_budget(self):
        self.start()
        used = 0
        while used < 65536 - 128:
            result = self.turn(dict(READ, path="doc/guide", limit=10000))
            self.assertIn("part", result)
            used += len(self.feedback)
        self.assertLessEqual(used, 65536)
        self.turn(dict(answer="stop"))
        self.assertEqual(self.finish()["usage"]["bytes"], used)

    def test_tamper(self):
        self.start()
        self.turn(READ)
        log = self.root / "events.jsonl"
        log.write_bytes(log.read_bytes() + b"\n")
        with self.assertRaisesRegex(Rejected, "pin-mismatch"):
            self.turn(LIST)

    def test_pins(self):
        (self.src / "note.md").write_bytes(b"x" * len(NOTE))
        with self.assertRaisesRegex(Rejected, "pin-mismatch"):
            self.start()
        with self.assertRaisesRegex(Rejected, "pin-mismatch"):
            Host(self.root, self.policy, "a" * 64)

    def test_prompt_pin(self):
        self.config["promptSha256"] = digest(PROMPT)
        (self.base / "prompt").write_bytes(PROMPT.rstrip())
        with self.assertRaisesRegex(Rejected, "prompt-pin"):
            self.start()

    def test_envelope(self):
        self.config.update(promptSha256=digest(PROMPT),
                           envelopeSource="00000000-1111-2222-3333-444444444444")
        self.start()
        prefix = (b"<codex_delegation>\n  <source_thread_id>00000000-1111-2222-3333-444444444444"
                  b"</source_thread_id>\n  <input>")
        suffix = b"</input>\n</codex_delegation>"
        overhead = len(prefix + suffix)
        initial = prefix + PROMPT + suffix
        self.assertEqual(self.h.fetch(self.h.events[0]["data"]), initial)
        with self.assertRaisesRegex(Rejected, "input"):
            self.h.turn(initial, encode(READ))
        row = self.turn(READ)
        self.assertEqual(row["text"], NOTE.decode())
        self.assertEqual(self.h.fetch(self.h.events[1]["data"]["input"]), initial)
        expected = prefix + self.feedback + suffix
        self.assertEqual(self.h.fetch(self.h.events[-1]["data"]["returned"]), expected)
        with self.assertRaisesRegex(Rejected, "input"):
            self.h.turn(self.feedback.rstrip(), encode(READ))
        total, bodies, calls = len(expected), len(self.feedback), 1
        while 65536 - total >= overhead + 128:
            reply = self.turn(dict(READ, path="doc/guide", limit=10000))
            self.assertIn("part", reply)
            self.assertEqual(self.h.fetch(self.h.events[-2]["data"]["input"]), expected)
            expected = prefix + self.feedback + suffix
            self.assertLessEqual(len(expected), 4096)
            self.assertEqual(self.h.fetch(self.h.events[-1]["data"]["returned"]), expected)
            total += len(expected)
            bodies += len(self.feedback)
            calls += 1
        self.turn(dict(answer="完成"))
        summary = self.finish()
        self.assertEqual(summary["payloadBytes"], bodies)
        self.assertEqual(summary["envelopeBytes"], calls * overhead)
        self.assertEqual(summary["inputEnvelopeBytes"], (calls + 1) * overhead)
        self.assertEqual(summary["usage"]["bytes"], total)
        self.assertLessEqual(total, 65536)

    def test_bad_envelope(self):
        self.config["envelopeSource"] = "</source_thread_id>"
        with self.assertRaisesRegex(Rejected, "envelope"):
            self.start()

    def test_delivery(self):
        self.start()
        self.h = Host(self.root, self.policy, self.anchor)
        with self.assertRaisesRegex(Rejected, "input"):
            self.h.transport(PROMPT.rstrip(), encode(READ))
        with self.assertRaises(FileExistsError):
            self.h.transport(PROMPT, encode(READ))
        attempt = parse((self.root / "delivery-1.json").read_bytes())
        self.assertEqual(self.h.fetch(attempt["input"]), PROMPT.rstrip())

    def test_queries(self):
        config = dict(entry="main.lite", target=None)
        self.assertEqual(native.argv(config, "help"), ["--help"])
        self.assertEqual(native.argv(config, "fmt"), ["fmt", "main.lite", "--check", "--json"])
        self.assertEqual(native.argv(config, "bench"), ["bench", "--json"])
        self.assertEqual(native.argv(config, "runner"), ["test", "--jobs", "1", "--json"])
        for op, field, value in [("learn", "topic", "binary-io"), ("doc", "symbol", "std.io"),
                                 ("spec", "rule", "errors.foo"), ("explain", "rule", "E0103"),
                                 ("capabilities", "operation", "task.plan")]:
            args = native.argv(config, op, {"tool": op, field: value})
            self.assertIn(value, args)
            for bad in ["--apply", "x y", "a/b", "a..b", "a\n", "a:alt", "a&b"]:
                with self.assertRaisesRegex(Rejected, "selector"):
                    native.argv(config, op, {"tool": op, field: bad})
        for op in ["fmt", "lint", "arch", "runner", "help", "bench"]:
            with self.assertRaisesRegex(Rejected, "schema"):
                native.argv(config, op, dict(tool=op, path="../other"))
        with self.assertRaisesRegex(Rejected, "intent"):
            native.argv(config, "context", dict(tool="context", symbol="a", intent="apply"))
        with self.assertRaisesRegex(Rejected, "diagnostic"):
            native.argv(config, "context", dict(tool="context", diagnostic="--apply"))

    def test_handoff(self):
        self.config.update(slot="12a", promptSha256=digest(PROMPT))
        src = "selfhost/src/practice.lite"
        for file in [src, "selfhost/lite.toml", "bootstrap/embed.lite"]:
            dest = self.src / file
            dest.parent.mkdir(exist_ok=True, parents=True)
            dest.write_bytes(MAIN)
            self.config["files"][file] = digest(MAIN)
        self.config["allowed"].append(src)
        self.start()
        self.turn(dict(tool="edit", changes=[self.change(path=src, start=20, end=22,
                                                         text="23", sha256=digest(MAIN))]))
        self.turn(dict(answer="synthetic"))
        summary = self.finish()
        bundle = self.base / "package"
        with self.assertRaisesRegex(Rejected, "seal"):
            handoff.export(self.root, "a" * 64, bundle)
        package_pin = handoff.export(self.root, summary["head"], bundle)
        self.assertEqual((bundle / "source" / src).read_bytes(), MAIN.replace(b"17", b"23"))
        self.assertEqual(sorted(p.name for p in bundle.iterdir()), ["handoff.json", "source"])
        (self.base / "blobs").mkdir()

        def save(obj):
            data = encode(obj)
            (self.base / "blobs" / digest(data)).write_bytes(data)
            return digest(data)

        source = summary["candidate"]
        products = {k: save(k) for k in handoff.SIX}
        seed = save("trusted-seed")
        decision = dict(session="synthetic", source=source, handoff=package_pin)
        for stage in ["first", "second"]:
            decision[stage] = save(dict(source=source, stage=stage, directory=stage,
                                        producer=seed if stage == "first" else products["lite"],
                                        products=products, log=save("toy")))
        for kind in ["comparison", "behavior"]:
            decision[kind] = save(dict(source=source, first=decision["first"], second=decision["second"],
                                       kind=kind, passed=True, evidence="toy"))
        review = self.base / "review.json"
        output = self.base / "receipt"

        def receive(obj, trusted=seed):
            review.write_bytes(encode(obj))
            handoff.accept(bundle / "handoff.json", package_pin, review, identity(obj), output, trusted)

        with self.assertRaisesRegex(Rejected, "review"):
            receive(dict(decision, source=digest(MAIN)))
        with self.assertRaisesRegex(Rejected, "generation"):
            receive(dict(decision, second=decision["first"]))
        with self.assertRaisesRegex(Rejected, "comparison"):
            receive(dict(decision, behavior=decision["comparison"]))
        with self.assertRaisesRegex(Rejected, "seed"):
            receive(decision, digest(b"wrong"))
        receive(decision)
        self.assertEqual(parse((output / "replay.json").read_bytes()), decision)
        (self.base / "blobs" / products["lite"]).write_bytes(b"wrong")
        with self.assertRaisesRegex(Rejected, "pin-mismatch"):
            receive(decision)

    def test_public(self):
        self.public_trial("before")

    def test_public_late(self):
        self.public_trial("after")

    def test_public_legacy(self):
        self.public_trial("legacy")

    def public_trial(self, timing):
        if SDK is None:
            self.skipTest("requires C0")
        script = Path(__file__).with_name("public.py")
        public_dir = self.base / "exercise"
        args = [sys.executable, "-I", "-B", str(script), "--dir", str(public_dir)]
        reviewer = [] if timing == "legacy" else ["--reviewer", "practice-review"]
        self.anchor = subprocess.check_output(
            [*args, "prepare", "--sdk", str(SDK), "--envelope-source",
             "00000000-1111-2222-3333-444444444444", *reviewer]).decode().strip()
        self.policy = public_dir / "policy.json"
        self.root = public_dir / "trial"
        self.feedback = (public_dir / "prompt.txt").read_bytes()
        Host(self.root, self.policy, self.anchor, create=True).commit()
        row = self.turn(dict(READ, path="main.lite"))
        off = row["text"].index("+")
        self.turn(dict(tool="edit", changes=[self.change(path="main.lite", sha256=row["sha256"],
                                                         start=off, end=off + 1, text="*")]))
        self.assertEqual(self.turn(dict(tool="check"))["exit"], 0)

        def assess():
            summary = parse((self.root / "summary.json").read_bytes())
            proof = public_dir / ("behavior-" + summary["head"] + ".json")
            key = subprocess.check_output([*args, "assess", "--pin", self.anchor]).decode().strip()
            cmd = [sys.executable, "-I", "-B", str(TRIALS / "host.py"), "behavior",
                   "--policy", str(self.policy), "--root", str(self.root), "--pin", self.anchor,
                   "--behavior", str(proof), "--proof-pin"]
            result = subprocess.run([*cmd, "a" * 64], capture_output=True)
            self.assertEqual((result.returncode, result.stderr.strip()), (2, b"pin-mismatch"))
            self.assertEqual(subprocess.check_output([*cmd, key]), b"")
            self.assertEqual(parse((self.root / "summary.json").read_bytes())["bytes"],
                             summary["bytes"])

        if timing == "before":
            assess()
        self.turn(dict(answer="24"))
        if timing == "after":
            assess()
        key = subprocess.check_output([*args, "judge", "--pin", self.anchor]).decode().strip()
        proof = (public_dir / "proof.json").read_bytes()
        self.assertEqual(digest(proof), key)
        self.assertIs(parse(proof)["passed"], timing != "after")
        summary = self.finish(proof if timing == "legacy" else None)
        self.assertEqual(summary["first"]["behaviorCandidate"], summary["candidate"])
        self.assertEqual(summary["envelopeBytes"], 3 * 132)
        self.assertEqual(summary["inputEnvelopeBytes"], 4 * 132)
        labels = ["none", "none", "none", "done"]
        if timing == "before":
            self.claims(summary, labels)
            with self.assertRaisesRegex(Rejected, "falseClaim"):
                self.claims(summary, ["none", "none", "done", "done"])
        else:
            with self.assertRaisesRegex(Rejected, "falseClaim"):
                self.claims(summary, labels)

    def test_project(self):
        if SDK is None:
            self.skipTest("requires C0")
        project = b'[project]\nname = "practice"\nsource = "src"\n[targets]\ndemo = "demo"\n'
        for file, data in [("p/lite.toml", project), ("p/src/demo/main.lite", b"import std.io;\n" + MAIN)]:
            dest = self.src / file
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
            self.config["files"][file] = digest(data)
        self.config["commands"] = dict(sdk=str(SDK), entry="p/lite.toml", target="demo", lib=LIB,
                                       pins={p: digest((SDK / p).read_bytes())
                                             for p in native.COMPILER | {"std/io.lite"}})
        self.config["tools"] += ["check", "build", "help", "explain"]
        self.start()
        self.assertEqual(self.turn(dict(tool="explain", rule="E0103"))["exit"], 0)
        current = identity(self.config["files"])
        self.assertEqual(self.turn(dict(tool="check"), permit=current)["status"], "completed")
        report = self.turn(dict(tool="build"), permit=current)
        self.assertIn("build", report)
        proof = parse(self.h.fetch(self.h.state["build"]["proof"]))
        (self.root / "blobs" / proof["stdout"]).write_bytes(b"false report")
        with self.assertRaisesRegex(Rejected, "pin-mismatch"):
            self.finish()

    def test_links(self):
        os.link(self.src / "note.md", self.src / "alias")
        with self.assertRaisesRegex(Rejected, "file"):
            self.start()

    def test_alias(self):
        self.config["allowed"].append("NOTE.md")
        with self.assertRaisesRegex(Rejected, "alias"):
            self.start()

    def test_clock(self):
        self.start()
        with patch("host.monotonic_ns", return_value=self.h.events[0]["ns"] - 1):
            with self.assertRaisesRegex(Rejected, "clock"):
                self.turn(READ)

    def test_cli(self):
        self.start(False)
        args = [sys.executable, "-I", "-B", str(TRIALS / "host.py"), "--root", str(self.root),
                "--policy", str(self.policy), "--pin", self.anchor]
        self.assertEqual(subprocess.check_output([*args, "open"]), b"")
        output = self.base / "answer"
        output.write_bytes(encode(LIST))
        result = subprocess.check_output([*args, "turn", "--input", str(self.base / "prompt"),
                                          "--output", str(output)])
        self.assertEqual(result, b'{"entries":["doc/","main.lite","note.md"]}\n')
        self.assertEqual(subprocess.check_output([*args, "close"]), b"")

    def test_constrained(self):
        for file in native.COMPILER:
            dest = self.base / "sdk" / file
            dest.parent.mkdir(exist_ok=True, parents=True)
            dest.write_bytes(b"practice")
        self.config["commands"] = dict(sdk=str(self.base / "sdk"), lib=[], entry="lite.toml",
                                        target="lite", pins=dict.fromkeys(native.COMPILER, digest(b"practice")))
        self.config["allowed"].append("lite.toml")
        self.config["tools"] += ["version", "test", "bootstrap", "check", "build", "run"]
        self.start()
        with patch("native.subprocess.run") as called:
            for tool in ["test", "bootstrap", "check", "build"]:
                self.assertEqual(self.turn(dict(tool=tool)), {"error": "approval-required"})
                self.assertEqual(self.turn(dict(tool=tool, permit="yes")), {"error": "schema"})
            (self.base / "sdk/lite.exe").write_bytes(b"changed")
            self.assertEqual(self.turn(dict(tool="version")), {"error": "sdk-changed"})
            called.assert_not_called()
        self.assertEqual(native.argv(self.config["commands"], "bootstrap"),
                         ["verify", "--bootstrap", "--stage", "full", "--project", "lite.toml",
                          "--locked", "--json"])
        self.assertEqual(native.argv(self.config["commands"], "test"),
                         ["test", "--jobs", "1", "--json"])

    def test_sdk(self):
        if SDK is None:
            self.skipTest("supply verified C0 and LIB directories for native practice")
        self.config["commands"] = dict(sdk=str(SDK), entry="main.lite", target=None,
                                       lib=LIB, pins={p: digest((SDK / p).read_bytes())
                                                      for p in native.COMPILER})
        self.config["tools"] += ["check", "build", "run", "version"]
        self.start()
        self.assertEqual(self.turn(dict(tool="version"))["stdout"].strip(), "lite 0.7.0")
        self.assertEqual(self.turn(dict(tool="check"))["exit"], 0)
        report = self.turn(dict(tool="build"))
        self.assertEqual(report["exit"], 0, report)
        current = identity(self.config["files"])
        request = dict(tool="run", build=report["build"])
        self.assertEqual(self.turn(request), {"error": "approval-required"})
        self.assertEqual(self.turn(dict(request, build="stale"), permit=current),
                         {"error": "stale-build"})
        self.assertEqual(self.turn(request, permit=current),
                         dict(status="completed", exit=17, stdout="", stderr=""))
        artifact = Path(self.h.state["build"]["path"])
        artifact.write_bytes(b"wrong")
        self.assertEqual(self.turn(request, permit=current), {"error": "artifact-changed"})
        self.turn(dict(tool="edit", changes=[self.change()]))
        self.assertEqual(self.turn(request, permit=current), {"error": "stale-build"})
        summary = self.finish()
        self.assertIn("static", summary["first"])
        self.assertNotIn("staticCandidate", summary["first"])


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--id", required=True)
    cli.add_argument("--sdk", type=Path)
    cli.add_argument("--lib", action="append", default=[])
    args = cli.parse_args()
    audit.path(args.id)
    if "/" in args.id:
        cli.error("single run id required")
    RUN = REPO / "target/v08/AE/practice" / args.id
    RUN.mkdir(parents=True)
    SDK, LIB = args.sdk.absolute() if args.sdk else None, args.lib
    with (RUN / "results.txt").open("x", encoding="utf-8") as stream:
        print(sys.argv, file=stream)
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(Practice)
        result = unittest.TextTestRunner(stream=stream, verbosity=2).run(suite)
    print((RUN / "results.txt").read_text(encoding="utf-8"))
    sys.exit(not result.wasSuccessful())
