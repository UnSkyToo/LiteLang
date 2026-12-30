"""Offline A04/A33 controls. Run python -I tests/v06/events/test_events.py."""
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
import zlib

ROOT = Path(__file__).resolve().parents[3]
TOOLS = ROOT / "tools"
audit = runpy.run_path(str(TOOLS / "v06_events.py"))
checker = runpy.run_path(str(TOOLS / "checker_conformance.py"))
resolver = runpy.run_path(str(TOOLS / "resolver_conformance.py"))
history = runpy.run_path(str(TOOLS / "history_v04.py"))
PROJECT = ROOT / "selfhost/lite.toml"
TARGETS = ["checker", "lexer", "lite", "native", "parser", "resolver"]
GROUP = {"checker", "native"}
SITE = dict(file="src/common/value.lite", start=10, end=14, role="read", targets=sorted(GROUP))
USE = dict(SITE, event="Use", state="deferred", reason="receiver_type")
BINDING = dict(SITE, event="Binding", status="known", reason="", declaration={"builtin": "List<int>.Count"})
SUMMARY = dict(event="Summary", version=1, status="ok", errors=0, truncated=False)
NAMES = dict(SUMMARY, phase="names", modules=0, scopes=0, declarations=0, uses=1, deferred=1)
CHECK = dict(SUMMARY, phase="check", targets=sorted(GROUP), blocked=0, counts={"Binding": 1})


def stream(rows, summary):
    data = b"".join(json.dumps(r).encode() + b"\n" for r in rows)
    return audit["bindings"](io.BytesIO(data), audit["digest"](data), GROUP, summary["phase"], summary)[0]


class Events(unittest.TestCase):
    def test_inventory(self):
        suite = checker["suite_for"](PROJECT)
        names = list(resolver["CORPUS"]["cases"](PROJECT))
        for cases in (suite, names):
            selected = {case.name for case in cases if case.name.startswith("selfhost-")}
            self.assertEqual(selected, {"selfhost-" + n for n in TARGETS + ["all"]})
        for stage, cases in (("resolver", names), ("checker", suite)):
            self.assertEqual({c.name for c in cases}, audit["expected_cases"](stage, {}, False))
        merged = next(c for c in suite if c.name == "selfhost-all")
        for target in TARGETS:
            case = next(c for c in suite if c.name == "selfhost-" + target)
            self.assertEqual(case.inputs.targets, {target: merged.inputs.targets[target]})
            self.assertIn(f"src/cmd/{target}/main.lite", case.inputs.targets[target])
        self.assertIn("src/driver/main.lite", merged.inputs.targets["native"])
        self.assertNotIn("src/driver/main.lite", merged.inputs.targets["checker"])
        self.assertIn("src/driver/main.lite", merged.inputs.targets["lite"])
        self.assertIn("src/query/run.lite", merged.inputs.targets["lite"])
        self.assertNotIn("src/query/run.lite", merged.inputs.targets["native"])
        for name in ("checker", "resolver"):
            self.assertNotIn("src/backend/mir_emit.lite", merged.inputs.targets[name])
        for name in ("lite", "native"):
            self.assertIn("src/backend/mir_emit.lite", merged.inputs.targets[name])

    def test_missing_or_retargeted_native(self):
        raw = PROJECT.read_bytes()
        line = b'native = "cmd.native"'
        self.assertEqual(raw.count(line), 1)
        work = audit["WORK"]
        work.mkdir(exist_ok=True, parents=True)
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            path = Path(tmp) / "lite.toml"
            for replacement in (b"", b'native = "cmd.checker"'):
                path.write_bytes(raw.replace(line, replacement))
                with self.assertRaisesRegex(ValueError, "selfhost needs exactly"):
                    checker["suite_for"](path)
                with self.assertRaisesRegex(ValueError, "expected targets"):
                    list(resolver["CORPUS"]["selfhost"](path))

    def test_a04_uses_identical_source_and_expectations(self):
        clean, stale = [c for c in checker["suite_for"](PROJECT) if c.name.startswith("unused-error-")]
        self.assertEqual(clean.inputs, stale.inputs)
        self.assertEqual(clean.expected, stale.expected)
        self.assertEqual(stale.exit_code, 1)
        self.assertEqual(set(stale.files) - set(clean.files), {"events.jsonl", ".lite/main/program.ll", "main.exe"})
        for expected in clean.expected:
            if expected["event"] == "Diagnostic":
                self.assertEqual(clean.files["main.lite"][expected["start"]:expected["end"]], b"true")
                self.assertEqual(expected["code"], "E0104")

    def test_merged_or_split_binding(self):
        expected = stream([USE, NAMES], NAMES)
        self.assertEqual(len(expected), 2)
        self.assertEqual(stream([BINDING, CHECK], CHECK), expected)
        split = dict(CHECK, counts={"Binding": 2})
        self.assertEqual(stream([*(dict(BINDING, targets=[t]) for t in GROUP), split], split), expected)
        for patch in (dict(start=11), dict(role="call"), dict(targets=["checker"])):
            actual = stream([dict(BINDING, **patch), CHECK], CHECK)
            with self.assertRaisesRegex(ValueError, "missing"):
                audit["agree"](expected, actual, "coverage")

    def test_reject_forged_success(self):
        for rows in ([BINDING, BINDING, CHECK], [CHECK], [BINDING, CHECK, CHECK],
                     [dict(BINDING, status="blocked"), CHECK], [dict(BINDING, targets=[]), CHECK],
                     [dict(BINDING, targets=["lexer"]), CHECK], [BINDING, dict(CHECK, truncated=True)],
                     [BINDING, dict(CHECK, targets=["checker"])], [BINDING]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                stream(rows, CHECK)

    def test_reject_incomplete_or_duplicate_suites(self):
        row = dict(name="selfhost-native", ok=True, failures=[])
        report = dict(cases=[row], total=1, passed=1, ok=True, complete=True)
        self.assertEqual(audit["index"](report, "resolver"), {row["name"]: row})
        for patch in (dict(selected=[row["name"]]), dict(complete=False), dict(total=2),
                      dict(cases=[row, row], total=2, passed=2), dict(cases=[dict(row, failures=["timeout"])])):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                audit["index"]({**report, **patch}, "resolver")

    def test_lossless_projection_keeps_cleanup_order(self):
        def encoded(*paths):
            return zlib.compress(b"\n".join(json.dumps(dict(event="Cleanup", path=p)).encode() for p in paths))
        diff = checker["projection_difference"]
        self.assertIsNone(diff(encoded("a", "b"), encoded("a", "b")))
        self.assertEqual(diff(encoded("a", "b"), encoded("b", "a"))["index"], 0)
        self.assertEqual(diff(encoded("a"), encoded("a", "a"))["index"], 1)

    def test_v04_bindings_are_disjoint(self):
        original = history["load_bindings"]()
        extra = list(history["standard_extensions"]())
        self.assertEqual(len(original), 2407)
        self.assertEqual(len(extra), 4)
        self.assertEqual(len(history["expand"](original + extra, None)), 3816 + 4)
        self.assertEqual({(e["module"], e["role"], e["definition"]["kind"]) for e in extra},
                         {("std.env", "read", "field"), ("std.fs", "call", "method")})

    def test_v04_projected_counts_keep_original_rows(self):
        std = {"std." + p.stem: p.read_bytes() for p in (ROOT / "std").glob("*.lite")}
        project = resolver["PROTOCOL"]["v04_summary"]
        extra = list(history["standard_extensions"]())
        rows = [dict(e, event="Use", state="deferred") for e in extra]
        old = dict(event="Use", state="deferred", file="std.path", start=10)
        counts = dict(NAMES, uses=5, deferred=5)
        self.assertEqual(project([old, *rows, counts], std), NAMES)
        self.assertEqual(counts["uses"], 5)
        with self.assertRaisesRegex(ValueError, "missing additional deferrals"):
            project([old, *rows[:-1], counts], std)
        with self.assertRaisesRegex(ValueError, "changed historical prefix"):
            project([counts], {**std, "std.fs": b"changed"})


if __name__ == "__main__":
    unittest.main()
