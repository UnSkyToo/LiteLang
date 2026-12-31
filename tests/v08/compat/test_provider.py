"""Process-level synthetic A60 adapter tests. No access to private inputs or real stage trees."""
from copy import deepcopy
from pathlib import Path
import sys
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/v08/compat/variant"))
import closed

# Public dummy process protocol. The test uses no private operation or real compiler.
WORKER = """
import sys
from pathlib import Path
p = Path(__file__).resolve().parent
root = p.parents[1] / "variant" / "sample"
root.mkdir(parents=True)
assert (p / "sealed.json").read_bytes() == b"placeholder"
mode = sys.argv[1]
if mode == "prepare":
    for version, data in (("base", b"old"), ("changed", b"new")):
        f = root / version / "selfhost/src/demo.lite"
        f.parent.mkdir(parents=True)
        f.write_bytes(data)
    print(root)
else:
    for suffix in ("json", "out", "err"):
        (root / ("dummy." + suffix)).write_bytes(b"example")
    print("ok", mode, root)
"""


def item(path):
    return dict(path=str(path), sha256=closed.sha(path))


class Process(unittest.TestCase):
    def setUp(self):
        repo = Path(__file__).resolve().parents[3]
        self.root = repo / "target/v08/V/compat" / str(time.time_ns())
        self.root.mkdir(parents=True)
        d = self.root / "空格 样本"
        d.mkdir()
        self.directory = d
        self.source = d / "source"
        f = self.source / "selfhost/src/demo.lite"
        f.parent.mkdir(parents=True)
        f.write_bytes(b"old")
        closed.save(d / "S", {"files": {"selfhost/src/demo.lite": closed.sha(f)}})
        for name in ("V", "lock", "placeholder", "lite.exe", "native.exe"):
            (d / name).write_bytes(b"placeholder")
        (d / "worker").write_text(WORKER, encoding="utf-8")
        kit = d / "bin"
        kit.mkdir()
        for tool in ("opt.exe", "llc.exe", "lld-link.exe"):
            (kit / tool).write_bytes(b"synthetic kit")
        closed.save(d / "kit.json", {"bin/" + p.name: closed.sha(p) for p in kit.iterdir()})
        # Only this fixture supplies synthetic identities. The installed CLI pins the production provider.
        shim = d / "test-only.py"
        shim.write_text("import sys\nsys.path.insert(0, " + repr(str(closed.PROVIDER.parent)) +
                        ")\nimport provider\nprovider.EXECUTOR = " + repr(closed.sha(d / "worker")) +
                        "\nprovider.SEALED = " + repr(closed.sha(d / "placeholder")) +
                        "\nprovider.main()\n", encoding="utf-8")
        self.plan = dict(provider=item(shim), executor=closed.sha(d / "worker"), sealed=closed.sha(d / "placeholder"),
                         custody=dict(executor=str(d / "worker"), sealed=str(d / "placeholder")),
                         source=item(d / "S"), criteria=item(d / "V"), lock=item(d / "lock"),
                         kit_manifest=item(d / "kit.json"), kit=str(d))
        self.plan["runs"] = {k: dict(subject="other" if k == "changed" else closed.sha(d / "S"))
                             for k in ("base", "changed", "restored")}

    def test_roundtrip(self):
        d = self.directory
        plan = deepcopy(self.plan)

        def execute(mode, name):
            plan["mode"] = mode
            path = d / (name + ".json")
            closed.save(path, plan)
            output = d / name
            with (
                patch.object(closed, "EXECUTOR", plan["executor"]),
                patch.object(closed, "SEALED", plan["sealed"]),
                patch.object(closed, "PROVIDER", Path(plan["provider"]["path"])),
                patch.object(sys, "argv", ["test", str(path), closed.sha(path), str(output)]),
            ):
                closed.main()
            return output

        plan["copy"] = str(self.source)
        prepared = execute("prepare", "first")
        reply = closed.read(prepared / "prepare.out")
        plan["prepared"] = item(prepared / reply["evidence"])
        for stage in plan["runs"]:
            folder = d / stage
            folder.mkdir()
            src = closed.read(d / "S")
            if stage == "changed":
                src["files"].update(closed.read(Path(plan["prepared"]["path"]))["change"])
            closed.save(folder / "source", src)
            receipt = dict(audit=True, status="complete", lock=plan["lock"]["sha256"],
                           source=closed.sha(folder / "source"), targets={}, install={})
            for tool in ("lite", "native"):
                exe = folder / (tool + ".exe")
                exe.write_bytes((tool + ("B" if stage == "changed" else "A")).encode())
                receipt["install"][exe.name] = closed.sha(exe)
                receipt["targets"][tool] = dict(exe=item(exe))
            closed.save(folder / "record", receipt)
            plan["runs"][stage] = dict(**item(folder / "record"), install=str(folder),
                                       subject=receipt["source"], manifest=str(folder / "source"))
        output = execute("verify", "verified")
        self.assertEqual(closed.read(output / "terminal.json")["state"], "verified")
        evidence = closed.read(Path(plan["prepared"]["path"]))
        (prepared / next(iter(evidence["files"]))).write_bytes(b"damaged")
        with self.assertRaisesRegex(ValueError, "unapproved input"):
            execute("verify", "damaged")

    def test_subprocess(self):
        prepare = closed.call(self.plan, self.directory, "prepare", "prepare", self.source)
        self.assertEqual(list(prepare["change"]), ["selfhost/src/demo.lite"])
        for stage in ("base", "changed", "restored"):
            for name in ("lite", "native"):
                binary = self.directory / (name + ".exe")
                mode = "changed" if stage == "changed" else "base"
                proof = closed.call(self.plan, self.directory, f"{stage}-{name}", mode, binary,
                                    closed.sha(binary), str(self.directory))
                self.assertEqual(proof["request"]["mode"], mode)
                self.assertFalse(any(k.endswith(("judge.py", "sealed.json")) for k in proof["files"]))
        self.assertEqual((self.source / "selfhost/src/demo.lite").read_bytes(), b"old")

    def test_wrong_input(self):
        wrong = deepcopy(self.plan)
        (self.directory / "placeholder").write_bytes(b"corrupt")
        with self.assertRaisesRegex(ValueError, "private execution failed"):
            closed.call(wrong, self.directory, "prepare", "prepare", self.source)

    def test_production_rejects_dummy(self):
        plan = deepcopy(self.plan)
        plan["provider"] = item(closed.PROVIDER)
        with self.assertRaisesRegex(ValueError, "private execution failed"):
            closed.call(plan, self.directory, "prepare", "prepare", self.source)

    def test_wrong_stage(self):
        binary = self.directory / "lite.exe"
        with self.assertRaisesRegex(ValueError, "private execution failed"):
            closed.call(self.plan, self.directory, "restored-lite", "changed", binary,
                        closed.sha(binary), str(self.directory))


if __name__ == "__main__":
    unittest.main()
