"""Run the original VO patch/fix clients and frozen A25/A26 checks in new roots."""

import argparse
import json
import os
from pathlib import Path
import sys
import traceback


ROOT = Path(__file__).resolve().parents[3]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--lite", required=True, type=Path)
    parser.add_argument("--frozen", required=True, type=Path)
    parser.add_argument("--baseline", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ROOT / "tools/v07/vo"))
    import run
    import cases
    sys.path.insert(0, str(args.frozen.resolve() / "tests/v05_queries"))
    import changes
    from harness import Trial, save

    exe = args.lite.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir(parents=True)
    options = argparse.Namespace(mode="candidate", bin=exe.parent, timeout=120)
    run.OUT = out
    judge = run.Run(options)
    judge.lite = exe
    judge.old = args.baseline.resolve(strict=True)
    log = run.load(judge.old / "report.json")
    run.same("passed", log["state"])
    judge.reference = {row["id"]: row for row in log["commands"]}
    for row in judge.reference.values():
        if row.get("compare"):
            run.same(row["stdout"], run.digest(judge.old / (row["id"] + ".stdout")))
    judge.env = dict(os.environ)
    judge.batch = (args.frozen / "examples/batch.lite").read_bytes()
    judge.log["sha256"] = run.digest(exe)
    for version in (1, 2):
        for command, index in [("impact main.lite --offset 518", 12), ("fix main.lite", 14)]:
            name = f"{command.split()[0]}-{index}-" + ("default" if version == 1 else "v2")
            judge.case(name, lambda r: cases.single(r, command, version, version == 2))
        judge.case(f"patch-{version}", lambda r: cases.patch(r, version))
        judge.case(f"fix-{version}", lambda r: cases.fix(r, version))
    judge.case("rebind", cases.rebind)
    failed = [c["case"] for c in judge.log["cases"] if c["status"] != "passed"]
    judge.log["state"] = "failed" if failed else "passed"
    judge.flush()
    report = {"vo": judge.log["cases"], "sha256": run.digest(exe)}
    for name in sorted(n for n in dir(changes) if n.startswith(("A25_", "A26_"))):
        trial = Trial(out / name, exe)
        try:
            getattr(changes, name)(trial)
        except Exception as exc:
            trial.reproducer()
            (trial.root / "failure.txt").write_text(traceback.format_exc(), encoding="utf8")
            failed.append(name)
            print(name, str(exc)[:200], flush=True)
        save(trial.root / "commands.json", trial.log)
        report[name] = {"passed": name not in failed, "commands": len(trial.log), "metrics": trial.metrics}
    report["failed"] = failed
    (out / "results.json").write_text(json.dumps(report, indent=2), encoding="utf8")
    print("failed", failed)
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
