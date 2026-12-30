"""Compile unchanged frozen CLI clients for a private copy of a supplied lite.exe.

Use cargo build --lib --locked on the same frozen tree first. Supply --lib
pointing at the resulting private debug directory. Use the matching inbound
LITE_TOOLCHAIN and LIB settings for the native cases.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess


def run(folder, label, cmd, env):
    args = list(map(str, cmd))
    (folder / (label + ".argv")).write_text(json.dumps(args), encoding="utf8")
    result = subprocess.run(args, cwd=folder, capture_output=True, env=env, timeout=360)
    (folder / (label + ".stdout")).write_bytes(result.stdout)
    (folder / (label + ".stderr")).write_bytes(result.stderr)
    (folder / (label + ".exit")).write_text(str(result.returncode), encoding="utf8")
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--lite", required=True, type=Path)
    parser.add_argument("--lib", required=True, type=Path)
    parser.add_argument("--frozen", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    frozen = args.frozen.resolve(strict=True)
    lib = args.lib.resolve(strict=True)
    exe = out / "lite.exe"
    shutil.copyfile(args.lite, exe)
    deps = list(lib.rglob("lib*.rlib"))
    serde, = [p for p in deps if p.name.startswith("libserde_json-")]
    env = dict(os.environ, CARGO_BIN_EXE_lite=str(exe), CARGO_MANIFEST_DIR=str(frozen),
               TMP=str(out), TEMP=str(out))
    cmd = ["rustc", "--test", "--edition=2024", "-C", "target-feature=+crt-static",
           "--extern", f"lite={lib/'liblite.rlib'}", "--extern", f"serde_json={serde}"]
    for parent in sorted({p.parent for p in deps}):
        cmd.extend(["-L", f"dependency={parent}"])
    summary = {"lite_sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
    failed = False
    for suite, selectors in (("fixes", []), ("v04_queries", ["protection::", "impact::"])):
        binary = out / (suite + ".exe")
        built = run(out, suite + "-build", [*cmd, frozen / "tests" / (suite + ".rs"), "-o", binary], env)
        if built.returncode:
            raise RuntimeError(built.stderr.decode(errors="replace")[:1400])
        client = run(out, suite, [binary, "--include-ignored", "--test-threads=1", *selectors], env)
        rows = [s for s in client.stdout.decode(errors="replace").splitlines()
                if s.startswith("test ") and " ... " in s]
        missing = [s for s in rows if not s.endswith(" ... ok")]
        summary[suite] = {"status": client.returncode, "tests": rows}
        print(suite, len(rows), "cases,", len(missing), "failed", flush=True)
        for row in missing:
            print(row)
        failed |= bool(client.returncode or missing or not rows)
        (out / "results.json").write_text(json.dumps(summary, indent=2), encoding="utf8")
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
