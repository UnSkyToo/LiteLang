"""Compare names v1 from two stand-alone executables, with independent oracles.

Python 3.11 -I. --case NAME selects a reproducer. --replay REPORT rechecks
captured bytes offline, without starting executables or recreating paths.
"""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict
from hashlib import sha256
from itertools import zip_longest
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
import zlib

ROOT = Path(__file__).resolve().parents[1]
TESTS = ROOT / "tests/v04_protocol"
CORPUS = runpy.run_path(str(TESTS / "cases.py"))
PROTOCOL = runpy.run_path(str(TESTS / "protocol.py"))
check = PROTOCOL["check"]
ENGINES = ("reference", "resolver")
TRIALS = ("direct", "relocated")
MIB = 1024 * 1024
SUITE_SECONDS = 600


def capture(command, cwd, timeout, max_stdout, closed_stdout=False):
    """Bound both pipes concurrently, preserving even timed-out and over-limit prefixes."""
    result = dict(exit=None, timeout_seconds=timeout, max_stdout=max_stdout)
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
    env["PATH"] = ""
    started = time.monotonic()
    output = subprocess.PIPE
    if closed_stdout:
        reader, output = os.pipe()
        os.close(reader)
    try:
        child = subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                 stdout=output, stderr=subprocess.PIPE)
    except OSError as exc:
        return dict(result, failure=str(exc)), b"", b""
    finally:
        if closed_stdout:
            os.close(output)

    def read(stream, limit):
        buf = bytearray()
        while len(buf) <= limit:
            part = stream.read(min(65536, limit + 1 - len(buf)))
            if not part:
                break
            buf.extend(part)
        if len(buf) > limit:
            child.kill()
        return bytes(buf)

    with child, ThreadPoolExecutor(max_workers=2) as pool:
        out = pool.submit(read, child.stdout, max_stdout) if child.stdout else None
        err = pool.submit(read, child.stderr, MIB)
        try:
            result["exit"] = child.wait(timeout)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            result["failure"] = "timeout"
        stdout, stderr = out.result() if out else b"", err.result()
        if len(stdout) > max_stdout or len(stderr) > MIB:
            result["failure"] = "stdout or stderr limit exceeded"
    result["seconds"] = round(time.monotonic() - started, 3)
    return result, stdout, stderr


def put(blobs, data):
    key = sha256(data).hexdigest()
    if key not in blobs:
        blobs[key] = base64.b64encode(zlib.compress(data, 3)).decode("ascii")
    return key


def get(blobs, key):
    data = zlib.decompress(base64.b64decode(blobs[key], validate=True))
    check(sha256(data).hexdigest() == key, f"corrupt captured data {key}")
    return data


def record_case(case, programs, blobs, folder):
    record = asdict(case)
    record["files"] = {name: put(blobs, data) for name, data in case.files.items()}
    record["runs"] = {}
    size = sum(map(len, case.files.values()))
    limit = min(128 * MIB, max(2 * MIB, size * 256))
    timeout = 60 if case.name.startswith(("selfhost-", "v04-selfhost-", "legacy-")) else 10
    for engine, binary in programs.items():
        trials = record["runs"][engine] = {}
        for trial in TRIALS:
            with tempfile.TemporaryDirectory(dir=folder) as temp:
                cwd = Path(temp)
                args = list(case.args)
                files = sorted(case.files)
                root = cwd
                if trial == "relocated":
                    root = cwd / "副本 with spaces"
                    files.reverse()
                    if args:
                        i = 1 if args[0] == "--project" else 0
                        args[i] = f"{root.name}/{args[i]}"
                for file in files:
                    path = root / file
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(case.files[file])
                info, stdout, stderr = capture([str(binary), *args], cwd, timeout, limit, case.closed_stdout)
                trials[trial] = dict(info, args=args, stdout=put(blobs, stdout), stdout_bytes=len(stdout),
                                     stderr=put(blobs, stderr), stderr_bytes=len(stderr))
    return record


def assess(record, blobs, std):
    case = CORPUS["Case"](**{k: record[k] for k in CORPUS["Case"].__dataclass_fields__})
    case.files = {name: get(blobs, key) for name, key in case.files.items()}
    failures = []
    streams = {}
    record.pop("first_difference", None)

    def compare(label, left, right):
        diff = PROTOCOL["difference"](left, right)
        if diff:
            record.setdefault("first_difference", dict(comparison=label, **diff))
            failures.append(f"{label} event[{diff['event_index']}]{diff['field']}")

    for engine in ENGINES:
        trials = record["runs"][engine]
        for trial in TRIALS:
            info = trials[trial]
            info.pop("summary", None)
            info.pop("observed_summary", None)
            label = engine + "/" + trial
            stdout = get(blobs, info["stdout"])
            stderr = get(blobs, info["stderr"])
            if trial == "relocated" and case.exit != 2 and info["stdout"] != trials["direct"]["stdout"]:
                failures.append(f"{engine} output changed after relocation and reverse file creation")
            if info.get("failure"):
                failures.append(f"{label} {info['failure']}")
                continue
            if info["exit"] != case.exit:
                failures.append(f"{label} exit {info['exit']}, expected {case.exit}: {stderr[:200]!r}")
            try:
                if case.exit == 2:
                    check(not stdout and stderr.decode().strip(), "expected tool error on stderr only")
                    continue
                check(not stderr, f"unexpected stderr {stderr[:200]!r}")
                if trial == "relocated" and info["stdout"] == trials["direct"]["stdout"]:
                    continue  # Identical raw bytes were checked on the direct run.
                rows = PROTOCOL["decode"](stdout)
                if trial == "direct":
                    streams[engine] = rows
                if rows and rows[-1].get("event") == "Summary":
                    info["observed_summary"] = rows[-1]
                if case.exact is not None:
                    compare("oracle vs " + label, case.exact, rows)
                if not case.exit and info["exit"] == 1:
                    for index, row in enumerate(rows):
                        if row["event"] == "Diagnostic":
                            record.setdefault("first_difference", dict(
                                comparison="expected no diagnostics vs " + label,
                                event_index=index, field=".event", expected=None, actual=row))
                            break
                PROTOCOL["validate"](case, rows, std)
                info["summary"] = info.pop("observed_summary")
            except (ValueError, KeyError, RecursionError, TypeError) as exc:
                failures.append(f"{label} {exc}")
    if len(streams) == 2:
        compare("reference vs resolver", streams["reference"], streams["resolver"])
    record["ok"] = not failures
    record["failures"] = failures


def check_projections(report):
    """Each target's merged projection must reproduce its stand-alone events."""
    records = {record["name"]: record for record in report["cases"]}
    check(len(records) == len(report["cases"]), "duplicate case name")
    blobs = report["zlib_base64"]

    def rows(record):
        raw = get(blobs, record["runs"]["reference"]["direct"]["stdout"])
        return PROTOCOL["decode"](raw)[:-1]

    def compare(single, events, target):
        # Both streams already passed wire validation. Retain only one projected
        # row at a time, especially for checker and native with shared modules.
        projected = (dict(row, targets=[target]) for row in events if target in row["targets"])
        for index, (left, right) in enumerate(zip_longest(rows(single), projected)):
            field = PROTOCOL["mismatch"](left, right)
            if field:
                return dict(event_index=index, field=field, expected=left, actual=right)

    for prefix in ("v04-selfhost-", "selfhost-"):
        merged = records.get(prefix + "all")
        if not merged or not merged["ok"]:
            continue
        events = rows(merged)
        for target in sorted({t for row in events for t in row["targets"]}):
            single = records.get(prefix + target)
            if not report.get("selected"):
                check(single is not None, f"missing single-target comparison for {prefix}{target}")
            if not single or not single["ok"]:
                continue
            diff = compare(single, events, target)
            if diff:
                merged["ok"] = False
                merged["first_difference"] = dict(comparison=target + " vs all-targets", **diff)
                failure = f"{target} projection event[{diff['event_index']}]{diff['field']}"
                merged["failures"].append(failure)
                print(f"FAIL {merged['name']} {failure}", file=sys.stderr)
                break


def collect(args, report):
    check(args.reference.is_file() and args.resolver.is_file(), "missing resolver executable")
    check(args.project.is_file(), "missing selfhost manifest")
    binaries = {name: getattr(args, name).resolve() for name in ENGINES}
    report.update(commands={k: str(v) for k, v in binaries.items()}, project=str(args.project.resolve()))
    blobs = report["zlib_base64"]
    source = CORPUS["V04"] if args.v04 else ROOT
    std = {"std." + path.stem: path.read_bytes() for path in sorted((source / "std").glob("*.lite"))}
    report["standard_library"] = {k: put(blobs, v) for k, v in std.items()}
    started = time.monotonic()
    with tempfile.TemporaryDirectory(dir=args.out.parent) as tmp:
        isolated = {}
        for name, binary in binaries.items():
            directory = Path(tmp).resolve() / name
            directory.mkdir()
            isolated[name] = Path(shutil.copy2(binary, directory / (name + ".exe")))
        # A concurrent build may replace the original during the suite.
        digests = {name: sha256(path.read_bytes()).hexdigest() for name, path in isolated.items()}
        report["binary_sha256"] = digests
        check(len(set(digests.values())) == 2, "reference and resolver must be distinct binaries")
        for case in CORPUS["cases"](args.project.resolve(), v04=args.v04):
            if args.case and case.name not in args.case:
                continue
            record = record_case(case, isolated, blobs, tmp)
            report["cases"].append(record)
            assess(record, blobs, std)
            if not record["ok"]:
                print(f"FAIL {case.name} {record['failures'][0]}", file=sys.stderr)
            check(not any(info.get("failure") for runs in record["runs"].values() for info in runs.values()),
                  "execution limit or launch failure")
            check(time.monotonic() - started <= SUITE_SECONDS, "suite time limit")
            if args.case and len(report["cases"]) == len(set(args.case)):
                break
    if args.case:
        check(set(args.case) == {r["name"] for r in report["cases"]}, "unknown --case")
    report["complete"] = True


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in (*ENGINES, "project", "out", "replay"):
        cli.add_argument("--" + name, type=Path)
    cli.add_argument("--case", action="append", help="select case by name, repeatable")
    cli.add_argument("--v04", action="store_true", help="run only the frozen v0.4.0 suite")
    args = cli.parse_args()
    if args.v04:
        args.project = CORPUS["V04"] / "selfhost/lite.toml"
    if args.replay:
        if any((args.out, args.reference, args.resolver, args.project, args.case)):
            cli.error("--replay takes only an existing JSON report")
    elif not all((args.out, args.reference, args.resolver, args.project)):
        cli.error("--reference, --resolver, --project and --out are required")
    started = time.monotonic()
    report = dict(version=1, protocol="names", complete=False, selected=args.case, cases=[], zlib_base64={})
    try:
        if args.replay:
            report = json.loads(args.replay.read_bytes())
            check(report["protocol"] == "names" and report["version"] == 1, "unsupported report")
            blobs = report["zlib_base64"]
            std = {k: get(blobs, v) for k, v in report["standard_library"].items()}
            for record in report["cases"]:
                assess(record, blobs, std)
                if not record["ok"]:
                    print(f"FAIL {record['name']} {record['failures'][0]}", file=sys.stderr)
        else:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            collect(args, report)
        check_projections(report)
    except (OSError, KeyError, ValueError, TypeError, zlib.error) as exc:
        print(exc, file=sys.stderr)
        if args.replay:
            return 1
        report["complete"] = False
        report["error"] = str(exc)
    records = report["cases"]
    report["total"] = len(records)
    report["passed"] = sum(r["ok"] for r in records)
    report["ok"] = report["complete"] and bool(records) and report["passed"] == len(records)
    report["seconds"] = round(time.monotonic() - started, 3)
    if not args.replay:
        args.out.write_text(json.dumps(report, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"resolver conformance: {report['passed']}/{len(records)} passed, complete={report['complete']}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
