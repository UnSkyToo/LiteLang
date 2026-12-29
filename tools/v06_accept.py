"""Run the supplementary Windows candidate checks. No packaging or promotion."""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
ANSWERS = ROOT / "tests/v06/maintenance"


def fingerprint(path):
    raw = path.read_bytes()
    return {"length": len(raw), "sha256": sha256(raw).hexdigest()}


def sessions():
    rows = json.loads((ANSWERS / "sessions.json").read_bytes())
    expected = {(n, group) for n in range(1, 9) for group in ("plain", "why")}
    if len(rows) != len(expected) or len({row["session"] for row in rows}) != len(expected):
        raise ValueError("missing or repeated participant")
    for row in rows:
        expected.remove((row["number"], row["group"]))
        directory = ANSWERS / str(row["number"]) / row["group"]
        for field in ("input", "answer"):
            if fingerprint(directory / f"{field}.json") != row[field]:
                raise ValueError(f"{field} has changed for {directory}")
    return rows


def commands(group, work, exe, tools):
    seed, native, checker, reference = (exe[k] for k in ("seed", "native", "checker", "reference"))
    python = [sys.executable, "-I", "-B"]
    if group == "components":
        yield "verifier", [*python, "tools/v06_mirverify.py", "--seed", seed, "--native", native]
        yield "control", [*python, "tests/v06/control/run.py", "--native", native]
        yield "expressions", [*python, "tests/v06/expr/run.py", "--native", native]
        yield "flow", [*python, "tests/v06/flow/run.py", "--seed", seed, "--native", native]
        yield "abi", [*python, "tools/v06_abi.py", "--seed", seed, "--native", native]
        yield "diagnostics", [*python, "tools/v06_diagnostics.py", "--lite", seed, "--checker", checker,
                              "--reference", reference, "--native", native, "--work", work]
        yield "driver", [*python, "tools/v06_driver.py", "--lite", seed, "--native", native, "--out", work]
        yield "platform", ["pwsh", "-NoProfile", "-File", "tests/v06/platform/run.ps1", "-Lite", seed,
                           "-Checker", checker, "-Native", native, "-Work", work]
        yield "query", [*python, "tools/v06_query.py", "--native", native, "--out", work]
    elif group == "oracle":
        probe = [*python, "tools/v06_oracle.py"]
        yield "negative-controls", [*probe, "--self-test"]
        dual = [*probe, "--lite", seed, "--native", native, "--work", work]
        yield "ordinary", [*dual, "--holdout", "tests/v06/oracle/holdout.json"]
        yield "resources", [*dual, "--probe"]
    elif group == "ai":
        token = work.name
        yield "conditions", [*python, "tools/v06_lab_cases.py", "judge", ANSWERS, "--lite", seed,
                             "--native", native, "--out", work / "conditions"]
        mir = [*python, "tools/v06_lab_mir.py"]
        flags = ["--work", ROOT / "target/v06/labmir" / token, "--source", ROOT / "selfhost",
                 "--seed", seed, "--toolchain", tools]
        yield "invalid-mir", [*mir, "initial", *flags]
        for n in (2, 3, 4, 5):
            for arm in ("plain", "why"):
                yield f"ai-{n}-{arm}", [*mir, "judge", n, arm, *flags, "--answers", ANSWERS]
        cache = [*python, "tools/v06_lab_rust.py"]
        flags = ["--work", ROOT / "target/v06/labrust" / token, "--toolchain", tools]
        yield "invalid-publication", [*cache, "refault", *flags]
        yield "publication", [*cache, "replay", *flags, "--answers", ANSWERS]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("group", choices=["components", "oracle", "ai"])
    for name in ("seed", "native", "checker", "reference", "out", "toolchain"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix=args.group + "-", dir=args.out.resolve()))
    print(work, flush=True)
    exe = {k: getattr(args, k).resolve(strict=True) for k in ("seed", "native", "checker", "reference")}
    tools = args.toolchain.resolve(strict=True)
    env = dict(os.environ, LITE_NATIVE=str(exe["native"]), LITE_TOOLCHAIN=str(tools), PYTHONUTF8="1")
    inputs = {**exe, "llvm": tools / "bin/llvm.txt", "runtime": tools / "lib/runtime.txt"}
    signatures = {k: fingerprint(path) for k, path in inputs.items()}
    report = {"version": 2, "group": args.group, "status": "incomplete", "inputs": signatures,
              "locations": {k: str(v) for k, v in inputs.items()}, "commands": []}
    if args.group == "ai":
        report["sessions"] = sessions()
    try:
        for name, argv in commands(args.group, work, exe, tools):
            row = {"name": name, "argv": list(map(str, argv)), "cwd": str(ROOT)}
            report["commands"].append(row)
            start = time.monotonic()
            with (work / f"{name}.stdout").open("xb") as out, (work / f"{name}.stderr").open("xb") as err:
                proc = subprocess.run(row["argv"], cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                                      stdout=out, stderr=err, timeout=3600)
            row.update(exit=proc.returncode, seconds=round(time.monotonic() - start, 3))
            for stream in ("stdout", "stderr"):
                row[stream] = fingerprint(work / f"{name}.{stream}")
            print(name, proc.returncode, row["seconds"], flush=True)
        if any(fingerprint(path) != signatures[k] for k, path in inputs.items()):
            raise ValueError("candidate or toolchain changed during verification")
        report["status"] = "failed" if any(c["exit"] != 0 for c in report["commands"]) else "passed"
    finally:
        (work / "report.json").write_bytes((json.dumps(report, ensure_ascii=False, indent=2) + "\n").encode())
    return int(report["status"] != "passed")


if __name__ == "__main__":
    sys.exit(main())
