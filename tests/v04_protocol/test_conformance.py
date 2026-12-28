"""Driver self-tests. Run python -I tests/v04_protocol/test_conformance.py."""
from copy import deepcopy
from dataclasses import asdict
import json
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "target/v05/a03-05"
driver = runpy.run_path(str(ROOT / "tools/resolver_conformance.py"))
api = driver["PROTOCOL"]
corpus = driver["CORPUS"]
project = ROOT / "selfhost/lite.toml"
cases = {case.name: case for case in corpus["cases"](project)}


def encode(rows):
    return b"".join(json.dumps(r, ensure_ascii=False).encode() + b"\n" for r in rows)


class NamesProtocol(unittest.TestCase):
    def test_handwritten(self):
        exact = [c for c in cases.values() if c.exact and not c.name.startswith("v05-")]
        self.assertGreaterEqual(len(exact), 9)
        extra = [c for c in cases.values() if c.exact and c.name.startswith("v05-")]
        self.assertGreaterEqual(len(extra), 6)
        exact.extend(extra)
        for case in exact:
            with self.subTest(case=case.name):
                api["validate"](case, api["decode"](encode(case.exact)), {})

    def test_lambda_parent_and_capture_identity(self):
        case = cases["v05-capture-file"]
        rows = deepcopy(case.exact)
        inner = next(r for r in rows if r["event"] == "Scope" and r["parent"])
        inner["parent"] = None
        with self.assertRaises(ValueError):
            api["validate"](case, rows, {})
        rows = deepcopy(case.exact)
        capture = next(r for r in rows if r.get("role") == "write")
        capture["role"] = "read"
        self.assertEqual(api["difference"](case.exact, rows)["field"], ".role")

    def test_frozen_and_current_inputs(self):
        frozen = corpus["V04"]
        archived = runpy.run_path(str(frozen / "tests/v04_protocol/cases.py"))
        # The v0.3 fixture still lives at its original repository path.
        with patch.dict(archived["cases"].__globals__, ROOT=ROOT):
            old = list(archived["cases"](frozen / "selfhost/lite.toml"))
        self.assertEqual(len(old), 57)
        for original, replay in zip(old, corpus["cases"](project, v04=True), strict=True):
            name = ("v04-" if original.name.startswith("selfhost-") else "") + original.name
            for case in (replay, cases[name]):
                self.assertEqual(original.files, case.files)
                self.assertEqual(original.args, case.args)
                self.assertEqual(original.exit, case.exit)
                self.assertEqual(original.exact, case.exact)
                self.assertEqual(original.required, case.required[:len(original.required)])
                self.assertEqual(original.forbidden, case.forbidden)
        live = cases["selfhost-all"]
        self.assertEqual({name for name in cases if name.startswith("selfhost-")},
                         {"selfhost-" + name for name in (*corpus["TARGETS"], "all")})
        for target in corpus["TARGETS"]:
            entry = f"src/cmd/{target}/main.lite"
            self.assertEqual(live.files[entry], (project.parent / entry).read_bytes())
            self.assertEqual(cases["selfhost-" + target].files, live.files)

    def test_target_projection(self):
        blobs = {}

        def record(name, rows):
            key = driver["put"](blobs, encode(rows))
            return dict(name="selfhost-" + name, ok=True, failures=[],
                        runs=dict(reference=dict(direct=dict(stdout=key))))

        summary = dict(event="Summary")
        module = dict(event="Module", module="syntax.scanner", files=["scan.lite"])
        targets = list(corpus["TARGETS"])
        merged = record("all", [dict(module, targets=targets), summary])
        report = dict(cases=[merged] + [record(t, [dict(module, targets=[t]), summary]) for t in targets],
                      zlib_base64=blobs)
        driver["check_projections"](report)
        self.assertTrue(merged["ok"])
        # A per-target omission cannot be hidden by a correct merged total.
        report["cases"][1] = record("checker", [summary])
        with patch("sys.stderr"):
            driver["check_projections"](report)
        self.assertFalse(merged["ok"])
        self.assertEqual(merged["first_difference"]["event_index"], 0)

    def test_wire_errors(self):
        for bad in (b"{}\n", b'{"event":"Use","event":"Use"}\n', b'{"event":"Use"}\r\n',
                    b'{"event":"Use"}', b'{"event":"Use"}\n\n', b"\xff\n", b"[]\n"):
            with self.assertRaises(ValueError):
                api["decode"](bad)

    def test_structural_errors(self):
        case = cases["local-x"]
        # Each corruption must be found without consulting case.exact.
        for i, patch in ((0, dict(targets=[])), (1, dict(parent={})), (2, dict(id=1)),
                         (3, dict(public=0)), (3, dict(start=16)), (4, dict(role="unknown")),
                         (5, dict(definition=dict(file="main.lite", start=4, end=8, kind="function"))),
                         (-1, dict(version=True)), (-1, dict(uses=1)), (-1, dict(truncated=True))):
            rows = deepcopy(case.exact)
            rows[i].update(patch)
            with self.assertRaises(ValueError):
                api["validate"](case, rows, {})
        for rows in (case.exact[::-1], case.exact[:-1], case.exact + case.exact[-1:]):
            with self.assertRaises(ValueError):
                api["validate"](case, rows, {})

    def test_field_path(self):
        rows = cases["sum-math"].exact
        changed = api["decode"](encode(rows))
        changed[-2]["related"][0]["start"] += 1
        diff = api["difference"](rows, changed)
        self.assertEqual((diff["event_index"], diff["field"]), (len(rows) - 2, ".related[0].start"))
        self.assertEqual(api["difference"](rows, rows[:-1])["event_index"], len(rows) - 1)
        self.assertEqual(api["mismatch"]({"a": True}, {"a": 1}), ".a")

    def test_replay_and_common_mode_error(self):
        case = cases["file-alias"]
        blobs = {}
        put = lambda b: driver["put"](blobs, b)
        record = asdict(case)
        record["files"] = {k: put(v) for k, v in case.files.items()}
        record["runs"] = {e: {t: dict(exit=0, stdout=put(encode(case.exact)), stderr=put(b""))
                              for t in driver["TRIALS"]} for e in driver["ENGINES"]}
        restored = json.loads(json.dumps(record))
        driver["assess"](restored, blobs, {})
        self.assertTrue(restored["ok"])
        wrong = deepcopy(case.exact)
        decl = next(r for r in wrong if r["event"] == "Declaration" and r["kind"] == "function")
        decl["public"] = True
        for runs in restored["runs"].values():
            for trial in runs.values():
                trial["stdout"] = put(encode(wrong))
        driver["assess"](restored, blobs, {})
        self.assertFalse(restored["ok"])
        self.assertEqual(restored["first_difference"]["field"], ".public")
        self.assertEqual(len(restored["failures"]), 2)
        blobs[put(b"")] = blobs[put(b"not the empty buffer")]
        with self.assertRaises(ValueError):
            driver["assess"](restored, blobs, {})

    def test_limits(self):
        def run(code, timeout=5):
            with tempfile.TemporaryDirectory(dir=WORK) as cwd:
                return driver["capture"]([sys.executable, "-I", "-c", code], cwd, timeout, 1024)

        WORK.mkdir(parents=True, exist_ok=True)
        info, out, err = run("import sys; print(1); print(2, file=sys.stderr)")
        self.assertEqual((info["exit"], out.strip(), err.strip()), (0, b"1", b"2"))
        info, out, _ = run("print('a' * 2048)")
        self.assertIn("limit", info["failure"])
        self.assertEqual(len(out), 1025)
        info, _, _ = run("import time; time.sleep(10)", 0.2)
        self.assertEqual(info["failure"], "timeout")


if __name__ == "__main__":
    unittest.main()
