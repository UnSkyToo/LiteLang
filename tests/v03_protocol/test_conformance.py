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


def events(case):
    return [*case.nodes, *(dict(event="Diagnostic", **d) for d in case.diagnostics or []),
            dict(event="Summary", version=1, status="error" if case.exit else "ok",
                 bytes=len(case.data), nodes=len(case.nodes), errors=len(case.diagnostics or []),
                 truncated=False)]


def serialize(items):
    return b"".join(json.dumps(item, sort_keys=True).encode() + b"\n" for item in items)


def validate(case, data):
    driver["validate"](case, data, driver["Result"]())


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
                    for expected in case.diagnostics or []:
                        if expected.get("found", "EOF") != "EOF":
                            start = expected["start"]
                            value = expected["found"].encode()
                            self.assertEqual(case.data[start:expected.get("end", start + len(value))], value)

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
