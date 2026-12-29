"""Exercise the actual native driver. Run from an x64 MSVC environment.

python -I tests/v06/emit/run.py path/to/native.exe
"""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def execute(directory, label, command, expected):
    record = {"argv": list(map(str, command)), "expected": expected}
    evidence = directory / (label + ".json")
    evidence.write_text(json.dumps(record, indent=2), encoding="utf-8")
    result = subprocess.run(command, cwd=directory, capture_output=True, timeout=180)
    (directory / (label + ".stdout")).write_bytes(result.stdout)
    (directory / (label + ".stderr")).write_bytes(result.stderr)
    record["exit"] = result.returncode
    evidence.write_text(json.dumps(record, indent=2), encoding="utf-8")
    if result.returncode != expected or result.stderr:
        raise RuntimeError(f"{label}: exit {result.returncode}, expected {expected}, "
                           f"stderr {result.stderr[:200]!r}")
    return result.stdout


def run(native):
    base = ROOT / "target/v06/emit"
    base.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="callback-", dir=base))
    print(work, flush=True)
    source = (HERE / "callback.lite").read_bytes()
    (work / "callback.lite").write_bytes(source)
    raw = execute(work, "build", [native, "build", "callback.lite", "--no-gc", "--no-cache",
                                  "--linker", "lld", "--profile", "dev", "--debug", "lines", "--json"], 0)
    report = json.loads(raw)
    if not report["ok"] or report["backend"] != "selfhost":
        raise RuntimeError("expected selfhost build")
    ir = Path(report["artifacts"]["ir"]).read_text(encoding="utf-8")
    # Match physical roles but leave temporary and instance numbering free.
    entries = re.findall(r"define internal i32 (@[\w.]+)\(ptr %out, ptr %error, ptr %env, i32 %arg0\)", ir)
    if len(entries) != 2 or any(f"store ptr {name}," not in ir for name in entries):
        raise RuntimeError("expected addressable entries for Step and the lambda")
    direct = re.findall(r"call i32 (@[\w.]+)\(ptr %\w+, ptr %\w+, ptr null, i32 ", ir)
    if not set(entries).intersection(direct):
        raise RuntimeError("missing direct call with empty environment")
    if not re.search(r"call i32 %\w+\(ptr %\w+, ptr %\w+, ptr %\w+, i32 ", ir):
        raise RuntimeError("missing indirect call with both outputs and captured environment")
    if hashlib.sha256(source).hexdigest() not in ir or "!lite.span" not in ir:
        raise RuntimeError("missing source identity or byte ranges")
    for label, args, expected in (("ok", [], 42), ("failed", ["x"], 27)):
        if execute(work, label, [report["output"], *args], expected):
            raise RuntimeError(f"unexpected stdout for {label}")
    print("callback passed (42, 27)")


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(strict=True))
