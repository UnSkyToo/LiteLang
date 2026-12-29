"""python -I tests/v06/diff/test_diff.py. No candidate or compiler required."""

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tools"))
from v06_diff.fault import mutate
from v06_diff.model import Case, EXPECTED, PLAIN, parameters, evaluate
from v06_diff.runner import Incomplete, Runner, compare, sha
from v06_diff.suite import configurations, run_case, reduce_case, restore, same_failure


class Model(unittest.TestCase):
    def test_frozen_sources(self):
        texts = (ROOT / "docs/experiments/verification-v0.5.0.md").read_text("utf8")
        minimal, original = re.findall(r"\x60{3}csharp\n(.*?)\x60{3}", texts, re.S)
        self.assertEqual(Case("random", 60000).source(), original.encode())
        self.assertEqual(Case("slt-sle", 60000, values=(0,), stage=2, inputs=(0,)).source(),
                         minimal.encode())
        self.assertEqual(Case("random", 60000, True).source(), original.replace(
            "if (x < n && Visit(x)) { b.Add(Step(x, n)?); }",
            "if (x < n) { if (Visit(x)) { b.Add(Step(x, n)?); } }").encode())
        homepage = (ROOT / "docs/design/v0.6.0/README.md").read_text("utf8")
        self.assertEqual(Case("boundary").source(),
                         re.search(r"\x60{3}csharp\n(.*?)\x60{3}", homepage, re.S)[1].encode())

    def test_independent_paths(self):
        for n, text in enumerate(["sum 0\n", "visit 0\nvisit 0\nsum 0\n",
                                  "visit 0\nvisit 0\nvisit 1\nsum 10\n",
                                  "visit 0\nvisit 0\nvisit 2\nvisit 2\nvisit 1\nerror\n"]):
            expected = evaluate(parameters(60000), n)
            self.assertEqual(expected["stdout"], text)
            self.assertEqual(expected["exit"], 42 if n < 3 else 13)

    def test_domain_and_work(self):
        first = {}
        programs = set()
        counts = Counter()
        for seed in range(60000, 60024):
            p = parameters(seed)
            first.setdefault((p.comparison, p.op), seed)
            for nested in (False, True):
                c = Case("random", seed, nested)
                programs.add(c.source())
                for profile, probe, side, mir in configurations(c):
                    counts[side, probe] += len(c.domain)
                    for n in c.domain:
                        counts[side, probe, c.expected(n)["exit"]] += 1
        self.assertEqual(len(programs), 48)
        self.assertEqual(tuple(first.values()), PLAIN)
        for side in ("seed", "selfhost"):
            self.assertEqual(counts[side, True], 576)
            self.assertEqual(counts[side, False], 72)
            self.assertEqual(counts[side, True, 13], 144)
            self.assertEqual(counts[side, True, 42], 432)
        self.assertEqual(len(set(configurations(Case("boundary")))), 18)
        self.assertNotIn(Case("random", 61000).source(), programs)


class Observation(unittest.TestCase):
    def test_side_effects(self):
        expected = EXPECTED["files"][0]
        raw = dict(exit=42, stdout=b"written\npreserved\n", stderr=b"", files={"out.txt": sha("雪\n".encode())})
        self.assertIsNone(compare(expected, raw, False)[0])
        for key, value in (("exit", 13), ("stdout", b"preserved\nwritten\n"),
                           ("stdout", b"written\npreserved\r\n"), ("stdout", raw["stdout"]*2),
                           ("stderr", b"x"), ("files", {}), ("files", {"out.txt": sha(b"wrong")})):
            self.assertEqual(compare(expected, {**raw, key: value}, False)[0]["field"], key)

    def test_owners_and_roots(self):
        for family, line, wrong in [
            ("snapshot", b"lite:list copies=2 retains=1 releases=3\r\n", b"releases=2"),
            ("roots", b"lite:gc live=3\r\nlite:gc live=0\r\n", b"live=1"),
        ]:
            exp = EXPECTED[family][0]
            report = b"lite:alloc calls=17 live=0\r\n"
            actual = dict(exit=42, stdout=exp["stdout"].encode(), stderr=line+report, files={})
            self.assertIsNone(compare(exp, actual, True)[0])
            for err in [b"", report, line+report*2, line+report.replace(b"live=0", b"live=1"),
                        line[:line.rindex(b" ")+1]+wrong+b"\r\n"+report]:
                self.assertIsNotNone(compare(exp, {**actual, "stderr": err}, True)[0])

    def test_exact_ir_site(self):
        op = b"  %v = icmp slt i32 %a, %b\n"
        self.assertEqual(mutate(op), (op.replace(b"slt", b"sle"), op.index(b"slt")))
        for ir in [op*2, b"; icmp slt i32 0, 9", op.replace(b"i32", b"i64")]:
            with self.assertRaises(Incomplete):
                mutate(ir)


class Simulated(Runner):
    """Unit test doubles, never an executable backend or a source of expectations."""
    wrong = ()
    bad_exit = False

    def build(self, folder, side, profile, probe, mir, case, emit=False):
        self.case = case
        self.assert_source = (folder / "main.lite").read_bytes()
        if emit:
            ir = folder / "test.ll"
            ir.write_bytes(b"%v = icmp slt i32 0, %n\n")
            return ir
        return folder / "unused.exe"

    def execute(self, folder, exe, n, probe, side, expected):
        out = expected["stdout"].encode()
        rc = expected["exit"]
        if side in self.wrong:
            out = b"bad\n" + out
        if side == "mutant" and n == 0:
            out = b"visit 0\n"*self.case.p.values.count(0) + out
            rc = 43 if self.bad_exit else rc
        actual = dict(exit=rc, stdout=out, files={}, stderr=b"lite:alloc calls=1 live=0\r\n" if probe else b"")
        return actual, compare(expected, actual, probe)[0]


class Execution(unittest.TestCase):
    def setUp(self):
        parent = ROOT / "target/v06/random"
        parent.mkdir(parents=True, exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def cli(self, *args):
        env = dict(os.environ, LITE_VERIFY_ROOT=str(self.root))
        env.pop("LITE_VERIFY_SEED", None)
        return subprocess.run([sys.executable, "-I", ROOT/"tools/v06_diff.py", *args],
                              env=env, capture_output=True, timeout=10)

    def test_matrix(self):
        runner = Simulated(self.root)
        for sides, status in [((), "passed"), (("seed", "selfhost"), "failed"),
                              (("selfhost",), "diverged")]:
            runner.wrong = sides
            result = run_case(runner, Case("boundary"), status)
            self.assertEqual(result["status"], status)
            self.assertEqual(len(list((self.root/status).glob("*/main.lite"))), 18)
            if sides:
                self.assertEqual(result["difference"]["offset"], 0)

    def test_no_unsigned_replay(self):
        runner = Simulated(self.root)
        runner.wrong = ("selfhost",)
        c = Case("random", 61000)
        result = run_case(runner, c, "saved")
        self.assertEqual(restore(self.root/"saved"), (c, result))
        path = self.root/"saved/case.json"
        path.write_bytes(path.read_bytes().replace(b'"argv":[]', b'"argv":["unexpected"]'))
        with self.assertRaises(Incomplete):
            restore(self.root/"saved")
        path.write_text(json.dumps(c.plan()), "utf8")
        (self.root/"saved/main.lite").write_text("other", "utf8")
        with self.assertRaises(Incomplete):
            restore(self.root/"saved")

    @patch("v06_diff.fault.assemble", return_value=None)
    def test_reduction(self, assemble):
        runner = Simulated(self.root)
        c = Case("slt-sle", 60000, inputs=(0,))
        result = run_case(runner, c, "case")
        self.assertTrue(result["witness"])
        reduced = reduce_case(runner, c, result)
        self.assertEqual(reduced["status"], "passed")
        self.assertEqual(reduced["reduced_bytes"], 113)
        self.assertEqual(restore(reduced["directory"])[1]["extra_visits"], 1)
        self.assertEqual((self.root/"case/main.lite").read_bytes(), c.source())
        runner.bad_exit = True
        bad = run_case(runner, c, "bad")
        self.assertFalse(same_failure(result, bad))
        with self.assertRaisesRegex(Incomplete, "no longer reproducible"):
            reduce_case(SimulatedExitMismatch(self.root/"bad"), c, result)

    def test_cli(self):
        for argv in (["--random", "--seed", "-1"], ["--random", "--count", "0"],
                     ["--diff", "--seed", "1"], ["--random", "--json-version", "1"],
                     ["--diff", "--random"], ["--random", "--fixed", "--bogus"]):
            proc = self.cli(*argv)
            self.assertEqual(proc.returncode, 2)
            self.assertFalse(json.loads(proc.stdout)["ok"])
        proc = self.cli("--random", "--fixed", "--seed", "60000", "--json")
        data = json.loads(proc.stdout)
        self.assertEqual(data["version"], 2)
        self.assertEqual(proc.returncode, 2)
        self.assertEqual(data["completed"], 0)
        self.assertEqual(data["duplicates"], 2)
        self.assertEqual(data["planned"]["seed_probe"], 576)
        self.assertTrue(proc.stdout.endswith(b"\n"))
        proc = self.cli("--diff", "--case", "boundary", "--max-bytes", "160")
        self.assertLessEqual(len(proc.stdout), 160)
        self.assertGreater(json.loads(proc.stdout)["minimum_bytes"], 160)
        proc = self.cli("--diff", "--max-bytes", "2")
        self.assertEqual(proc.stdout, b"")
        self.assertIn(b"budget_too_small", proc.stderr)

    def test_timeout_evidence(self):
        with self.assertRaises(Incomplete) as ctx:
            Runner(self.root, 1).command(self.root, [sys.executable, "-I", "-c",
                "import time; time.sleep(30)"], "timeout")
        self.assertEqual(ctx.exception.status, "timeout")
        self.assertTrue(json.loads((self.root/"timeout.json").read_bytes())["timeout"])


class SimulatedExitMismatch(Simulated):
    bad_exit = True


if __name__ == "__main__":
    unittest.main()
