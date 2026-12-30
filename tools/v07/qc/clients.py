"""Build unmodified 5593cf4 Rust clients and retain every panic and reproduction."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[3]
SUITES = ["cli", "v02", "v03", "v04_language", "v04_project", "v05_cli", "fixes"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--frozen", type=Path, required=True)
    parser.add_argument("--lib", type=Path, required=True)
    parser.add_argument("--suites", nargs="+", choices=SUITES, default=SUITES)
    parser.add_argument("--filter", nargs="*", default=[])
    args = parser.parse_args()
    base = ROOT / "target/v07/QC/clients"
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="run-", dir=base))
    print(out, flush=True)
    # v05_cli creates cases under CARGO_MANIFEST_DIR/target/v05/cli.
    # Every client gets a fresh manifest even when the supplied tree is shared.
    frozen = out / "suite"
    shutil.copytree(args.frozen.resolve(strict=True), frozen,
                    ignore=shutil.ignore_patterns("target", ".git", ".lite"))
    version = tomllib.loads((frozen / "Cargo.toml").read_text(encoding="utf8"))["package"]["version"]
    lib = args.lib.resolve(strict=True)
    local = out / "lite.exe"
    shutil.copyfile(args.exe, local)
    env = dict(os.environ, CARGO_BIN_EXE_lite=str(local), CARGO_MANIFEST_DIR=str(frozen),
               CARGO_PKG_VERSION=version, TEMP=str(out), TMP=str(out))
    deps = list(lib.rglob("lib*.rlib"))
    serde, = [p for p in deps if p.name.startswith("libserde_json-")]
    msvc, = [p for p in deps if p.name.startswith("libfind_msvc_tools-")]
    common = ["rustc", "--test", "--edition=2024", "-C", "target-feature=+crt-static",
              "--extern", "lite=" + str(lib / "liblite.rlib"), "--extern", "serde_json=" + str(serde)]
    common.extend(["--extern", "find_msvc_tools=" + str(msvc)])
    for path in sorted({p.parent for p in deps}):
        common.extend(["-L", "dependency=" + str(path)])
    summary = {}
    for suite in args.suites:
        binary = out / (suite + ".exe")
        compile_cmd = [*common, frozen / "tests" / (suite + ".rs"), "-o", binary]
        test_cmd = [binary, "--test-threads=1", "--skip", "native::", *args.filter]
        for tag, cmd in [("compile", compile_cmd), ("run", test_cmd)]:
            stem = out / f"{suite}-{tag}"
            stem.with_suffix(".argv").write_text(json.dumps(list(map(str, cmd))), encoding="utf8")
            result = subprocess.run(cmd, env=env, cwd=out, capture_output=True, timeout=240)
            stem.with_suffix(".stdout").write_bytes(result.stdout)
            stem.with_suffix(".stderr").write_bytes(result.stderr)
            if tag == "compile" and result.returncode:
                raise RuntimeError(result.stderr.decode(errors="replace")[:1000])
        lines = result.stdout.decode(errors="replace").splitlines()
        failed = [line for line in lines if line.startswith("test ") and " ... FAILED" in line]
        passed = sum(line.endswith(" ... ok") for line in lines)
        summary[suite] = dict(status=result.returncode, passed=passed, failures=failed)
        print(suite, passed, len(failed), flush=True)
        (out / "summary.json").write_text(json.dumps(dict(version=version, tests=summary), indent=2))
    return int(any(v["status"] for v in summary.values()))


if __name__ == "__main__":
    raise SystemExit(main())
