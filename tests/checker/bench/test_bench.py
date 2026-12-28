"""python -I tests/checker/bench/test_bench.py (no compiler or native build)."""

from argparse import Namespace
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest


api = runpy.run_path(str(Path(__file__).resolve().parents[3] / "tools/checker_bench.py"))


class BenchTests(unittest.TestCase):
    def setUp(self):
        api["WORK"].mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=api["WORK"])
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.file = self.folder / "events"
        self.source = api["source_inventory"]({"main.lite": b"int Main() { return 0; }\n"}, {"main": "main"})
        self.counts = dict.fromkeys(api["FAMILIES"], 0)
        self.counts.update(Declaration=1, Body=1, Expression=1, Instance=1, Effects=1)
        self.summary = dict(event="Summary", phase="check", version=1, files=1, status="ok",
                            targets=["main"], errors=0, truncated=False, blocked=0, counts=self.counts,
                            stats=dict(types=1, type_args=0, blocks=1, hits=1))

    def validate(self, *rows, count=True, meta=None):
        self.file.write_bytes(b"".join(api["canonical"](row) for row in rows))
        return api["validate_stream"](self.file, self.source, count, meta or {})

    def test_summary_contract(self):
        self.assertEqual(self.validate(self.summary)["summary"], self.summary)
        for change in (dict(targets=["other"]), dict(version=True), dict(files=0),
                       dict(errors=1), dict(truncated=True), dict(blocked=1),
                       dict(stats={}), dict(counts={}), dict(status="error")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.validate({**self.summary, **change})
        with self.assertRaises(ValueError):
            self.validate(self.summary, self.summary)
        with self.assertRaises(ValueError):
            self.validate(self.summary, count=False)
        with self.assertRaises(ValueError):
            self.validate(dict(event="Body"), self.summary)

    def test_error_storm_cannot_hide_missing_diagnostics(self):
        self.counts["Diagnostic"] = 1
        self.summary.update(errors=1, status="error")
        with self.assertRaises(ValueError):
            self.validate(self.summary, meta=dict(independent_errors=2))
        self.summary.update(truncated=True)
        self.validate(self.summary, meta=dict(independent_errors=2))

    def test_traversal_and_execution_order(self):
        row = dict(file="main.lite", start=1, end=2)
        a = dict(row, event="Declaration")
        b = dict(a, start=2, end=3)
        x = dict(row, event="Cleanup", path="x")
        y = dict(x, path="y")

        def projection(*rows):
            self.file.write_bytes(b"".join(api["canonical"](dict(r, targets=["main"]))
                                           for r in [*rows, self.summary]))
            return api["projected"](self.file, ["main"])

        self.assertEqual(projection(a, b, x, y), projection(b, a, x, y))
        self.assertNotEqual(projection(a, b, x, y), projection(a, b, y, x))
        self.assertNotEqual(projection(a, b), projection(a, b, b))

    def test_workloads(self):
        first, repeat = (api["inputs"](name, True)[0]["main.lite"] for name in ("unique", "repeat"))
        self.assertEqual(len(first), len(repeat))
        self.assertNotEqual(first, repeat)
        frozen = api["inputs"]("v04", True)[0]
        for mode in ("object", "function", "lambda", "borrow", "reverse"):
            copy = api["sort_variant"](frozen, mode)
            self.assertEqual([k for k in frozen if frozen[k] != copy[k]], [api["ORDER"]])
        self.assertEqual(frozen, api["inputs"]("v04", False)[0])

    def test_defaults_and_failed_sample(self):
        bench = api["Bench"](Namespace(quick=False), self.folder)
        self.assertEqual((bench.builds, bench.runs), (5, 21))
        bench.series({"missing": (self.folder, [self.folder / "missing.exe"], 0, api["silent"])})
        bench.finish()
        self.assertFalse(bench.report["ok"])
        self.assertFalse(bench.report["complete"])
        self.assertEqual(bench.table["missing"], {"valid": False})
        self.assertIn("0/21", bench.skipped[0])

    @unittest.skipUnless(os.name == "nt", "requires Windows process counters")
    def test_cold_hot_and_probe(self):
        bench = api["Bench"](Namespace(quick=True), self.folder)
        bench.series({"one": (self.folder, [sys.executable, "-I", "-c", "pass"], 0, api["silent"])})
        self.assertEqual([r["phase"] for r in bench.rows["one"]["samples"]], ["cold", "hot", "hot"])
        source = ("import sys; print('lite:copy bytes=19\\nlite:list copies=2 retains=3 releases=3"
                  "\\nlite:alloc calls=8 live=0', file=sys.stderr)")
        cmd = [sys.executable, "-I", "-c", source]
        bench.probe("one", self.folder, cmd)
        with self.assertRaisesRegex(ValueError, "live blocks"):
            bench.probe("leak", self.folder, cmd[:-1] + [source.replace("live=0", "live=1")])
        bench.finish()
        self.assertGreater(bench.table["one"]["peak_working_set_bytes_max"], 0)
        self.assertEqual(bench.table["one"]["text_copied_bytes"], 19)
        self.assertEqual(bench.table["one"]["list_copied_elements"], 2)
        json.dumps(bench.report)


if __name__ == "__main__":
    unittest.main()
