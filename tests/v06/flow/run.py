"""Compile the private MIR pass against a standalone checker in a fresh tree."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
WORK = ROOT / "target/v06/flow"
# Separate inventory so a skipped assertion or a truncated transcript
# cannot be hidden by printing the final success line.
ACCEPT = """conditional reinitialize self two-phase handoff traced no-gc
unpack capture-write literal-view unreachable live-tag""".split()
REJECT = """loop-move leak use-after readonly wrong-arm canceled iteration-write
alias loan-join unique-copy unpack-twice capture-move capture-lifetime view-lifetime
expired-element no-gc-allocation root-backedge duplicate-release wrong-tag""".split()


def check_capture(native, stage):
    """Inspect the transfer before checking the caller's observable values."""
    source = stage / "capture.lite"
    shutil.copy2(HERE / source.name, source)
    base = [native, "build", source, "--no-gc", "--no-cache", "--json", "--json-version", "2"]

    def build(kind, flags):
        result = subprocess.run(base + flags, cwd=stage, capture_output=True, timeout=180)
        (stage / f"{kind}.stdout").write_bytes(result.stdout)
        (stage / f"{kind}.stderr").write_bytes(result.stderr)
        result.check_returncode()
        report = json.loads(result.stdout)
        if not report["ok"] or report["backend"] != "selfhost":
            raise SystemExit(f"failed selfhost build in {stage}")
        return Path(report["output"])

    dump = json.loads(build("mir", ["--emit", "mir"]).read_bytes())
    snapshots = []
    for body in dump["bodies"]:
        code = body["code"]
        for block in body["blocks"]:
            steps = code[block["first"] : block["end"]]
            for index, step in enumerate(steps):
                if step["role"] == "replacement_value":
                    snapshots.append(steps[max(0, index - 1) : index + 3])
    if len(snapshots) != 1 or [op["op"] for op in snapshots[0]] != [
        "Retain", "Assign", "Release", "Replace"
    ]:
        raise SystemExit(f"unexpected replacement sequence {snapshots}")
    retain, save, drop, store = snapshots[0]
    dest = store["out"]
    if (
        any(op["args"][0]["place"] != dest for op in (retain, save, drop))
        or save["args"][0]["mode"] != "copy"
        or store["args"][0]["place"] != save["out"]
        or store["args"][0]["mode"] != "move"
        or save["out"] == dest
    ):
        raise SystemExit(f"unexpected replacement operands {snapshots}")
    program = build("exe", ["--test-runtime", "--linker", "lld"])
    result = subprocess.run([program], cwd=stage, capture_output=True, timeout=30)
    (stage / "capture.stdout").write_bytes(result.stdout)
    (stage / "capture.stderr").write_bytes(result.stderr)
    if (
        result.returncode != 42
        or result.stdout != b"ok\nok!!\n"
        or not result.stderr.startswith(b"lite:alloc calls=")
        or not result.stderr.rstrip().endswith(b" live=0")
    ):
        raise SystemExit(f"unexpected capture result {result}")
    print("PASS capture")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=Path, default=ROOT / "target/release/lite.exe")
    parser.add_argument("--host", type=Path, default=ROOT / "selfhost")
    parser.add_argument("--native", type=Path, help="also test capture.lite using native and LLD")
    args = parser.parse_args()
    WORK.mkdir(parents=True, exist_ok=True)
    stage = Path(tempfile.mkdtemp(dir=WORK, prefix="graphs-"))
    print(stage, flush=True)
    check = Path("semantics/check")
    src = stage / "src"
    for folder in ("syntax", "semantics"):
        shutil.copytree(
            args.host / "src" / folder, src / folder, ignore=shutil.ignore_patterns("mir_*.lite")
        )
    for pattern in ("mir_model.lite", "mir_control_state.lite", "mir_abi_model.lite", "mir_flow*.lite"):
        for path in (ROOT / "selfhost/src" / check).glob(pattern):
            shutil.copy2(path, src / check)
    shutil.copy2(HERE / "graphs.lite", src / check)
    (src / "flow").mkdir()
    (src / "flow/main.lite").write_text(
        "import semantics.check;\nint Main() { return check.FlowFixtures(); }\n", encoding="utf-8"
    )
    (stage / "lite.toml").write_text(
        '[project]\nname = "tests"\nsource = "src"\n[targets]\nflow = "flow"\n',
        encoding="utf-8",
    )
    (stage / "input.lite").write_text("int Main() { return 0; }\n", encoding="utf-8")
    seed = str(args.seed.resolve(strict=True))
    flags = ["--project", "lite.toml", "--target", "flow", "--no-gc"]
    for command in ("check", "build"):
        subprocess.run([seed, command, *flags], cwd=stage, check=True)
    executable = stage / ".lite/flow/flow.exe"
    result = subprocess.run([executable], cwd=stage, capture_output=True)
    (stage / "stdout.txt").write_bytes(result.stdout)
    (stage / "stderr.txt").write_bytes(result.stderr)
    output = result.stdout.decode("utf-8")
    print(output, end="")
    lines = output.splitlines()
    seen = [line.split()[:2] for line in lines[:-1]]
    expected = [["ok", name] for name in ACCEPT] + [["reject", name] for name in REJECT]
    if (
        result.stderr
        or result.returncode
        or lines[-1:] != ["PASS"]
        or sorted(seen) != sorted(expected)
    ):
        raise SystemExit(f"graph tests failed ({result.returncode}) {result.stderr!r}")
    if args.native:
        check_capture(args.native.resolve(strict=True), stage)


if __name__ == "__main__":
    main()
