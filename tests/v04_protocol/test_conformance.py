"""Driver self-tests. Run python -I tests/v04_protocol/test_conformance.py."""
from copy import deepcopy
from dataclasses import asdict
import json
from pathlib import Path
import runpy
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
driver = runpy.run_path(str(ROOT / "tools/resolver_conformance.py"))
api = driver["PROTOCOL"]
cases = {case.name: case for case in driver["CORPUS"]["cases"](ROOT / "selfhost/lite.toml")}


def encode(rows):
    return b"".join(json.dumps(r, ensure_ascii=False).encode() + b"\n" for r in rows)


class NamesProtocol(unittest.TestCase):
    def test_handwritten(self):
        exact = [c for c in cases.values() if c.exact]
        self.assertGreaterEqual(len(exact), 9)
        for case in exact:
            with self.subTest(case=case.name):
                api["validate"](case, api["decode"](encode(case.exact)), {})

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
            with tempfile.TemporaryDirectory(dir=ROOT / "target/v04-kr") as cwd:
                return driver["capture"]([sys.executable, "-I", "-c", code], cwd, timeout, 1024)

        (ROOT / "target/v04-kr").mkdir(parents=True, exist_ok=True)
        info, out, err = run("import sys; print(1); print(2, file=sys.stderr)")
        self.assertEqual((info["exit"], out.strip(), err.strip()), (0, b"1", b"2"))
        info, out, _ = run("print('a' * 2048)")
        self.assertIn("limit", info["failure"])
        self.assertEqual(len(out), 1025)
        info, _, _ = run("import time; time.sleep(10)", 0.2)
        self.assertEqual(info["failure"], "timeout")


if __name__ == "__main__":
    unittest.main()
