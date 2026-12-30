"""Compile the original Rust clients, substituting only the executable binding."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import time
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[3]
DEFAULT = ["cli", "native", "native_v05", "fixes"]


def command(folder, label, args, env, wd):
    argv = list(map(str, args))
    (folder / (label + ".argv")).write_text(json.dumps(argv), encoding="utf-8")
    p = subprocess.run(argv, cwd=wd, env=env, capture_output=True, timeout=1200)
    (folder / (label + ".stdout")).write_bytes(p.stdout)
    (folder / (label + ".stderr")).write_bytes(p.stderr)
    (folder / (label + ".exit")).write_text(str(p.returncode))
    return p


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--archive", type=Path, default=ROOT / "target/v07/G/baseline/0001/5593cf4.zip")
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    parser.add_argument("--groups", nargs="+", default=DEFAULT, choices=DEFAULT + ["v02", "v03", "v05_cli"])
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("invalid run")
    folder = ROOT / "target/v07/D/clients" / opt.run
    folder.mkdir(parents=True)
    source = folder / "frozen"
    with ZipFile(opt.archive) as z:
        for info in z.infolist():
            assert (source / info.filename).resolve().is_relative_to(source.resolve())
        z.extractall(source)
    local = folder / "lite.exe"
    shutil.copyfile(opt.lite, local)
    shutil.copyfile(opt.lite.with_name("native.exe"), folder / "native.exe")
    (folder / "compiler.sha256").write_text(hashlib.sha256(local.read_bytes()).hexdigest())
    msvc = Path(opt.lib.split(";")[0]).parents[1] / "bin/Hostx64/x64/link.exe"
    env = dict(os.environ, CARGO_BUILD_JOBS="2", LIB=opt.lib, LITE_LINK=str(msvc.resolve(strict=True)),
               LITE_TOOLCHAIN=str(opt.toolchain.resolve(strict=True)))
    lib = folder.parent / "001/cargo/debug"
    if not (lib / "liblite.rlib").exists():
        lib = folder / "cargo/debug"
        cmd = ["cargo", "build", "--locked", "--offline", "--lib", "--target-dir", lib.parent]
        assert not command(folder, "lib", cmd, env, source).returncode
    env.update(CARGO_BIN_EXE_lite=str(local), CARGO_MANIFEST_DIR=str(source), CARGO_PKG_VERSION="0.6.0")
    deps = list(lib.rglob("lib*.rlib"))
    serde, = (f for f in deps if f.name.startswith("libserde_json-"))
    msvc_tools, = (f for f in deps if f.name.startswith("libfind_msvc_tools-"))
    common = ["rustc", "--test", "--edition=2024", "-C", "target-feature=+crt-static",
              "--extern", "lite=" + str(lib / "liblite.rlib"), "--extern", "serde_json=" + str(serde),
              "--extern", "find_msvc_tools=" + str(msvc_tools)]
    for parent in sorted({f.parent for f in deps}):
        common += ["-L", "dependency=" + str(parent)]
    failed = []
    for group in opt.groups:
        exe = folder / (group + ".exe")
        rc = command(folder, group + "-compile", [*common, source / f"tests/{group}.rs", "-o", exe], env, source)
        if rc.returncode:
            print(group, "compile failed", rc.stderr.decode(errors="replace")[:500], flush=True)
            failed.append(group)
            continue
        p = command(folder, group, [exe, "--test-threads=2", "--include-ignored"], env, source)
        lines = p.stdout.decode(errors="replace").splitlines()
        print(group, [s for s in lines if s.startswith("test result") or s.endswith("... FAILED")], flush=True)
        if p.returncode:
            failed.append(group)
    if failed:
        raise SystemExit("failed: " + ", ".join(failed))


if __name__ == "__main__":
    main()
