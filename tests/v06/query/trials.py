"""Inventory raw A31 input/answer pairs for the judge, without running a model.

After the blind sessions, pass the separate lab directories as arguments.
Each supplies <task number>/{plain,why}/{input,answer}.json. Never quote the
trial contents in the report. Hash original bytes, including trailing LFs.
Additional reads, candidate metadata, repair attempts and independent behavior
verdicts stay with the corresponding lab. A complete inventory is not a pass.
"""
import argparse
import hashlib
import json
from pathlib import Path

TASKS = ("short-circuit", "reservation", "handoff", "outputs", "roots", "cache",
         "reduction", "publication")


def record(path, errors):
    if not path.is_file():
        errors.append(f"missing {path}")
        return None
    raw = path.read_bytes()
    row = {"path": str(path), "sha256": hashlib.sha256(raw).hexdigest(),
           "bytes": len(raw), "final_lf": raw.endswith(b"\n")}
    try:
        obj = json.loads(raw.decode("utf-8"))
    except (UnicodeError, ValueError):
        errors.append(f"invalid JSON {path}")
        return row
    if not isinstance(obj, dict) or not obj:
        errors.append(f"empty or invalid object {path}")
    elif path.name == "answer.json":
        for key in ("diagnosis", "before", "after", "proof"):
            if not isinstance(obj.get(key), str):
                errors.append(f"missing string {key} in {path}")
    return row


def inventory(roots):
    cases, errors = {}, []
    for number, name in enumerate(TASKS, 1):
        candidates = [root / str(number) for root in roots
                      if any((root / str(number) / arm).is_dir() for arm in ("plain", "why"))]
        if len(candidates) != 1:
            errors.append(f"task {number} has {len(candidates)} sources")
            continue
        case = cases[name] = {"number": number}
        for arm in ("plain", "why"):
            trial = candidates[0] / arm
            case[arm] = {kind: record(trial / f"{kind}.json", errors)
                         for kind in ("input", "answer")}
        a, b = case["plain"]["input"], case["why"]["input"]
        if a and b:
            case["added_input_bytes"] = b["bytes"] - a["bytes"]
            if a["sha256"] == b["sha256"]:
                errors.append(f"task {number} identical visible inputs")
    return {"tasks": cases, "errors": errors, "status": "incomplete" if errors else "recorded"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("labs", type=Path, nargs="+")
    args = parser.parse_args()
    report = inventory(args.labs)
    print(json.dumps(report, indent=2))
    raise SystemExit(1 if report["errors"] else 0)
