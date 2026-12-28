"""A22–26. Run the public CLI against isolated sources and retain raw evidence."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import sys
import tempfile
import traceback

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests" / "v05_queries"))
from harness import Trial, save
import queries
import changes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lite", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path, help="Evidence directory or JSON report")
    parser.add_argument("--case", action="append", help="Run one named case (repeatable)")
    args = parser.parse_args()
    cases = {name: case for module in (queries, changes) for name, case in vars(module).items()
             if name.startswith(("A22_", "A23_", "A24_", "A25_", "A26_")) and callable(case)}
    if args.case and set(args.case) - cases.keys():
        parser.error("Available cases: " + ", ".join(cases))
    lite = args.lite.resolve(strict=True)
    digest = sha256(lite.read_bytes()).hexdigest()
    out = args.out.resolve()
    report = out if out.suffix == ".json" else out / "report.json"
    report.parent.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(dir=report.parent, prefix="queries-"))
    results = []
    for name in args.case or cases:
        trial = Trial(root / name, lite)
        row = {"case": name, "commands": trial.log, "measurements": trial.metrics}
        results.append(row)
        try:
            cases[name](trial)
        except Exception as error:
            row["difference"] = f"{type(error).__name__}: {error}"
            detail = traceback.format_exc()
            (trial.root / "failure.txt").write_text(detail, encoding="utf-8")
            trial.reproducer()
            print(name, row["difference"], flush=True)
        else:
            print(name, "ok", flush=True)
        save(trial.root / "commands.json", row)
    failures = [r for r in results if "difference" in r]
    first = failures[0] if failures else None
    if first:
        save(root / "first-difference.json", first)
    stable = sha256(lite.read_bytes()).hexdigest() == digest
    summary = dict(lite=str(lite), sha256=digest, stable_binary=stable, evidence=str(root),
                   cases=len(results), failed=len(failures), ok=stable and not failures,
                   commands=sum(len(r["commands"]) for r in results),
                   first_difference=first and first["case"], results=results)
    save(root / "report.json", summary)
    save(report, summary)
    print(f"{len(results)} cases, {len(failures)} differences, binary stable={stable}, {root}")
    return 0 if summary["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
