"""Legacy attachment transactions, old argument errors and same-source metadata."""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify import ROOT, Trial, digest


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("invalid run")
    trial = Trial(opt.lite, opt.toolchain, "legacy" + opt.run, opt.lib)
    root = trial.root / "compat"
    root.mkdir()
    file = root / "main.lite"
    file.write_bytes(b"int Main() { return 42; }\n")
    limited = trial.build("budget", root, [file.name, "--max-bytes", "1", "--json-version", "2"], 2)
    assert limited["version"] == 2 and limited["command"] == "build" and not limited["ok"]
    wire = json.dumps(limited, ensure_ascii=False, separators=(",", ":"), sort_keys=True) + "\n"
    assert (trial.root / "budget/stdout").read_bytes() == wire.encode()
    assert list(root.iterdir()) == [file]
    for index, flags in enumerate([["--apply"], ["--apply", "--json-version", "1"]]):
        bad = trial.build("usage-" + str(index), root, [file.name, *flags], 2)
        issue = bad["diagnostics"][0]
        assert bad["version"] == 1 and issue["severity"] == "error" and issue["primary"] is None
        assert issue["related"] == issue["suggestions"] == []
    assert list(root.iterdir()) == [file]
    shutil.copyfile(ROOT / "examples/cycle.lite", file)
    first = trial.build("gc", root, [file.name, "--test-runtime"])
    assert first["requires_gc"] and first["output"] == "main.exe"
    base = root / ".lite/main"
    exe = root / "main.exe"
    public = [exe] + [base / name for name in ("program.obj", "program.ll", "program.map", "gc.obj", "instances.json")]
    original = list(map(digest, public))
    assert b"gc.obj" in (base / "program.map").read_bytes().lower()
    assert (base / "gc.obj").read_bytes() in (opt.toolchain / "lib/lite_gc_test.lib").read_bytes()
    assert (base / "core.obj").read_bytes() in (opt.toolchain / "lib/lite_rt_test.lib").read_bytes()
    file.write_bytes(b"int Main() { return 42; }\n")
    with exe.open("rb"):
        trial.build("blocked", root, [file.name], 2)
    assert list(map(digest, public)) == original
    row = trial.build("replace", root, [file.name, "--json-version", "2"])
    assert not row["result"]["requires_gc"] and not (base / "gc.obj").exists()
    assert b"gc.obj" not in (base / "program.map").read_bytes().lower()
    assert b"core.obj" in (base / "program.map").read_bytes().lower().split()
    assert (base / "core.obj").read_bytes() in (opt.toolchain / "lib/lite_rt.lib").read_bytes()
    assert list(base.glob("gc.obj.*.previous"))
    for key in ("object", "ir", "map"):
        artifact = Path(row["artifacts"][key])
        assert (base / artifact.name).read_bytes() == artifact.read_bytes()
    assert json.loads((base / "instances.json").read_bytes()) == row["result"]["instances"]
    trial.execute("replace-run", root, row, 42)
    check = trial.call("check", root, [trial.compiler, "check", file.name, "--json-version", "2", "--json"])
    for key in ("snapshot", "coverage", "inputs", "targets", "selection", "resolution"):
        assert row[key] == check[key], key
    before = {p: digest(p) for p in root.rglob("*") if p.is_file() and p != file}
    file.write_bytes(b"int Main() { return unknown; }\n")
    bad = trial.build("rejected", root, [file.name], 1)
    check = trial.call("check-error", root, [trial.compiler, "check", file.name, "--json"], 1)
    assert bad["diagnostics"] == check["diagnostics"]
    assert before == {p: digest(p) for p in root.rglob("*") if p.is_file() and p != file}
    print("passed", trial.root)


if __name__ == "__main__":
    main()
