"""Recompute frozen A/A2/B decisions directly from both sets of raw integer measurements."""
import argparse
from fractions import Fraction
from hashlib import sha256
import json
from pathlib import Path

POLICY = "47a38162ebbdc2ca35c89a15a588ca32bc86ccc51e9d4adb2581c342086023e6"
INPUTS = "8edbe598d07fee28667da2a6b9c4e1ef7e34bdf6940edb428702ed1fc202af62"


def check(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def compare(series, reference, other, budget, row):
    minimum, part, whole = budget
    base = series[reference]
    changes = [y - x for x, y in zip(base, series[other], strict=True)]
    # Scale by the exact budget denominator before taking order statistics.
    margins = [delta * whole - max(minimum * whole, x * part) for delta, x in zip(changes, base, strict=True)]
    lo, hi = sorted(margins)[2], sorted(margins)[9]
    check(row["differences"] == changes, "raw paired differences")
    check([Fraction(*x) for x in row["margins"]] == [Fraction(m, whole) for m in margins], "paired margins")
    check([Fraction(*x) for x in row["interval"]] == [Fraction(lo, whole), Fraction(hi, whole)], "interval")
    return "within" if hi <= 0 else "excess" if lo > 0 else "uncertain"


def review(folder, plan):
    schedule = read(folder / "schedule.json")
    check(schedule["policy"] == plan and schedule["digest"] == POLICY, "test policy")
    check(read(folder / "workload.json")["sha256"] == INPUTS, "benchmark input")
    final = read(folder / "complete.json")
    data = read(folder / "common.json")
    check(final["common_review"] == data["review"], "lost review items")
    names = set(plan["common"]) | {"check-" + t for t in plan["check_targets"]}
    groups = {}
    for lane in ("A", "A2", "B"):
        groups[lane] = [read(folder / f"{i:02}-{lane}/measurements.json") for i in range(1, 13)]
        check(all(set(batch) == names for batch in groups[lane]), "workload coverage")
    metrics = {}
    for name in sorted(names):
        for field in ("process_ns", "peak_bytes", "exe_bytes"):
            if field not in groups["A"][0][name]:
                continue
            key = name + "." + field
            row = data["summary"][key]
            values = {lane: [batch[name][field] for batch in rows] for lane, rows in groups.items()}
            check(all(type(v) is int and v > 0 for series in values.values() for v in series), "invalid value")
            budget = plan["budgets_absolute_numerator_denominator"][field]
            status = compare(values, "A", "B", budget, row)
            for a, b, sub in (("A", "A2", "control"), ("A2", "A", "reverse")):
                observed = compare(values, a, b, budget, row[sub])
                check(row[sub]["status"] == observed, "same-version control")
                if observed != "within":
                    status = "unstable_control"
            check(status == row["status"], "incorrect classification " + key)
            metrics[key] = dict(status=status, doubled_medians={k: sum(sorted(v)[5:7]) for k, v in values.items()})
    check(set(metrics) == set(data["summary"]), "unexpected metrics")
    sizes = read(folder / "deployment.json")["comparisons"]
    for key, item in sizes.items():
        field = "package_bytes" if "." in key else "exe_bytes"
        absolute, num, den = plan["budgets_absolute_numerator_denominator"][field]
        delta = item["new"] - item["old"]
        check(delta == item["delta"] and item["review"] == (delta * den > max(absolute * den, item["old"] * num)),
              "size mismatch " + key)
    flagged = {k for k, r in metrics.items() if r["status"] != "within"} | {k for k, r in sizes.items() if r["review"]}
    check(sorted(flagged) == sorted(data["review"]), "incomplete review")
    return dict(measures=metrics, review=sorted(flagged), sizes=sizes, host=schedule["host"])


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("first", type=Path)
    cli.add_argument("second", type=Path)
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    raw = (Path(__file__).resolve().parents[1] / "v08/bench/plan.json").read_bytes()
    check(sha256(raw).hexdigest() == POLICY, "policy drift")
    check(not args.first.samefile(args.second), "reused round")
    left, right = [review(d, json.loads(raw)) for d in (args.first, args.second)]
    check(left["host"] == right["host"] and left["sizes"] == right["sizes"], "incomparable rounds")
    with args.output.open("x", encoding="utf-8", newline="\n") as f:
        json.dump(dict(policy=POLICY, inputs=INPUTS, first=left, second=right), f, indent=2)
        f.write("\n")
    for result in (left, right):
        print(len(result["measures"]), result["review"])
