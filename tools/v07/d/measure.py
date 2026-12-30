"""Local A33 serial build samples. Not a release performance gate.

Cold means an empty project output directory, not a cold OS disk cache.
Peak working set is for the driver process only. Keep raw records even if
one behavioral comparison fails. No speed ranking under shared host load.
"""
import argparse
import json
import os
from pathlib import Path
import sys
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify import ROOT, Trial, digest, save
sys.path.insert(0, str(ROOT / "tools"))
from v06_measure.common import run


def collect(trial, engines, rounds, report):
    for i in range(rounds):
        for name, exe in (engines if i % 2 == 0 else engines[::-1]):
            folder = trial.project(f"{i}-{name}", False)
            source = folder / "src/b/entry.lite"
            for phase in ["cold", "hot", "edit"]:
                if phase == "edit":
                    before = source.stat()
                    source.write_bytes(source.read_bytes().replace(b"42", b"43"))
                    os.utime(source, ns=(before.st_atime_ns, before.st_mtime_ns))
                cmd = [exe, "build", "--project", "lite.toml", "--all-targets", "--jobs", "1",
                       "--profile", "dev", "--linker", "lld", "--debug", "none", "--no-gc",
                       "--reproducible", "--json", "--json-version", "2"]
                row = run(report, folder, cmd, phase=phase, round=i, compiler=name)
                assert not row["exit"] and not Path(row["stderr"]).read_bytes()
                data = json.loads(Path(row["stdout"]).read_bytes())
                assert data["ok"] and data["publication"] == "published"
                assert [r["target"] for r in data["outputs"]] == ["alpha", "beta"]
                actions = [[p["result"] for p in r["phases"]] for r in data["outputs"]]
                expected = [["rebuilt"] * 3, ["rebuilt"] * 3]
                if phase != "cold":
                    expected[0] = ["hit"] * 3
                if phase == "hot":
                    expected[1] = ["hit"] * 3
                assert actions == expected, (name, phase, actions)
                sample = dict(compiler=name, phase=phase, round=i, wall_ns=row["wall_ns"],
                              peak_driver_bytes=row.get("peak_working_set_bytes"), command=row["index"],
                              outputs=[], actions=actions)
                report["samples"].append(sample)
                for target, code in zip(data["outputs"], [41, 43 if phase == "edit" else 42], strict=True):
                    # v0.6 reports the extended DOS prefix for project EXEs.
                    product = Path(target["output"].removeprefix("\\\\?\\")).resolve(strict=True)
                    assert product.is_relative_to(folder.resolve(strict=True))
                    check = run(report, folder, [product], phase="run", expected=code)
                    assert check["exit"] == code and all(not Path(check[k]).read_bytes() for k in ("stdout", "stderr"))
                    sample["outputs"].append(dict(bytes=product.stat().st_size, sha256=digest(product)))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--reference", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    parser.add_argument("--rounds", type=int, default=3)
    opt = parser.parse_args()
    if not opt.run.isalnum() or opt.rounds < 1:
        parser.error("invalid run or sample count")
    trial = Trial(opt.lite, opt.toolchain, "measure" + opt.run, opt.lib)
    engines = [("candidate", trial.compiler)]
    if opt.reference:
        engines.append(("reference", opt.reference.resolve(strict=True)))
    os.environ.clear()
    os.environ.update(trial.env)
    report = dict(report=str(trial.root / "measure.json"), commands=[], samples=[],
                  compilers={key: digest(exe) for key, exe in engines},
                  scope="local shared host, serial, dev, LLD, peak driver only", complete=False)
    try:
        collect(trial, engines, opt.rounds, report)
        report["complete"] = True
    finally:
        save(Path(report["report"]), report)
    print("passed", trial.root)


if __name__ == "__main__":
    main()
