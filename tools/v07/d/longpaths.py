"""Reproduce the frozen clients' directory depth without writing to V's evidence."""
from pathlib import Path
import argparse
import os
import json
import shutil
import sys
import subprocess
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify import ROOT, Trial, save, digest


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    parser.add_argument("--client", type=Path, default=ROOT / "target/v07/V/clients/1230-113034-cymr6vx6")
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("invalid run")
    trial = Trial(opt.lite, opt.toolchain, "paths" + opt.run, opt.lib)
    # Keep all real source bytes, not old output directories or binaries.
    out = opt.client / "cargo/debug/build/lite"
    v03 = next(out.glob("*/out/v03-*-89"))
    v04 = next(out.glob("*/out/v04-lang-*-75"))
    v05 = next((opt.client / "suite/target/v05/native").glob("reverseBounds-*"))
    cases = [(v03, len(str(v03)), 80), (v04, len(str(v04)), 80),
             (v05, len(str(v05)), 80), (v03, 90, 210), (v03, 157, 210)]
    failures = []
    for i, (src, length, temp_len) in enumerate(cases):
        label = f"case{i}"
        entry = "main.lite"
        path = trial.root / (str(i) + "p" * (length - len(str(trial.root)) - 2))
        path.mkdir()
        temp = trial.root / ("t" + str(i) + "x" * (temp_len - len(str(trial.root)) - 3))
        temp.mkdir()
        files = {}
        for f in src.rglob("*.lite"):
            if f.is_file() and ".lite" not in f.parts:
                rel = f.relative_to(src)
                (path / rel).parent.mkdir(exist_ok=True, parents=True)
                shutil.copyfile(f, path / rel)
                files[str(rel)] = digest(f)
        if (src / "lite.toml").exists():
            shutil.copyfile(src / "lite.toml", path / "lite.toml")
        args = [trial.compiler, "build", entry, "--test-runtime", "--no-gc", "--json"]
        env = trial.env | dict(TEMP=str(temp), TMP=str(temp))
        save(trial.root / (label + ".input.json"), dict(argv=list(map(str, args)), source=str(src),
             files=files, cwd=str(path), temp=str(temp), cwd_chars=len(str(path)), temp_chars=len(str(temp))))
        p = subprocess.run(args, cwd=path, env=env, capture_output=True, timeout=180)
        (trial.root / (label + ".stdout")).write_bytes(p.stdout)
        (trial.root / (label + ".stderr")).write_bytes(p.stderr)
        row = json.loads(p.stdout)
        save(trial.root / (label + ".exit.json"), dict(exit=p.returncode))
        print(label, len(str(path)), len(str(temp)), p.returncode, str(row["diagnostics"])[:260], flush=True)
        if p.returncode or p.stderr or not row["ok"]:
            failures.append(label)
            continue
        assert (path / row["output"]).is_file()
        assert not any((path / ".lite").rglob("msvc-*"))
        assert not list(temp.iterdir())
    assert not failures, failures


if __name__ == "__main__":
    main()
