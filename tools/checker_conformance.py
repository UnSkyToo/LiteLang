"""Black-box conformance for the two independent LiteLang type-event producers."""

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import zlib

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests/checker"))
from protocol.compare import assertions, difference, project, summary_difference
from protocol.suite import ROOT, WORK, integration_stats, suite_for
from protocol.verify import Invalid, require, validate


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write_json(path, obj):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(json.dumps(obj, ensure_ascii=True, indent=2) + "\n", encoding="utf8", newline="\n")


def materialize(root, files, reverse=False):
    for name in sorted(files, reverse=reverse):
        path = root / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(files[name])


def invoke(binary, case, mode, output, log):
    """Fresh cwd and a minimal environment. Neither binary sees the oracle or the other's stdout."""
    with tempfile.TemporaryDirectory(prefix="输入 ", dir=binary.parent) as tmp:
        cwd = Path(tmp)
        materialize(cwd, case.files, mode == "reverse")
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "SystemDrive") if k in os.environ}
        env.update(PATH="", TEMP=tmp, TMP=tmp)
        args = [binary.name, *case.args] + (["--count-only"] if mode == "count" else [])
        log["command"] = args
        start = time.monotonic()
        with output.open("wb") as stdout, output.with_suffix(".err").open("wb") as stderr:
            proc = subprocess.run([binary, *args[1:]], cwd=cwd, env=env, timeout=180,
                                  stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, check=False)
        log.update(exit=proc.returncode, seconds=round(time.monotonic() - start, 4))
        expected = set(case.files)
        actual = {p.relative_to(cwd).as_posix() for p in cwd.rglob("*") if p.is_file()}
        require(actual == expected and all((cwd / n).read_bytes() == data for n, data in case.files.items()),
                "program changed its input directory")
    require(list(binary.parent.iterdir()) == [binary], "unexpected file beside isolated executable")


def archive(path, log, previous=None):
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    entry = {"bytes": path.stat().st_size, "sha256": digest}
    if previous and previous["sha256"] == digest:
        entry["file"] = previous["file"]
    else:
        entry["file"] = path.name + ".gz"
        with path.open("rb") as src, gzip.open(path.parent / entry["file"], "wb", compresslevel=1) as f:
            shutil.copyfileobj(src, f)
    path.unlink()
    log["stderr" if path.suffix == ".err" else "stdout"] = entry


def nearby(folder, entry, index):
    with gzip.open(folder / entry["file"], "rb") as stream:
        lines = []
        for i, raw in enumerate(stream, 1):
            if abs(i - index) <= 1:
                lines.append([i, raw[:4096].decode("utf8", errors="replace")])
            if i > index:
                break
    return lines


def raw_difference(folder, a, b):
    if a["sha256"] == b["sha256"]:
        return None
    with gzip.open(folder / a["file"], "rb") as left, gzip.open(folder / b["file"], "rb") as right:
        line = 1
        while True:
            x, y = left.readline(), right.readline()
            if x != y or not x:
                break
            line += 1
    return {"line": line, "left": nearby(folder, a, line), "right": nearby(folder, b, line)}


def record_run(case, binary, folder, mode, logs, errors):
    log = logs[mode] = {}
    path = folder / (mode + ".out")
    try:
        invoke(binary, case, mode, path, log)
    except (OSError, Invalid, subprocess.TimeoutExpired) as exc:
        errors.append({mode: str(exc)})
    finally:
        for field, p in [("stdout", path), ("stderr", path.with_suffix(".err"))]:
            if p.exists():
                archive(p, log, logs["detail"].get(field))
    if "exit" not in log:
        return
    if log["exit"] != case.exit_code:
        errors.append({mode: {"exit": log["exit"], "expected": case.exit_code}})
    if case.exit_code == 2:
        if not log["stderr"]["bytes"] or log["stdout"]["bytes"]:
            errors.append({mode: "usage failure must produce stderr only"})
    elif log["stderr"]["bytes"]:
        errors.append({mode: "unexpected stderr"})
    if mode in ("repeat", "reverse") and "exit" in logs["detail"]:
        for key in ("stdout", "stderr"):
            diff = raw_difference(folder, logs["detail"][key], log[key])
            if diff:
                errors.append({mode: {key: diff}})


def read_stream(case, folder, log, count_only, errors):
    if "exit" not in log:
        return None
    try:
        with gzip.open(folder / log["stdout"]["file"], "rb") as stream:
            rows, summary = validate(stream, case.inputs, log["exit"], count_only=count_only,
                                     no_gc="--no-gc" in case.args, library="--library" in case.args)
        log["summary"] = summary
        return rows, summary
    except Invalid as exc:
        match = re.match(r"line (\d+):", str(exc))
        line = int(match[1]) if match else 1
        errors.append({"count" if count_only else "detail": str(exc), "line": line,
                       "nearby": nearby(folder, log["stdout"], line)})
        return None


def run_side(case, binary, folder, report):
    report.update(errors=[], unverified=[], runs={})
    errors = report["errors"]
    pending = report["unverified"]
    logs = report["runs"]
    if binary is None:
        pending.append("executable unavailable")
    else:
        folder.mkdir()
        for mode in ("detail", "count", "repeat", "reverse"):
            record_run(case, binary, folder, mode, logs, errors)
    if any("exit" not in logs.get(m, {}) for m in ("detail", "count", "repeat", "reverse")):
        pending.append("complete mode and stability checks")
    if case.exit_code == 2:
        return None
    detail = read_stream(case, folder, logs.get("detail", {}), False, errors)
    count = read_stream(case, folder, logs.get("count", {}), True, errors)
    if detail is None or count is None:
        pending.append("detail/count-only equivalence")
    elif detail[1] != count[1]:
        errors.append({"different_summaries": {k: [v, count[1][k]] for k, v in detail[1].items()
                                               if v != count[1][k]}})
    if detail is None:
        pending.append("authored patterns and target projections")
        return None
    rows, summary = detail
    errors.extend(assertions(rows, summary, case.expected, case.metadata))
    projections = {}
    report["expanded"] = {}
    for target in sorted(case.inputs.targets):
        projected, counts = project(rows, target)
        # The checker and native share most bodies. Keep lossless projections compact
        # while waiting for the merged run, including the observable operation order.
        projections[target] = zlib.compress(b"\n".join(projected), 1)
        del projected
        report["expanded"][target] = counts
        if case.group:
            for family in ("Declaration", "Body", "Expression", "Binding", "Call", "Access",
                           "Cleanup", "Instance", "CallEdge", "Effects"):
                if counts[family] == 0:
                    errors.append({"target": target, "missing_family": family})
    return projections, summary


def projection_difference(left, right):
    if left == right:
        return None
    return difference(zlib.decompress(left).splitlines(), zlib.decompress(right).splitlines())


def compare_case(case, results, record, singles, folder):
    left, right = results.values()
    if case.exit_code == 2:
        # Error wording is implementation-specific. Both statuses and channels are asserted independently.
        return
    if not left or not right:
        record["unverified"].append("cross-producer facts and summary")
        # This is raw context for a protocol failure, never a semantic comparison.
        lines = [e["line"] for info in record["sides"].values()
                 for e in info["errors"] if "line" in e and "detail" in e]
        if lines:
            record["wire_context"] = {
                side: nearby(folder / side, info["runs"]["detail"]["stdout"], min(lines))
                for side, info in record["sides"].items() if "stdout" in info["runs"].get("detail", {})
            }
    else:
        diff = summary_difference(left[1], right[1])
        if diff:
            record["errors"].append({"summary": diff})
        for t in sorted(case.inputs.targets):
            diff = projection_difference(left[0][t], right[0][t])
            if diff:
                record["errors"].append({"target": t, "checker_vs_reference": diff})
            record["compared"].append(t)
    if case.group:
        for side, result in results.items():
            for target in sorted(case.inputs.targets):
                key = (case.group, side, target)
                if len(case.inputs.targets) == 1:
                    if result:
                        singles[key] = result[0][target]
                else:
                    previous = singles.pop(key, None)
                    if not result or previous is None:
                        record["unverified"].append(f"{side} single/all {target}")
                    else:
                        diff = projection_difference(previous, result[0][target])
                        if diff:
                            record["errors"].append({"target": target, "side": side, "single_vs_all": diff})
                        record["compared"].append(f"{side} single/all {target}")


def first_differences(cases):
    """Index first wire errors per side and the first divergent pair per comparison."""
    groups = {}

    def add(label, case):
        groups.setdefault(label, set()).add(case)

    for item in cases:
        for side, info in item["sides"].items():
            for error in info["errors"]:
                for mode in ("detail", "count"):
                    if mode not in error:
                        continue
                    problem = error[mode]
                    if isinstance(problem, str):
                        issue = re.sub(r"^line \d+: ", "", problem).partition(":")[0]
                        add(f"{side} {mode} {issue}", item["case"])
                    elif isinstance(problem, dict) and "exit" in problem:
                        add(f"{side} {mode} exit", item["case"])
                if "pattern" in error:
                    add(f"{side} assertion {error['pattern']['event']}", item["case"])
        for issue in item["errors"]:
            for comparison in ("checker_vs_reference", "single_vs_all"):
                if comparison in issue:
                    for key in issue[comparison]["first_fields"]:
                        add(f"{comparison} {key}", item["case"])
            for key in issue.get("summary", {}):
                add(f"checker_vs_reference Summary.{key}", item["case"])
    return {k: {"count": len(v), "cases": sorted(v)} for k, v in sorted(groups.items())}


def make_report(suite, programs, work):
    # Copy each executable once into an empty directory of its own. Only
    # the current case lives under that directory, and every invocation
    # gets a new process, a fresh cwd and its own source bytes.
    with tempfile.TemporaryDirectory(prefix="独立检查 ", dir=WORK) as isolated:
        return compare_snapshots(suite, programs, work, Path(isolated))


def compare_snapshots(suite, programs, work, isolated):
    report = dict(version=1, phase="check", ok=False, evidence=str(work), programs={}, cases=[],
                  scope="event conformance only; no native execution, process tracing or A19 history verdict",
                  isolation="separate fresh cwd, executable and raw sources only, empty PATH, closed stdin",
                  stability="same input twice and reverse file creation; filesystem enumeration not forced")
    report["protocol_sha256"] = sha((ROOT / "tests/checker/protocol.md").read_bytes())
    report["standard_library"] = {p.name: sha(p.read_bytes()) for p in sorted((ROOT / "std").glob("*.lite"))}
    binaries = {}
    for side, path in programs.items():
        log = report["programs"][side] = {"path": str(path)}
        binaries[side] = None
        try:
            snapshot = isolated / side / ("checker.exe" if side == "checker" else "checker-reference.exe")
            snapshot.parent.mkdir()
            shutil.copy2(path, snapshot)
            log["sha256"] = sha(snapshot.read_bytes())
            require(log["sha256"] == sha(path.read_bytes()), "binary changed while taking snapshot")
            binaries[side] = snapshot
        except OSError as exc:
            log["error"] = str(exc)
    if all(binaries.values()) and len({v["sha256"] for v in report["programs"].values()}) == 1:
        report["error"] = "identical programs cannot establish independent agreement"
    singles = {}
    clean = {}
    for case in suite:
        folder = work / case.name
        folder.mkdir()
        materialize(folder / "input", case.files)
        write_json(folder / "assertions.json", {"expected": case.expected, "metadata": case.metadata})
        record = dict(case=case.name, expected_exit=case.exit_code, args=case.args, errors=[],
                      unverified=[], sides={}, compared=[], sources={n: sha(b) for n, b in case.files.items()})
        if case.inputs:
            record["reachable"] = {t: sorted(paths) for t, paths in case.inputs.targets.items()}
        report["cases"].append(record)
        results = {}
        for side, binary in binaries.items():
            info = record["sides"][side] = {}
            results[side] = run_side(case, binary, folder / side, info)
        compare_case(case, results, record, singles, folder)
        if case.name == "unused-error-clean":
            clean = record["sides"]
        if case.name == "unused-error-stale":
            for side, info in record["sides"].items():
                for mode in ("detail", "count"):
                    run = info["runs"].get(mode, {})
                    before = clean[side]["runs"].get(mode, {})
                    if run.get("stdout") != before.get("stdout"):
                        record["errors"].append({"side": side, "changed_with_stale_files": mode})
        record["ok"] = all(not r["errors"] and not r["unverified"] for r in [record, *record["sides"].values()])
        if not record["ok"] and "first_difference" not in report:
            report["first_difference"] = case.name
            report["first_issue"] = next(
                ({"side": side, "failure": info["errors"][0]} for side, info in record["sides"].items()
                 if info["errors"]), (record["errors"] or record["unverified"] or ["incomplete run"])[0])
        write_json(folder / "result.json", record)
    for side, binary in binaries.items():
        if binary is not None:
            require(sha(binary.read_bytes()) == report["programs"][side]["sha256"],
                    "isolated executable changed during the suite")
    report["total"] = len(suite)
    report["passed"] = sum(c["ok"] for c in report["cases"])
    report["first_differences"] = first_differences(report["cases"])
    report["integration"] = integration_stats(report["cases"])
    report["ok"] = report["total"] == report["passed"] and "error" not in report
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checker", type=Path)
    parser.add_argument("--reference", type=Path)
    parser.add_argument("--project", type=Path, default=ROOT / "selfhost/lite.toml")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        from protocol import test_protocol
        tests = unittest.defaultTestLoader.loadTestsFromModule(test_protocol)
        result = unittest.TextTestRunner(verbosity=2).run(tests)
        if not result.wasSuccessful():
            return 1
        suite = suite_for(args.project)
        integration = [c for c in suite if c.name.startswith("integration-")]
        negative = sum(c.exit_code for c in integration)
        print(f"Inventory only: {len(suite)} cases including {len(integration)} integration cases "
              f"({len(integration) - negative} positive, {negative} negative). No producer executed.")
        return 0
    if not all((args.checker, args.reference, args.out)):
        parser.error("--checker, --reference and --out are required unless using --self-test")
    WORK.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="run-", dir=WORK))
    try:
        suite = suite_for(args.project.resolve())
        programs = dict(checker=args.checker.resolve(), reference=args.reference.resolve())
        report = make_report(suite, programs, work)
    except (ValueError, OSError, KeyError) as exc:
        report = {"ok": False, "error": str(exc), "unverified": "suite incomplete", "evidence": str(work)}
    write_json(args.out, report)
    print(f"checker conformance: {report.get('passed', 0)}/{report.get('total', '?')}, report {args.out}")
    if "error" in report:
        print(report["error"], file=sys.stderr)
    if "first_difference" in report:
        print("First failed or incomplete case:", work / report["first_difference"] / "result.json", file=sys.stderr)
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
