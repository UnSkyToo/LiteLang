"""Run the frozen v04 context and v05 CLI clients, keeping their original assertions.

python -I tools/v07/qt/clients.py path/to/lite.exe target/v07/G/baseline/0001/5593cf4.zip
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import traceback
from zipfile import ZipFile


def invoke(directory, env, label, *argv):
    cmd = list(map(str, argv))
    (directory / f"{label}.argv").write_text(json.dumps(cmd), encoding="utf-8")
    proc = subprocess.run(cmd, cwd=directory, env=env, capture_output=True, timeout=300)
    (directory / f"{label}.stdout").write_bytes(proc.stdout)
    (directory / f"{label}.stderr").write_bytes(proc.stderr)
    (directory / f"{label}.status").write_text(str(proc.returncode), encoding="ascii")
    if proc.returncode:
        print(label, proc.stderr.decode("utf-8", errors="replace")[:800])
    return proc


def main():
    root = Path(__file__).resolve().parents[3]
    base = root / "target/v07/QT/clients"
    base.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=base))
    print(folder, flush=True)
    local = folder / "lite.exe"
    shutil.copyfile(sys.argv[1], local)
    suite = folder / "suite"
    with ZipFile(sys.argv[2]) as archive:
        for file in archive.namelist():
            if file.startswith(("tests/", "src/", "std/", ".cargo/")) or file in ("Cargo.toml", "Cargo.lock"):
                archive.extract(file, suite)
    env = dict(os.environ, CARGO_BIN_EXE_lite=str(local), CARGO_MANIFEST_DIR=str(suite),
               CARGO_BUILD_JOBS="2", TMP=str(folder), TEMP=str(folder))
    if len(sys.argv) > 3:
        lib = Path(sys.argv[3]).resolve(strict=True)
    else:
        build = invoke(suite, env, "build", "cargo", "build", "--offline", "--locked", "--lib",
                       "--target-dir", folder / "cargo")
        if build.returncode:
            return 2
        lib = folder / "cargo/debug"
    serde, = lib.rglob("libserde_json-*.rlib")
    opts = ["--test", "--edition=2024", "-C", "target-feature=+crt-static",
            "--extern", f"serde_json={serde}", "--extern", f"lite={lib / 'liblite.rlib'}"]
    for path in sorted({p.parent for p in lib.rglob("lib*.rlib")}):
        opts.extend(["-L", f"dependency={path}"])
    summary = {"exe": hashlib.sha256(local.read_bytes()).hexdigest()}
    failed = False
    for suite_name, filters in [("v04_queries", ["context::"]), ("v05_cli", [])]:
        client = folder / f"{suite_name}.exe"
        path = suite / "tests" / f"{suite_name}.rs"
        result = invoke(folder, env, suite_name + "-build", "rustc", *opts, path, "-o", client)
        if result.returncode:
            return 2
        result = invoke(folder, env, suite_name, client, "--test-threads=1", *filters)
        rows = [s for s in result.stdout.decode("utf-8", errors="replace").splitlines()
                if s.startswith("test ") and " ... " in s]
        failed |= result.returncode != 0 or len(rows) != (6 if suite_name == "v04_queries" else 9)
        print(*rows, sep="\n", flush=True)
        summary[suite_name] = rows
    # Load only the frozen harness, which supplies its own independent
    # controls and records the exact inputs and streams for the first failure.
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(suite / "tests/v05_queries"))
    from harness import Trial, save
    import queries
    results = {}
    for name, case in vars(queries).items():
        if not name.startswith("A") or not callable(case):
            continue
        trial = Trial(folder / name, local)
        try:
            case(trial)
        except Exception:
            failed = True
            trial.reproducer()
            (trial.root / "failure.txt").write_text(traceback.format_exc(), encoding="utf-8")
            results[name] = "failed"
        else:
            results[name] = "passed"
        save(trial.root / "commands.json", trial.log)
        print(name, results[name], flush=True)
    failed |= len(results) != 18
    summary["queries"] = results
    (folder / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
