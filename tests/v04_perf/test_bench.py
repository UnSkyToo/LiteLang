"""Run with python -I tests/v04_perf/test_bench.py, without a compiler."""
import json
from pathlib import Path
import runpy
import unittest


ROOT = Path(__file__).resolve().parents[2]
bench = runpy.run_path(str(ROOT / "tools/resolver_bench.py"))


class BenchChecks(unittest.TestCase):
    def test_corpus(self):
        data = bench["inputs"](ROOT / "selfhost/lite.toml")
        old = data["v03"]
        self.assertEqual(sum(len(v) for k, v in old.items() if k.endswith(".lite")), 94036)
        self.assertEqual(len(old), 7)
        words = [line.split()[1] for raw in data["unique"].values() for line in raw.splitlines()]
        self.assertEqual(len(set(words)), 6091)
        self.assertEqual(len(words), 6091)

    def test_summary(self):
        summary = dict(event="Summary", version=1, phase="names", status="ok", files=1,
                       modules=1, scopes=1, declarations=1, uses=1, deferred=1,
                       errors=0, truncated=False)
        events = [dict(event="Module", module="cmd.app", files=["src/main.lite"], targets=["app"]),
                  dict(event="Import"), dict(event="Scope"), dict(event="Declaration"),
                  dict(event="Use", state="deferred")]

        def check(rows, count_only=False):
            stream = b"".join(json.dumps(row).encode() + b"\n" for row in rows)
            return bench["validate_events"](stream, ["src/main.lite"], {"app": "cmd.app"}, count_only)

        self.assertEqual(check([summary], True), check([*events, summary]))
        with self.assertRaises(ValueError):
            check([*events, summary], True)
        for change in ({"uses": 0}, {"deferred": 0}, {"truncated": True}, {"phase": "parse"}):
            with self.assertRaises(ValueError):
                check([*events, {**summary, **change}])
        events[0]["targets"] = ["other"]
        with self.assertRaises(ValueError):
            check([*events, summary])

    def test_probes(self):
        phase = b"tree 2 40 65\r\nbuild 4 7 12\r\nlookup 2 0 0\r\n"
        counters = b"lite:copy bytes=77\r\nlite:alloc calls=47 live=0\r\n"
        lines, total = bench["totals"](phase + counters)
        self.assertEqual(total["alloc_calls"], 47)
        self.assertEqual(bench["intervals"](lines, True, 2, "file")["build"]["text_copied_bytes"], 12)
        with self.assertRaises(ValueError):
            bench["intervals"](lines, True, 2, "project")
        with self.assertRaises(ValueError):
            bench["totals"](counters.replace(b"live=0", b"live=1"))


if __name__ == "__main__":
    unittest.main()
