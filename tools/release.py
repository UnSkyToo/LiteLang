"""Package an offline compiler, rebuild from its ZIP and measure native programs."""

import json
import os
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import zipfile


ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
TARGET = ROOT / "target"
VERSION = "0.1.0"
PACKAGE = DIST / f"lite-{VERSION}-windows-x64.zip"
SAMPLES = DIST / f"lite-samples-{VERSION}-windows-x64.zip"
CASES = {
    "add": (42, ""),
    "player": (0, "阿青 100 -> 90\n"),
    "builder": (0, "LiteLang\n"),
    "cycle": (0, ""),
}


def run(*args, cwd=ROOT, code=0, env=None):
    p = subprocess.run(args, cwd=cwd, env=env, capture_output=True)
    if p.returncode != code:
        raise RuntimeError(f"{args} exited {p.returncode}, expected {code}\n{p.stdout!r}\n{p.stderr!r}")
    return p


def package():
    compiler = TARGET / "release/lite.exe"
    assert run(compiler, "--version").stdout.decode().strip() == f"lite {VERSION}"
    metadata = json.loads(run("cargo", "metadata", "--locked", "--offline", "--format-version", "1",
                              "--filter-platform", "x86_64-pc-windows-msvc").stdout)
    rust_docs = Path(run("rustc", "--print", "sysroot").stdout.decode().strip()) / "share/doc/rust"
    llvm = TARGET / "llvm"
    assert (llvm / "llvmlite/binding/llvmlite.dll").is_file(), "run tools/setup-llvm.ps1 first"
    with zipfile.ZipFile(PACKAGE, "w", zipfile.ZIP_DEFLATED) as z:
        z.write(compiler, "lite.exe")
        usage = (ROOT / "tools/USAGE.md").read_text(encoding="utf-8")
        z.writestr("README.md", usage.replace("../docs/", "docs/"))
        for name in CASES:
            z.write(ROOT / f"examples/{name}.lite", f"examples/{name}.lite")
        for doc in sorted((ROOT / "docs").rglob("*.md")):
            z.write(doc, doc.relative_to(ROOT))
        samples = Path("docs/experiments/v0.1.0-samples.json")
        z.write(ROOT / samples, samples)
        z.write(ROOT / "AGENTS.md", "AGENTS.md")
        for pkg in metadata["packages"]:
            if pkg["source"] is not None:
                path = Path(pkg["manifest_path"]).parent / "LICENSE-MIT"
                z.write(path, f"licenses/{pkg['name']}-{pkg['version']}.txt")
        for file in [rust_docs / "COPYRIGHT-library.html", *sorted((rust_docs / "licenses").glob("*.txt"))]:
            z.write(file, f"licenses/rust/{file.name}")
        for folder in ("llvmlite", "llvmlite.libs", "llvmlite-0.46.0.dist-info"):
            for file in sorted((llvm / folder).rglob("*")):
                rel = file.relative_to(llvm)
                if file.is_file() and not {"tests", "__pycache__"}.intersection(rel.parts):
                    z.write(file, Path("llvm") / rel)


def launch(exe, name, probe=False):
    code, expected = CASES[name]
    p = run(exe, cwd=exe.parent, code=code)
    assert p.stdout == expected.encode(), (name, p.stdout)
    if not probe:
        assert not p.stderr, p.stderr
    return p.stderr.decode().splitlines()


def measure(fn, times):
    samples = []
    for _ in range(times):
        start = time.perf_counter_ns()
        fn()
        samples.append(round((time.perf_counter_ns() - start) / 1e6, 3))
    return {"median_ms": statistics.median(samples), "samples_ms": samples}


def inspect(exe, build_dir, name):
    headers = run("dumpbin.exe", "/headers", exe).stdout
    assert b"8664 machine" in headers
    imports = run("dumpbin.exe", "/dependents", exe).stdout
    deps = re.findall(rb"(?im)^\s*([\w.-]+\.dll)\s*$", imports)
    assert [s.upper() for s in deps] == [b"KERNEL32.DLL"], imports
    gc = name == "cycle"
    mapping = (build_dir / "program.map").read_bytes().lower()
    ir = (build_dir / "program.ll").read_bytes()
    assert (b"gc.obj" in mapping) == (b"lite_gc_" in mapping) == gc
    assert (b"@lite_gc_" in ir) == (b"%Root" in ir) == gc
    assert b"@lite_report" not in ir and b"lite_gc_probe" not in mapping
    if not gc:
        # Only these two objects enter the empty directory. No GC object,
        # embedded compiler source or runtime library is available there.
        only_core = build_dir.parent / (name + "-relink")
        only_core.mkdir()
        for file in ("program.obj", "core.obj"):
            shutil.copyfile(build_dir / file, only_core / file)
        run("link.exe", "/nologo", "/out:again.exe", "/map:again.map", "/subsystem:console",
            "program.obj", "core.obj", cwd=only_core)
        assert b"lite_gc_" not in (only_core / "again.map").read_bytes().lower()
        if name == "unused":
            assert not run(only_core / "again.exe", cwd=only_core).stdout
        else:
            launch(only_core / "again.exe", name)
    return [s.decode() for s in deps]


def verify(work):
    with zipfile.ZipFile(PACKAGE) as archive:
        archive.extractall(work)
        package_bytes = sum(info.file_size for info in archive.infolist())
    compiler = work / "lite.exe"
    src = work / "examples"
    env = {**os.environ, "LITE_PYTHON": sys.executable}
    env.pop("LITE_LLC", None)

    def build(name, *flags, fail=False):
        p = run(compiler, "build", name + ".lite", "--json", *flags,
                cwd=src, env=env, code=1 if fail else 0)
        status = json.loads(p.stdout)
        if fail:
            assert status["diagnostics"][0]["code"] == "E0501"
        else:
            assert status["ok"] and status["requires_gc"] == (name == "cycle")
        return status

    result = {
        "system": platform.platform(), "cpu": platform.processor(),
        "rust": run("rustc", "--version").stdout.decode().strip(),
        "cargo": run("cargo", "--version").stdout.decode().strip(),
        "python": platform.python_version(), "llvm": "20.1.8 (llvmlite 0.46.0)",
        "msvc": re.search(rb"\d+\.\d+\.\d+(?:\.\d+)?", run("cl.exe", "/?").stderr)[0].decode(),
        "sdk": os.getenv("WindowsSDKVersion", "").rstrip("\\"), "compiler_bytes": compiler.stat().st_size,
        "package_bytes": package_bytes, "package_zip_bytes": PACKAGE.stat().st_size,
        "programs": {},
    }
    with zipfile.ZipFile(SAMPLES, "w", zipfile.ZIP_DEFLATED) as archive:
        for name in CASES:
            exe = src / (name + ".exe")
            build_dir = src / ".lite" / name
            flags = [] if name == "cycle" else ["--no-gc"]
            build(name, *flags, "--test-runtime")
            probes = launch(exe, name, probe=True)
            counts = re.fullmatch(r"lite:alloc calls=(\d+) live=0", probes[-1])
            assert counts, probes
            if name == "cycle":
                assert probes[:-1] == ["lite:gc live=2", "lite:gc live=0"]
            else:
                assert len(probes) == 1
            # One warm-up build/run before each series. Timings include
            # process startup and output capture; probes are always disabled.
            build(name)
            launch(exe, name)
            builds = measure(lambda: build(name, *flags), 5)
            imports = inspect(exe, build_dir, name)
            launch(exe, name)
            launches = measure(lambda: launch(exe, name), 21)
            result["programs"][name] = {
                "build": builds, "run": launches, "exe_bytes": exe.stat().st_size,
                "imports": imports, "extra_deployment_bytes": 0,
                "alloc_calls": int(counts[1]), "probes": probes,
            }
            archive.write(exe, exe.name)

    cycle = (src / "cycle.lite").read_text(encoding="utf-8")
    source = src / "dependency.lite"
    source.write_text(cycle.replace("    MakeCycle();", ""), encoding="utf-8")
    build("dependency", "--no-gc")
    plain = src / ".lite/dependency"
    assert b"MakeCycle" not in (plain / "program.ll").read_bytes()
    inspect(src / "dependency.exe", plain, "unused")
    indirect = cycle.replace("int Main()", "void Via() { MakeCycle(); }\nint Main()")
    source.write_text(indirect.replace("    MakeCycle();", "    Via();"), encoding="utf-8")
    failure = build("dependency", "--no-gc", fail=True)
    assert "Main → Via → MakeCycle → shared Node" in failure["diagnostics"][0]["message"]
    result["strict_path"] = failure["diagnostics"][0]["message"]
    result["samples_zip_bytes"] = SAMPLES.stat().st_size
    output = work / "standalone"
    with zipfile.ZipFile(SAMPLES) as archive:
        archive.extractall(output)
    for name in CASES:
        launch(output / (name + ".exe"), name)
    return result


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("release verification requires Python assertions")
    DIST.mkdir(exist_ok=True)
    package()
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="release 副本 ") as directory:
        report = verify(Path(directory))
    (DIST / "baseline.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    for name, p in report["programs"].items():
        print(name, p["exe_bytes"], "bytes", p["build"]["median_ms"], "ms build",
              p["run"]["median_ms"], "ms run", p["probes"])
