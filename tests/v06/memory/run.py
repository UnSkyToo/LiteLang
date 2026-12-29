"""Run with python -I tests/v06/memory/run.py PATH_TO_NATIVE in an x64 MSVC shell."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
# Reachable objects before each function's final cleanup and after Main.
# Columns after that are copied elements, required retains and list allocations.
# The callback case permits additional balanced reads of the indexed element.
CASES = {
    "nested": ([4, 0], 0, 0, 3),
    "cycle": ([2, 2, 0], 0, 3, 1),
    "loop": ([1, 0], 0, 0, 0),
    "tables": ([1, 0], 0, 0, 1),
    "nullable": ([], 0, 0, 0),
    "callbacks": ([], 3, 1, 3),
    "transfer": ([], 0, 0, 4),
    "platform": ([], 0, 0, 0),
}


def run(folder, name, args, code):
    env = dict(os.environ, LITE_TEST_LIST="1")
    env.pop("LITE_TEST_COPIES", None)
    prefix = folder / name
    prefix.with_suffix(".argv").write_text(json.dumps(args), encoding="utf-8")
    try:
        result = subprocess.run(args, cwd=folder, env=env, capture_output=True, timeout=120)
    except subprocess.TimeoutExpired as error:
        prefix.with_suffix(".out").write_bytes(error.stdout or b"")
        prefix.with_suffix(".err").write_bytes(error.stderr or b"")
        prefix.with_suffix(".exit").write_text("timeout", encoding="ascii")
        raise
    prefix.with_suffix(".out").write_bytes(result.stdout)
    prefix.with_suffix(".err").write_bytes(result.stderr)
    prefix.with_suffix(".exit").write_text(str(result.returncode), encoding="ascii")
    if result.returncode != code:
        raise ValueError(f"{prefix} expected exit {code}, got {result.returncode}")
    return result


def check(folder, case, options):
    folder.mkdir()
    (folder / "main.lite").write_bytes((HERE / f"{case}.lite").read_bytes())
    roots, copies, retains, lists = CASES[case]
    args = [str(options.compiler), "build", "main.lite", "--profile", options.profile,
            "--json", "--test-runtime", "--no-cache"]
    if roots:
        bad = run(folder, "forbid", [*args, "--no-gc"], 1)
        rejection = json.loads(bad.stdout)
        if rejection["ok"] or not any(d["code"] == "E0501" for d in rejection["diagnostics"]):
            raise ValueError(f"{case} expected GC rejection")
    else:
        args.append("--no-gc")
    report = json.loads(run(folder, "build", args, 0).stdout)
    if not report["ok"] or report["backend"] != options.backend:
        raise ValueError(f"{case} unexpected backend or build status")
    ir = Path(report["artifacts"]["ir"]).read_bytes()
    link = Path(report["artifacts"]["map"]).read_bytes()
    if (b"lite_gc_" in ir) != bool(roots) or (b"lite_gc_" in link) != bool(roots):
        raise ValueError(f"{case} wrong tracing dependency")
    if case == "platform":
        for resource in (b"writer", b"lock", b"temp_dir"):
            if b"call void @lite_fs_drop_" + resource + b"(" not in ir:
                raise ValueError(f"missing platform drop {resource!r}")
    # Leave every build and raw stream in its own fresh directory for replay.
    work = folder / "execution"
    work.mkdir()
    result = run(work, "run", [report["output"]], 42)
    extra = {p.name for p in work.iterdir()} - {"run.argv", "run.exit", "run.out", "run.err"}
    if result.stdout or extra:
        raise ValueError(f"{case} unexpected output or filesystem residue {extra}")
    lines = result.stderr.decode("ascii").splitlines()
    if len(lines) != len(roots) + 2 or lines[:-2] != [f"lite:gc live={n}" for n in roots]:
        raise ValueError(f"{case} incorrect collection sequence {lines}")
    counts = re.fullmatch(r"lite:list copies=(\d+) retains=(\d+) releases=(\d+)", lines[-2])
    alloc = re.fullmatch(r"lite:alloc calls=(\d+) live=0", lines[-1])
    if not counts or not alloc or (int(alloc[1]) == 0) != (case == "nullable"):
        raise ValueError(f"{case} unexpected allocation report {lines}")
    copied, kept, dropped = map(int, counts.groups())
    maximum = 3 if case == "callbacks" else retains
    if copied != copies or dropped != lists + kept or not retains <= kept <= maximum:
        raise ValueError(f"{case} incorrect list ownership {lines}")
    print(case, *lines, sep=" | ", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("--backend", choices=("selfhost", "seed"), default="selfhost")
    parser.add_argument("--profile", choices=("dev", "release"), default="dev")
    options = parser.parse_args()
    options.compiler = options.compiler.resolve(strict=True)
    root = HERE.parents[2] / "target" / "v06" / "memory"
    root.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=root, prefix=f"{options.backend}-{options.profile}-"))
    print(folder, flush=True)
    for case in CASES:
        check(folder / case, case, options)
