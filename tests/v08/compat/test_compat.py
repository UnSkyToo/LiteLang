"""Synthetic controls. Do not load a real holdout or execute a compiler."""
from copy import deepcopy
from pathlib import Path
import sys
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/v08/compat"))
import pair
from audit import decide
from cases import Case
from evidence import RUNS, digest, encode
from projection import declarations, relocate
from variant import closed


class Controls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = RUNS / "compat" / str(time.time_ns())
        cls.work.mkdir(parents=True)

    def test_symbols(self):
        case = Case("lex/error-after-new-symbols", "lexer", [], b":^@x", None, 1)
        rows = [dict(kind=k, start=a, end=b) for k, a, b in pair.RULES["changes"][case.key]]
        self.assertTrue(decide(case, 0, b"".join(map(encode, rows)), None, None, None))
        for change in ({"kind": "Word"}, {"end": 4}):
            bad = deepcopy(rows)
            bad[2].update(change)
            with self.assertRaisesRegex(ValueError, "lexical migration"):
                decide(case, 0, b"".join(map(encode, bad)), None, None, None)

    def test_suffix(self):
        case = Case("lex/not-syntax", "lexer", [], b"", None, 0)
        data = encode(dict(kind="Error", start=3, end=4, code="E9999"))
        with self.assertRaisesRegex(ValueError, "approved"):
            decide(case, 1, data, None, None, None)
        with self.assertRaisesRegex(ValueError, "invalid suffix"):
            decide(case, 1, data, None, None, ["E9998", "synthetic"])
        with self.assertRaisesRegex(ValueError, "invalid suffix"):
            decide(case, 1, data, None, None, ["E0015", "integer_suffix"])
        good = encode(dict(kind="Error", start=3, end=4, code="E0015"))
        with self.assertRaisesRegex(ValueError, "suffix exit"):
            decide(case, 0, good, None, None, ["E0015", "integer_suffix"])
        self.assertTrue(decide(case, 1, good, None, None, ["E0015", "integer_suffix"]))

    def test_owner(self):
        std = {"std.demo": b"A X B X"}
        table, owners = {}, {}
        for start, name in ((0, "A"), (4, "B")):
            declarations(dict(file="std.demo", kind="type", name=name, start=start, end=start+1), std, table, owners)
            declarations(dict(file="std.demo", kind="field", name="X", start=start+2, end=start+3,
                              scope=dict(start=start, end=start+3)), std, table, owners)
        a = dict(file="std.demo", start=2, end=3)
        b = dict(file="std.demo", start=6, end=7)
        relocate(a, table)
        relocate(b, table)
        self.assertNotEqual(a, b)
        with self.assertRaisesRegex(ValueError, "unknown std"):
            relocate(dict(file="std.demo", start=1, end=2), table)

    def test_custody(self):
        directory = self.work / "custody"
        directory.mkdir()
        provider = directory / "test-only"
        provider.write_bytes(b"synthetic")
        plan = dict(provider=dict(path=str(provider), sha256=closed.sha(provider)), sealed="x", executor="y",
                    custody={}, kit=str(directory))
        for name in ("source", "criteria", "kit_manifest", "lock"):
            plan[name] = dict(path=str(directory / name), sha256=name)

        def fake(args, stdout, **kw):
            req = closed.read(args[4])
            if req["label"] == "stale":
                req.update(nonce="stale")
            proof = directory / (req["label"] + ".proof")
            closed.save(proof, dict(request=req, files={provider.name: closed.sha(provider)}))
            stdout.write(encode(dict(request=req, status="prepared", cleanup=True,
                                     evidence=proof.name, sha256=closed.sha(proof))))
            return type("Process", (), dict(returncode=0))

        with patch.object(closed.subprocess, "run", fake):
            closed.call(plan, directory, "ok", "prepare", directory)
            with self.assertRaisesRegex(ValueError, "wrong private receipt"):
                closed.call(plan, directory, "stale", "prepare", directory)

    def test_restore(self):
        d = self.work / "roundtrip"
        d.mkdir()
        runs = {}
        for label in ("base", "changed", "restored"):
            folder = d / label
            folder.mkdir()
            value = b"changed" if label == "changed" else b"same"
            closed.save(folder / "inputs", dict(files={"selfhost/src/test.lite": digest(value)}))
            source = closed.sha(folder / "inputs")
            receipt = dict(audit=True, status="complete", source=source, lock="lock", targets={}, install={})
            for tool in ("lite", "native"):
                data = tool.encode()+value
                (folder / (tool+".exe")).write_bytes(data)
                receipt["install"][tool+".exe"] = digest(data)
                receipt["targets"][tool] = dict(exe=dict(sha256=digest(data)))
            closed.save(folder / "record", receipt)
            runs[label] = dict(path=str(folder / "record"), sha256=closed.sha(folder / "record"),
                               manifest=str(folder / "inputs"), subject=source, install=str(folder))
        proof = d / "nonce" / "prepared"
        proof.parent.mkdir()
        closed.save(proof, dict(request=dict(mode="prepare", source=runs["base"]["subject"], nonce="nonce",
                                             criteria="V", lock="lock", sealed="test", executor="test", kit="kit"),
                                files={"base/inputs": runs["base"]["subject"]},
                                change={"selfhost/src/test.lite": digest(b"changed")}))
        plan = dict(runs=runs, source=dict(path=runs["base"]["manifest"], sha256=runs["base"]["subject"]),
                    criteria=dict(sha256="V"), sealed="test", executor="test", kit_manifest=dict(sha256="kit"),
                    prepared=dict(path=str(proof), sha256=closed.sha(proof)), lock=dict(sha256="lock"))
        self.assertEqual(len(closed.receipts(plan)), 3)
        for label, other, error in (("changed", "base", "wrong source"), ("restored", "base", "reused")):
            bad = deepcopy(plan)
            bad["runs"][label] = runs[other]
            with self.assertRaisesRegex(ValueError, error):
                closed.receipts(bad)


if __name__ == "__main__":
    unittest.main()
