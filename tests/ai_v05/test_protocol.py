"""Protocol-only tests. No AI dispatch and no valid answers or blind logs."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
import trials_v05 as cli
from packets import TASKS, interaction, load, prepare, ranges
from hidden.oracle import apply, budget, verify_budget


class Protocol(unittest.TestCase):
    def setUp(self):
        cli.BASE.mkdir(parents=True, exist_ok=True)
        self.tmp = tempfile.TemporaryDirectory(dir=cli.BASE, prefix="protocol-")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.lite = ROOT / "target/debug/lite.exe"

    def invoke(self, *args):
        return subprocess.run([sys.executable, "-I", self.root / "entry/ask.py", *args],
                              cwd=self.root, capture_output=True, timeout=10)

    def test_slots(self):
        for task in TASKS.values():
            for name, (start, end) in ranges(task).items():
                self.assertEqual(task.source.encode()[start:end].decode(), task.slots[name])
            self.assertEqual(apply(task, task.slots), (task.source, []))
            with self.assertRaises(ValueError):
                apply(task, {"../../x": ""})

    def test_base(self):
        prepare(self.lite, self.root, "budget", "base")
        record = load(self.root / "record.json")
        self.assertEqual(self.invoke("type").returncode, 2)
        self.assertEqual(self.invoke("start").returncode, 0)
        self.assertEqual(self.invoke("type").returncode, 2)
        self.assertEqual(self.invoke("check", "--apply").returncode, 2)
        self.assertEqual(self.invoke("../inputs").returncode, 2)
        self.assertEqual(self.invoke("next-gaps").returncode, 2)
        self.assertNotIn("type", record["allowed"])
        self.assertEqual(budget(record), verify_budget(self.lite, self.root, record)["starts"])

    def test_reads(self):
        prepare(self.lite, self.root, "budget", "plus")
        record = load(self.root / "record.json")
        calls = ["start", "gaps", "next-gaps", "type", "type"]
        output = [self.invoke(k).stdout for k in calls]
        for data, k in zip(output[1:], calls[1:]):
            self.assertEqual(data, record["records"][k]["stdout"].encode())
            self.assertLessEqual(len(data), 4096)
        metrics = interaction(self.root, record)
        self.assertEqual(metrics["bytes"], sum(map(len, output)))
        self.assertEqual(metrics["extra_bytes"], sum(map(len, output[1:])))
        self.assertEqual(metrics["check_rounds"], 1)
        self.assertEqual(metrics["json_bytes"], metrics["extra_bytes"] + record["records"]["check"]["bytes"])
        self.assertEqual(len(metrics["extra_reads"]), 4)
        log = self.root / "entry/reads.jsonl"
        rows = log.read_bytes().splitlines()
        rows[1] = json.dumps(dict(json.loads(rows[1]), bytes=0)).encode()
        log.write_bytes(b"\n".join(rows) + b"\n")
        with self.assertRaisesRegex(ValueError, "changed read"):
            interaction(self.root, record)

    def test_seal_and_invalid_packet(self):
        suite = self.root / "protocol"
        folder = suite / "loop-plus"
        prepare(self.lite, folder, "loop", "plus")
        cli.write(suite / "manifest.json", {"rounds": {"loop-plus": cli.freeze(folder)}})
        script = folder / "entry/ask.py"
        subprocess.run([sys.executable, "-I", script, "start"], capture_output=True, check=True)
        (folder / "entry/sealed").touch()
        self.assertNotEqual(subprocess.run([sys.executable, "-I", script, "ownership"],
                                           capture_output=True).returncode, 0)
        identity = cli.compiler(self.lite)
        _, record, metrics = cli.read_round(suite, "loop-plus")
        # Malformed transport bytes only. Keep protocol tests outside blind results.
        attempt = suite / "grades/loop-plus/attempt-01"
        metrics["instruction_bytes"] = 0
        cli.write(attempt / "instruction.txt", b"")
        cli.write(attempt / "operator.json", {"instruction_sha256": cli.digest(b"")})
        report = cli.judge(self.lite, identity, folder, record, metrics, b"\xff", "protocol-error", attempt)
        self.assertFalse(report["passed"])
        self.assertEqual((attempt / "reply.txt").read_bytes(), b"\xff")
        self.assertIn("first_difference", report)
        args = SimpleNamespace(lite=self.lite, suite="protocol", trial=None)
        with patch.object(cli, "BASE", self.root):
            self.assertFalse(cli.replay(args))
        summary = load(next(self.root.glob("replay-*/summary.json")))
        row = summary["trials"]["loop-plus"]["attempts"][0]
        self.assertEqual(row["original_difference"], row["difference"])


if __name__ == "__main__":
    unittest.main()
