"""Driver self-tests. Run with python -I tests/v03_protocol/test_conformance.py."""

import base64
import copy
import json
from pathlib import Path
import runpy
import subprocess
import sys
import unittest
import zlib

driver = runpy.run_path(str(Path(__file__).resolve().parents[2] / "tools/parser_conformance.py"))
corpus = driver["CORPUS"]
main, hole, empty, *_ = corpus["manual"]()


def events(case, version=3):
    return [*case.nodes, *(dict(event="Diagnostic", **d) for d in case.diagnostics or []),
            dict(event="Summary", version=version, status="error" if case.exit else "ok",
                 bytes=len(case.data), nodes=len(case.nodes), errors=len(case.diagnostics or []),
                 truncated=False)]


def serialize(items):
    return b"".join(json.dumps(item, sort_keys=True).encode() + b"\n" for item in items)


def validate(case, data, version=3):
    driver["validate"](case, data, driver["Result"](), version)


def emit(items, exit_code=0):
    program = (f"import sys;sys.stdin.buffer.read();sys.stdout.buffer.write({serialize(items)!r});"
               f"sys.exit({exit_code})")
    return [sys.executable, "-I", "-B", "-c", program]


class Contract(unittest.TestCase):
    def test_documented_coordinates(self):
        self.assertEqual(main.data, b"int Main() { return 1; }")
        self.assertEqual([(x["start"], x["end"]) for x in main.nodes],
                         [(0, 24), (0, 24), (0, 3), (4, 8), (11, 24), (13, 22), (20, 21)])
        self.assertEqual(hole.data, b"int Main() { return 1 + ; }")
        self.assertEqual(hole.nodes[-1], dict(event="Node", kind="ErrorExpr", role="right",
                                              start=24, end=24, children=0, code="E0005"))

    def test_handwritten_trees_and_diagnostic_offsets(self):
        seen = set()
        for group in ("manual", "syntax", "recovery", "generated", "fatal"):
            for case in corpus[group]():
                with self.subTest(case=case.name):
                    self.assertNotIn(case.name, seen)
                    seen.add(case.name)
                    if case.nodes is not None:
                        validate(case, serialize(events(case)))
                        validate(case, serialize(events(case, 2)), 2)
                        validate(case, serialize(events(case, 1)), 1)
                    for expected in case.diagnostics or []:
                        if expected.get("found", "EOF") != "EOF":
                            start = expected["start"]
                            value = expected["found"].encode()
                            self.assertEqual(case.data[start:expected.get("end", start + len(value))], value)

    def test_protocol_version_is_mandatory(self):
        for version in (1, 2, 3):
            for wrong in {1, 2, 3} - {version}:
                with self.assertRaisesRegex(ValueError, "Summary"):
                    validate(main, serialize(events(main, version)), wrong)

    def test_source_coverage(self):
        root = driver["ROOT"]
        old = {case.name: case.data for case in driver["source_cases"](1)}
        legacy = {case.name: case.data for case in driver["source_cases"](2)}
        current = {case.name: case.data for case in driver["source_cases"](3)}
        for label, data in old.items():
            path = "tests/fixtures/v03/" + label if label.startswith("selfhost/") else label
            self.assertEqual(legacy[path], data, path)
        for label, data in legacy.items():
            path = "tests/fixtures/v04/" + label if label.startswith(("selfhost/", "std/")) else label
            self.assertEqual(current[path], data, path)
        for folder in ("selfhost/src", "std"):
            for source in (root / folder).rglob("*.lite"):
                if source.is_file():
                    path = source.relative_to(root).as_posix()
                    self.assertEqual(current[path], source.read_bytes(), path)

    def test_v2_handwritten_trees(self):
        names = set()
        for case in driver["V2"]["cases"](corpus):
            with self.subTest(case=case.name):
                self.assertNotIn(case.name, names)
                names.add(case.name)
                validate(case, serialize(events(case, 2)), 2)
                if case.name in ("v2/contextual-words", "v2/empty-call", "v2/plain-borrow", "v2/missing-alias"):
                    validate(case, serialize(events(case, 1)), 1)
                else:
                    with self.assertRaisesRegex(ValueError, "v2 syntax"):
                        validate(case, serialize(events(case, 1)), 1)

    def test_v3_handwritten_trees_and_projections(self):
        legacy = {c.name: c for c in driver["V2"]["cases"](corpus)}
        seen = set()
        for case in driver["cases"]():
            if case.name == "v3/batch":
                break
            self.assertNotIn(case.name, seen)
            seen.add(case.name)
            with self.subTest(case=case.name):
                if case.name in legacy:
                    old = legacy[case.name]
                    self.assertEqual(old.data, case.data)
                    if case.name == "v2/borrow-on-method":
                        self.assertEqual((old.exit, case.exit), (1, 0))
                        self.assertEqual(old.diagnostics[0]["code"], "E1503")
                        with self.assertRaisesRegex(ValueError, "borrowed parameter mode"):
                            validate(old, serialize(events(old)))
                    else:
                        self.assertEqual(events(old), events(case))
                if case.nodes is not None:
                    validate(case, serialize(events(case)))
                    if case.name.startswith("v3/") and any(n["kind"] in driver["V3_KINDS"] for n in case.nodes):
                        with self.assertRaises(ValueError):
                            validate(case, serialize(events(case, 2)), 2)
        self.assertFalse(set(legacy) - seen)

    def test_archived_v2_inputs(self):
        path = driver["FROZEN"] / "tests/v03_protocol"
        for filename in ("parser_cases.py", "parser_v2_cases.py", "nodes.txt", "nodes-v2.txt"):
            self.assertEqual((path / filename).read_bytes(), Path(__file__).with_name(filename).read_bytes())
        self.assertEqual(sum(1 for _ in driver["cases"](2)), 199)

    def test_v3_structure_without_an_oracle(self):
        cases = {c.name: c for c in driver["V3"]["cases"](corpus)}
        for label, selector, fields in (
            ("contextual-fn", dict(role="annotation"), dict(role="value")),
            ("callback", dict(mode="borrow_mut"), dict(mode="borrow")),
            ("callback", dict(kind="FunctionArg", mode="mut"), dict(mode="read")),
            ("callback", dict(kind="FunctionType", mode="borrow"), dict(mode="move")),
            ("captures", dict(kind="Capture", mode="mut"), dict(mode="read")),
            ("captures", dict(kind="LambdaParam"), dict(role="capture")),
            ("captures", dict(kind="LambdaParam", mode="move"), dict(mode="mut")),
            ("captures", dict(kind="Lambda"), dict(mode="read")),
            ("method-call", dict(text="Attach"), dict(text="Att")),
            ("implementation", dict(role="implements"), dict(text="api.Other")),
            ("implementation", dict(role="bound"), dict(role="parameter")),
            ("interface", dict(role="constraint"), dict(role="type_param")),
        ):
            original = cases["v3/" + label]
            items = copy.deepcopy(events(original))
            next(e for e in items if driver["matches"](e, selector)).update(fields)
            with self.subTest(label=label, fields=fields), self.assertRaises(ValueError):
                validate(corpus["Case"]("structure", original.data), serialize(items))

    def test_v2_structure_even_without_oracle(self):
        cases = {c.name: c for c in driver["V2"]["cases"](corpus)}
        for label, selector, fields in [
            ("import", dict(text="syntax.scanner"), dict(text="syntax.other")),
            ("import", dict(role="alias"), dict(text="scanner")),
            ("implements", dict(kind="TypeDecl"), dict(flags=["key", "pub"])),
            ("implements", dict(role="implements"), dict(text="Named")),
            ("interface", dict(kind="Function"), dict(flags=["pub", "mut"])),
            ("borrow", dict(mode="borrow"), dict(mode="mut")),
            ("borrow", dict(mode="borrow"), dict(text="T")),
            ("borrow", dict(role="parameter"), dict(mode="borrow")),
            ("borrow", dict(role="bound"), dict(role="implements")),
            ("Set/explicit", dict(role="type_arg"), dict(role="arg")),
            ("Set/inferred", dict(kind="Collection"), dict(text="Dictionary")),
            ("Dictionary/explicit", dict(kind="Pair"), dict(kind="Binary", op="+")),
            ("Dictionary/inferred", dict(kind="Pair"), dict(role="key")),
            ("list-spread", dict(kind="Spread"), dict(role="value")),
        ]:
            original = cases["v2/" + label]
            case = corpus["Case"]("structure", original.data)
            items = copy.deepcopy(events(original, 2))
            next(e for e in items if driver["matches"](e, selector)).update(fields)
            with self.subTest(label=label, fields=fields), self.assertRaises(ValueError):
                validate(case, serialize(items), 2)

    def test_borrow_recovery_without_oracle(self):
        original = next(c for c in driver["V2"]["cases"](corpus) if c.name == "v2/borrow-on-record")
        case = corpus["Case"]("modifier", original.data, 1)
        validate(case, serialize(events(original)))
        for fields in (dict(recovery="error_node"), dict(found="borrow"), dict(expected=["identifier"]),
                       dict(skipped=dict(start=7, end=15)),
                       dict(start=14, end=15, skipped=dict(start=14, end=15))):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                broken = events(original)
                broken[-2].update(fields)
                validate(case, serialize(broken))

        # Even with consistent totals, silently dropping the modifier is invalid.
        missing = events(original)
        missing.pop(-2)
        missing[-1].update(status="ok", errors=0)
        with self.assertRaisesRegex(ValueError, "modifier"):
            validate(corpus["Case"]("silent", original.data), serialize(missing))

        # An ordinary parameter named borrow is not a rejected modifier.
        plain = next(c for c in driver["V2"]["cases"](corpus) if c.name == "v2/plain-borrow")
        extra = events(plain)
        at = plain.data.index(b"borrow")
        extra.insert(-1, dict(event="Diagnostic", code="E1503", recovery="synchronize",
                              start=at, end=at + 6, skipped=dict(start=at, end=at + 6)))
        extra[-1].update(status="error", errors=1)
        with self.assertRaisesRegex(ValueError, "modifier"):
            validate(corpus["Case"]("spurious", plain.data, 1), serialize(extra))

    def test_jsonl(self):
        good = serialize(events(empty))
        for data in (good + good, good[:-1], good + b"\n", b"\xef\xbb\xbf" + good,
                     good.replace(b"\n", b"\r\n"), good.replace(b"{", b'{"event":"Node",', 1),
                     good.replace(b"false", b"NaN"), b"[]\n", good + b"\xff\n"):
            with self.subTest(output=data), self.assertRaises(ValueError):
                validate(empty, data)

    def test_tree_even_without_oracle(self):
        case = corpus["Case"]("structure", main.data)
        for index, fields in [(0, dict(end=23)), (0, dict(children=0)), (1, dict(children=4)),
                              (2, dict(start=-1)), (2, dict(role="name")), (2, dict(text="")),
                              (3, dict(start=1)), (3, dict(children=False)), (4, dict(kind="Unknown")),
                              (5, dict(flags=[])), (6, dict(end=23)), (6, dict(text="2")),
                              (7, dict(version=True)), (7, dict(nodes=6)), (7, dict(truncated=0))]:
            with self.subTest(index=index, fields=fields), self.assertRaises(ValueError):
                broken = copy.deepcopy(events(main))
                broken[index].update(fields)
                validate(case, serialize(broken))

    def test_recovery_even_without_oracle(self):
        case = corpus["Case"]("error", hole.data, 1)
        for index, fields in [(-2, dict(found=",")), (-2, dict(recovery="stop")),
                              (-3, dict(end=25)), (-3, dict(code="E0006")),
                              (-1, dict(status="ok")), (-1, dict(errors=0))]:
            with self.subTest(index=index, fields=fields), self.assertRaises(ValueError):
                broken = copy.deepcopy(events(hole))
                broken[index].update(fields)
                validate(case, serialize(broken))

    def test_zero_width_argument_and_synchronization(self):
        node = corpus["node"]
        value = corpus["call"](corpus["name"]("F"), node("ErrorExpr", code="E0005"),
                               corpus["integer"]("1"))
        case = corpus["exact"]("missing-first", corpus["function"](value),
                               diagnostics=[corpus["expression_error"](22, ",")])
        validate(case, serialize(events(case)))
        case = corpus["exact"]("damaged", ("decl", node("ErrorDecl", "foo );", code="E0005")),
                               diagnostics=[dict(code="E0005", start=4, end=5, found=")",
                                                 expected=["declaration"], recovery="synchronize",
                                                 skipped=dict(start=0, end=6))])
        validate(case, serialize(events(case)))
        broken = copy.deepcopy(events(case))
        broken[-2]["skipped"]["start"] = 1
        with self.assertRaisesRegex(ValueError, "unmatched error node"):
            validate(case, serialize(broken))

    def test_report_and_shared_omission(self):
        valid = emit(events(main))
        bad = copy.deepcopy(events(main))
        bad[2]["text"] = "void"
        wrong = emit(bad)
        for reference in (valid, wrong):
            record = driver["compare"](main, {"reference": reference, "parser": wrong})
            self.assertFalse(record["ok"])
            self.assertEqual(record["first_difference"]["event_index"], 2)
            self.assertIn("/return[0]:Type", record["first_difference"]["parser"]["path"])
            self.assertEqual(zlib.decompress(base64.b64decode(record["input"]["zlib_base64"])), main.data)
        self.assertTrue(driver["compare"](main, {"reference": valid, "parser": valid})["ok"])

    def test_process_limits(self):
        execute = driver["execute"]
        cmd = [sys.executable, "-I", "-B", "-c"]
        blocked = corpus["Case"]("blocked", b" " * 200_000)
        with self.assertRaises(subprocess.TimeoutExpired):
            execute(cmd + ["import time; time.sleep(30)"], blocked, 0.5)
        for stream in ("stdout", "stderr"):
            with self.assertRaisesRegex(ValueError, stream + " limit"):
                execute(cmd + [f"import sys; sys.{stream}.buffer.write(b'x' * 500000)"], empty, 5)

    def test_precut_pipe(self):
        program = """import sys
sys.stdin.buffer.read()
try:
    sys.stdout.buffer.write(b'x' * 65536)
    sys.stdout.buffer.flush()
except OSError:
    sys.stderr.buffer.write(b'write failed')
    sys.exit(2)
"""
        case = next(corpus["streams"]())
        result = driver["run"]([sys.executable, "-I", "-B", "-c", program], case)
        self.assertEqual(result.failure, "")
        self.assertEqual(result.exit, 2)


if __name__ == "__main__":
    unittest.main()
