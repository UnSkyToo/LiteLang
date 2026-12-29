"""lite verify --diff / --random / --replay / --reduce (Python 3.11+)."""

import argparse
import os
import secrets
import sys
import tempfile
from collections import Counter
from pathlib import Path
from time import monotonic

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from v06_diff.model import Case, HAND, GENERATOR, PLAIN, PROFILES
from v06_diff.runner import Runner, Incomplete, encode, require, save, sha
from v06_diff.suite import configurations, reduce_case, restore, run_case, same_failure


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError(message)


def options(argv):
    parser = Parser(allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--diff", action="store_true")
    mode.add_argument("--random", action="store_true")
    mode.add_argument("--replay", metavar="CASE")
    mode.add_argument("--reduce", metavar="CASE")
    parser.add_argument("--case", choices=(*HAND, "all", "slt-sle"))
    parser.add_argument("--fixed", action="store_true")
    parser.add_argument("--seed", type=int)
    parser.add_argument("--count", type=int)
    parser.add_argument("--timeout", type=int, default=60)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--json-version", choices=["2"], default="2")
    parser.add_argument("--max-bytes", type=int, default=4096)
    args = parser.parse_args(argv)
    require(args.diff or not args.case, "--case requires --diff")
    require(args.random or (not args.fixed and args.count is None and args.seed is None),
            "--fixed, --count and --seed require --random")
    require(1 <= args.timeout <= 3600 and args.max_bytes > 0, "invalid timeout or byte budget")
    return args


def random_cases(args):
    seeds = list(range(60000, 60024)) if args.fixed else []
    if args.count is not None or args.seed is not None or not args.fixed:
        count = args.count if args.count is not None else 1
        require(1 <= count <= 256, "count must be 1..256")
        first = args.seed if args.seed is not None else 60024 + secrets.randbelow(2**32 - 60024 - count)
        require(0 <= first <= 2**32 - count, "seed range must fit u32")
        seeds.extend(range(first, first + count))
    return [Case("random", seed, nested) for seed in seeds for nested in (False, True)]


def batch(runner, cases, summary):
    unique = {}
    combinations = Counter()
    planned = Counter()
    for case in cases:
        fingerprint = sha(case.source())
        if fingerprint in unique:
            continue
        unique[fingerprint] = case
        if case.kind == "random" and not case.nested:
            combinations[case.p.comparison + " " + case.p.op] += 1
        if case.kind == "slt-sle":
            planned.update(control_probe=12, mutant_probe=12, links=6)
            continue
        for _, probe, side, _ in configurations(case):
            planned[side + "_builds"] += 1
            planned[side + ("_probe" if probe else "_plain")] += len(case.domain)
    summary.update(requested=len(cases), unique_sources=len(unique), duplicates=len(cases)-len(unique),
                   planned=dict(planned), combinations=dict(combinations))
    save(runner.root / "plan.json", dict(requests=[case.name for case in cases],
         unique={digest: case.name for digest, case in unique.items()}, planned=planned,
         platform="windows-x64", profiles=PROFILES, generator=GENERATOR,
         plain_seeds=PLAIN, compiler_timeout=runner.timeout, run_timeout=min(5, runner.timeout)))
    results = []
    for case in unique.values():
        result = run_case(runner, case, case.name)
        results.append(result)
        save(runner.root / "results.json", results)
        if result["code"] == 2:
            break
    summary.update(completed=sum(r["code"] != 2 for r in results), statuses=dict(Counter(
        r["status"] for r in results)))
    overall = max(results, key=lambda r: r["code"])
    if overall["code"] == 0:
        require(all(runner.counts[k] == n for k, n in planned.items()), "incomplete execution matrix")
    return overall


def verify(args, runner, summary):
    if args.diff:
        kinds = HAND if args.case in (None, "all") else [args.case]
        cases = [Case(k, 60000 if k == "slt-sle" else None) for k in kinds]
        return batch(runner, cases, summary)
    if args.random:
        cases = random_cases(args)
        summary["first_seed"] = cases[0].seed
        summary["last_seed"] = cases[-1].seed
        return batch(runner, cases, summary)
    case, previous = restore(args.replay or args.reduce)
    if args.reduce:
        return reduce_case(runner, case, previous)
    current = run_case(runner, case, "replay")
    current["reproduced"] = same_failure(previous, current)
    if previous.get("signature") and current["code"] == 1 and not current["reproduced"]:
        raise Incomplete("different failure on replay", "unstable")
    return current


def main(argv):
    summary = dict(version=2, command="verify", ok=False, code=2, status="failed")
    runner = None
    budget = 4096
    start = monotonic()
    try:
        args = options(argv)
        budget = args.max_bytes
        summary["mode"] = ("diff" if args.diff else "random" if args.random else
                           "reduce" if args.reduce else "replay")
        parent = Path(os.getenv("LITE_VERIFY_ROOT", "target/v06/random")).resolve()
        parent.mkdir(parents=True, exist_ok=True)
        root = Path(tempfile.mkdtemp(prefix=summary["mode"]+"-", dir=parent))
        runner = Runner(root, args.timeout)
        summary["evidence"] = str(root)
        save(root / "request.json", dict(argv=argv, python=sys.version, cwd=str(Path.cwd())))
        result = verify(args, runner, summary)
        summary.update({k: v for k, v in result.items() if k != "counts"})
        summary["ok"] = result["code"] == 0
    except Incomplete as exc:
        summary.update(status=exc.status, code=exc.code, error=str(exc))
    except (ValueError, TypeError, KeyError, OSError, RecursionError) as exc:
        summary["error"] = str(exc)
    if runner:
        summary.update(counts=dict(runner.counts), elapsed_ms=round(1000*(monotonic()-start)))
        try:
            save(runner.root / "summary.json", summary)
        except OSError as exc:
            summary.update(ok=False, status="failed", code=2, error=str(exc))
    data = encode(summary)
    if len(data) > budget:
        data = encode(dict(version=2, ok=False, status="failed", error="budget_too_small",
                           minimum_bytes=len(data)))
        if len(data) > budget:
            sys.stderr.buffer.write(data)
        else:
            sys.stdout.buffer.write(data)
        return 2
    sys.stdout.buffer.write(data)
    return summary["code"]


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
