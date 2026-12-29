"""Check each hand-authored MIR graph and optionally the native CLI.

The probe project contains the real checker and ABI, but no MIR lowering,
cleanup pass, optimizer or emitter. Keep raw streams in target/v06/verify.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CASES = ROOT / "tests/v06/mirverify"
WORK = ROOT / "target/v06/verify"


def check_evidence(data, oracle):
    lines = data.decode("utf-8").splitlines()
    if not lines or len(lines) != len(oracle):
        raise ValueError(f"expected {len(oracle)} cases, received {len(lines)}")
    rejected = 0
    for i, (line, want) in enumerate(zip(lines, oracle), 1):
        name, _, reason = want.partition(" ")
        label, tab, result = line.partition("\t")
        ok = result == ""
        if reason:
            rejected += 1
            ok = result.startswith("internal MIR ") and result.endswith(" " + reason)
            if name == "bad-edge":
                ok = bool(re.fullmatch(r"internal MIR built .* invalid goto successor \d+/2", result))
        if label != name or not tab or not ok:
            raise ValueError(f"case {i} expected {want!r}, got {line!r}")
    return {"accepted": len(lines) - rejected, "rejected": rejected}


def stage_project(stage, host):
    src = stage / "src"
    check = Path("semantics/check")
    for folder in ("syntax", "semantics"):
        shutil.copytree(host / "src" / folder, src / folder, ignore=shutil.ignore_patterns("mir_*.lite"))
    for pattern in ("mir_model.lite", "mir_control_state.lite", "mir_abi*.lite", "mir_verify*.lite"):
        for path in (ROOT / "selfhost/src" / check).glob(pattern):
            shutil.copy2(path, src / check)
    shutil.copy2(CASES / "probe.lite", src / check)
    (src / "probe").mkdir()
    (src / "probe/main.lite").write_text(
        "import semantics.check;\nint Main() { return check.VProof(); }\n", encoding="utf-8"
    )
    (stage / "lite.toml").write_text(
        '[project]\nname = "mirverify"\nsource = "src"\n[targets]\nprobe = "probe"\n', encoding="utf-8"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=Path, default=ROOT / "target/debug/lite.exe")
    parser.add_argument("--host", type=Path, default=ROOT / "selfhost")
    parser.add_argument("--native", type=Path)
    args = parser.parse_args()
    WORK.mkdir(parents=True, exist_ok=True)
    stage = Path(tempfile.mkdtemp(dir=WORK, prefix="cases-"))
    print(stage, flush=True)
    stage_project(stage, args.host)
    shutil.copy2(CASES / "expected.txt", stage)
    oracle = (stage / "expected.txt").read_text(encoding="utf-8").splitlines()

    def run(label, command):
        exe = command[0].resolve(strict=True)
        command = [str(exe), *command[1:]]
        record = {"argv": command, "sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
        result = subprocess.run(command, cwd=stage, capture_output=True, timeout=300)
        (stage / f"{label}.stdout").write_bytes(result.stdout)
        (stage / f"{label}.stderr").write_bytes(result.stderr)
        record["code"] = result.returncode
        (stage / f"{label}.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
        if result.returncode or result.stderr:
            raise SystemExit(f"{label} failed ({result.returncode}) see {stage}")
        return result.stdout

    flags = ["--project", "lite.toml", "--target", "probe", "--no-gc"]
    for step in ("check", "build"):
        run(step, [args.seed, step, *flags])
    data = run("cases", [stage / ".lite/probe/probe.exe"])
    counts = check_evidence(data, oracle)
    if args.native:
        raw = run("native", [args.native, "verify", "--mir", "--json"])
        result = json.loads(raw)
        if (result.get("ok") is not True or result.get("status") != "passed"
                or result.get("version") != 2 or result.get("backend") != "selfhost"):
            raise SystemExit(f"unexpected native report {result!r}")
    print(json.dumps(counts))


if __name__ == "__main__":
    main()
