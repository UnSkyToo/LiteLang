"""Run the frozen, unedited v0.4 and v0.5 consumers on a pair of CLI executables."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import traceback

ROOT = Path(__file__).resolve().parents[3]
TESTS = {
    "v04_queries": ["navigation::", "impact::a17_added_required", "impact::a17_body_only_effect",
                    "impact::a17_equal_length_alias", "impact::a19_patch_snapshot"],
    "v04_project": ["a03_diamond_and_mutual_recursion", "a03_missing_then_added_module",
                    "a03_snapshot_tracks_reachable_inputs", "a07_definitions_are_lexical"],
}


def run(folder, label, args, env):
    record = list(map(str, args))
    (folder / (label + ".argv")).write_text(json.dumps(record), encoding="utf-8")
    p = subprocess.run(record, env=env, cwd=folder, capture_output=True, timeout=180)
    (folder / (label + ".stdout")).write_bytes(p.stdout)
    (folder / (label + ".stderr")).write_bytes(p.stderr)
    return p


def rust_clients(folder, frozen, lib, exe):
    # Case::new creates data next to the CLI. Use a private copy per run.
    local = folder / "lite.exe"
    shutil.copyfile(exe, local)
    env = dict(os.environ, CARGO_BIN_EXE_lite=str(local), CARGO_MANIFEST_DIR=str(frozen))
    deps = list(lib.rglob("lib*.rlib"))
    serde, = [p for p in deps if p.name.startswith("libserde_json-")]
    common = ["rustc", "--test", "--edition=2024", "-C", "target-feature=+crt-static",
              "--extern", "lite=" + str(lib / "liblite.rlib"), "--extern", "serde_json=" + str(serde)]
    for path in sorted({p.parent for p in deps}):
        common.extend(["-L", "dependency=" + str(path)])
    results = {}
    for name, selectors in TESTS.items():
        binary = folder / (name + ".exe")
        p = run(folder, name + "-compile",
                [*common, frozen / "tests" / (name + ".rs"), "-o", binary], env)
        if p.returncode:
            raise RuntimeError(p.stderr.decode(errors="replace")[:1200])
        p = run(folder, name, [binary, "--test-threads=1", *selectors], env)
        lines = p.stdout.decode(errors="replace").splitlines()
        cases = [line for line in lines if line.startswith("test ") and " ... " in line]
        results[name] = {"exit": p.returncode, "tests": cases}
        assert len(cases) == (12 if name == "v04_queries" else 4), lines[:15]
    return results


def python_clients(folder, exe):
    from harness import Trial, save
    import queries

    results = {}
    for name in ["A22_box", "A22_contracts", "A25_nested"]:
        trial = Trial(folder / name, exe)
        try:
            getattr(queries, name)(trial)
        except Exception:
            trial.reproducer()
            (trial.root / "traceback.txt").write_text(traceback.format_exc(), encoding="utf-8")
            results[name] = {"exit": 1, "last": trial.log[-1]["argv"][1:]}
        else:
            results[name] = {"exit": 0, "requests": len(trial.log)}
        save(trial.root / "commands.json", trial.log)
    return results


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--frozen", type=Path, required=True, help="v0.6.0 source checkout")
    parser.add_argument("--lib", type=Path, required=True, help="isolated cargo build --lib debug directory")
    parser.add_argument("--lite", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    args = parser.parse_args()
    base = ROOT / "target/v07/QN/clients"
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="run-", dir=base))
    print(out, flush=True)
    frozen = args.frozen.resolve(strict=True)
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(frozen / "tests/v05_queries"))
    summary = {}
    failed = False
    for tag, path in [("reference", args.lite), ("candidate", args.candidate)]:
        exe = path.resolve(strict=True)
        folder = out / tag
        folder.mkdir()
        rows = rust_clients(folder, frozen, args.lib.resolve(strict=True), exe)
        rows.update(python_clients(folder, exe))
        summary[tag] = {"sha256": hashlib.sha256(exe.read_bytes()).hexdigest(), "results": rows}
        failed |= any(item["exit"] != 0 for item in rows.values())
        print(tag, {key: item["exit"] for key, item in rows.items()}, flush=True)
        (out / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
