"""Replay independent constant checks against explicitly selected executables."""

import argparse
import hashlib
import json
import random
import re
import subprocess
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
CASES = ROOT / "tests/v07/constants/cases.jsonl"
REASONS = {
    "range": ("integer_range", "E0301", "integer_overflow"),
    "overflow": ("integer_overflow", "E0301", "integer_overflow"),
    "zero": ("division_by_zero", "E0302", "division_by_zero"),
    "parser": ("integer_range", "E0007", "integer_literal_overflow"),
    "index": ("index_out_of_bounds", "E1302", "list_bounds"),
}


def bounded(seed, count):
    rng = random.Random(seed)
    bounds = [-2147483648, -46341, -2, -1, 0, 1, 2, 46341, 2147483647]
    for i in range(count):
        a, b = rng.choices(bounds, k=2)
        op = rng.choice("+-*/%")
        bad = "zero" if op in "/%" and b == 0 else None
        if op in "/%":
            if a == -2147483648 and b == -1:
                bad = "overflow"
        elif not -2147483648 <= {"+": a+b, "-": a-b, "*": a*b}[op] <= 2147483647:
            bad = "overflow"
        for variant, prefix, left, right in [
            ("direct", "", str(a), str(b)),
            ("bound", f"let x = {a}; let y = {b}; ", "x", "y"),
        ]:
            operation = f"{left} {op} {right}"
            case = {"name": f"random-{i}-{variant}",
                    "source": f"int Main() {{ {prefix}return {operation}; }}"}
            if bad:
                case[bad] = operation
            if bad == "zero":
                case["operand"] = right
            yield case


def expected(case, raw):
    def location(text):
        start = raw.rindex(text.encode())
        return {"file": "main.lite", "start": start, "end": start + len(text.encode())}

    for kind, (legacy, code, reason) in REASONS.items():
        if kind in case:
            at = location(case[kind])
            primary = at
            if "operand" in case:
                token = case["operand"].encode()
                start = raw.rindex(token, at["start"], at["end"])
                primary = dict(at, start=start, end=start + len(token))
            events, diagnostics = [], []
            if kind == "parser":
                # Recovery skips the return statement, leaving Main without a result.
                entry = location("Main")
                block = dict(entry, start=raw.index(b"{"), end=raw.rindex(b"}") + 1)
                events.append(dict(entry, code="E0107", reason="invalid_return",
                                   related=[block], targets=["main"]))
                diagnostics.append(dict(primary=entry, code="E0107", reason="invalid_return",
                                        phase="type", related=[]))
            events.append(dict(at, code="E1302" if kind == "index" else "E0007",
                               reason=legacy, related=[], targets=["main"]))
            diagnostics.append(dict(primary=primary, code=code, reason=reason,
                                    phase="parser" if kind == "parser" else "type", related=[]))
            return events, diagnostics
    return [], []


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def invoke(folder, name, args):
    save(folder / (name + ".argv.json"), list(map(str, args)))
    result = subprocess.run(args, cwd=folder, capture_output=True, timeout=60)
    (folder / (name + ".stdout")).write_bytes(result.stdout)
    (folder / (name + ".stderr")).write_bytes(result.stderr)
    save(folder / (name + ".exit.json"), result.returncode)
    return result


def require(actual, wanted):
    if actual != wanted:
        raise ValueError(f"expected {wanted!r}, got {actual!r}")


def check(folder, exe, wanted):
    full = invoke(folder, "checker", [exe, "main.lite"])
    counts = invoke(folder, "counts", [exe, "main.lite", "--count-only"])
    for run in (full, counts):
        require(run.returncode, int(bool(wanted)))
        require(run.stderr, b"")
        require(run.stdout.endswith(b"\n"), True)
    lines = full.stdout.splitlines(keepends=True)
    require(counts.stdout, lines[-1])
    rows = [json.loads(line) for line in lines]
    summary = rows.pop()
    require(summary["event"], "Summary")
    require(summary["version"], 1)
    require(summary["phase"], "check")
    require(summary["truncated"], False)
    require(summary["status"], "error" if wanted else "ok")
    require(summary["errors"], len(wanted))
    require(Counter(summary["counts"]), Counter(row["event"] for row in rows))
    require([row for row in rows if row["event"] == "Diagnostic"],
            [dict(item, event="Diagnostic") for item in wanted])


def cli(folder, exe, wanted):
    for version in (1, 2):
        args = [exe, "check", "main.lite", "--json"]
        if version == 2:
            args += ["--json-version", "2"]
        run = invoke(folder, f"cli{version}", args)
        require(run.returncode, int(bool(wanted)))
        require(run.stderr, b"")
        data = json.loads(run.stdout)
        require(data["version"], version)
        require(data["ok"], not wanted)
        require(len(data["diagnostics"]), len(wanted))
        for row, item in zip(data["diagnostics"], wanted):
            for key, value in item.items():
                if key != "reason" or version == 2:
                    require(row[key], value)


def native(folder, exe, case, wanted):
    if not wanted and "runtime" not in case:
        return
    for profile in ("dev", "release"):
        work = folder / profile
        work.mkdir()
        (work / "main.lite").write_bytes((folder / "main.lite").read_bytes())
        build = invoke(work, "build", [exe, "build", "main.lite", "--profile", profile,
                       "--debug", "none", "--linker", "lld", "--no-cache", "--no-gc",
                       "--reproducible", "--json", "--json-version", "2"])
        require(build.returncode, int(bool(wanted)))
        require(build.stderr, b"")
        info = json.loads(build.stdout)
        require(info["ok"], not wanted)
        require(info["config"]["profile"], profile)
        if wanted:
            require(info["status"], "source_error")
            require(info["publication"], "not_published")
            require(info["output"], "")
            require(list(work.rglob("*.exe")), [])
            diags = [(d["code"], d["message"], d["primary"], d["related"]) for d in info["diagnostics"]]
            # Native reports in stage order (parser before flow), while
            # independent checker v1 sorts by source position.
            ordered = sorted(wanted, key=lambda d: d["code"] != "E0007")
            expected_diags = [(d["code"], d["reason"], {k: d[k] for k in ("file", "start", "end")},
                               d["related"]) for d in ordered]
            require(diags, expected_diags)
            continue
        require(info["publication"], "published")
        path = Path(info["output"]).resolve()
        require(path.is_relative_to(work.resolve()), True)
        require(hashlib.sha256(path.read_bytes()).hexdigest(), info["sha256"]["exe"])
        run = invoke(work, "run", [path])
        require(run.stdout, b"")
        result = case["runtime"]
        if isinstance(result, int):
            require(run.returncode, result)
            require(run.stderr, b"")
        else:
            require(run.returncode, 1)
            pattern = rb"lite: main\.lite:\d+:\d+: " + re.escape(result.encode()) + rb"\r\n"
            if not re.fullmatch(pattern, run.stderr):
                raise ValueError(f"expected {pattern!r}, got {run.stderr!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checker", type=Path)
    parser.add_argument("--lite", type=Path)
    parser.add_argument("--native", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--random", type=int, default=0)
    parser.add_argument("--seed", type=int, default=70302)
    args = parser.parse_args()
    if not (args.checker or args.lite or args.native):
        parser.error("select --checker, --lite or --native")
    args.out.mkdir(parents=True)
    cases = [json.loads(line) for line in CASES.read_text(encoding="utf-8").splitlines()]
    cases.extend(bounded(args.seed, args.random))
    failures = []
    tools = [exe.resolve() for exe in (args.checker, args.lite, args.native) if exe]
    save(args.out / "inputs.json", {"cases": cases, "seed": args.seed,
         "tools": {str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in tools}})
    for case in cases:
        folder = args.out / case["name"]
        folder.mkdir()
        raw = (case["source"] + "\n").encode()
        (folder / "main.lite").write_bytes(raw)
        legacy, public = expected(case, raw)
        save(folder / "expected.json", {"checker": legacy, "cli": public})
        tests = [(check, args.checker, [legacy]), (cli, args.lite, [public])]
        if "runtime" in case or (legacy and not case["name"].startswith("random-")):
            tests.append((native, args.native, [case, legacy]))
        for test, exe, params in tests:
            if exe:
                try:
                    test(folder, exe.resolve(), *params)
                except (KeyError, ValueError, IndexError, subprocess.TimeoutExpired) as exc:
                    failure = f"{case['name']} {test.__name__} {exc}"
                    if not failures:
                        save(args.out / "first-difference.json", failure)
                    failures.append(failure)
                    print(failure)
    save(args.out / "result.json", {"cases": len(cases), "failures": failures})
    print(f"{len(cases)} cases, {len(failures)} failed checks")
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
