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
VERSION = "0.3.0"
PACKAGE = DIST / f"lite-{VERSION}-windows-x64.zip"
SAMPLES = DIST / f"lite-samples-{VERSION}-windows-x64.zip"
CASES = {
    "add": (42, ""),
    "player": (0, "阿青 100 -> 90\n"),
    "builder": (0, "LiteLang\n"),
    "cycle": (0, ""),
    "lexer": (0, '{"kind":"Eof","start":0,"end":0}\n'),
    "parser": (0, ""),
}


def run(*args, cwd=ROOT, code=0, env=None, data=b"", timeout=180):
    p = subprocess.run(args, cwd=cwd, env=env, input=data, capture_output=True, timeout=timeout)
    if p.returncode != code:
        raise RuntimeError(f"{args} exited {p.returncode}, expected {code}\n{p.stdout[-4000:]!r}\n{p.stderr[-4000:]!r}")
    return p


def clean_build(folder):
    # No .git, target, generated IR, C objects or stale executable. The locked
    # Cargo registry and pinned LLVM wheel are external build prerequisites.
    for name in ("src", "std", "selfhost", "examples", ".cargo", "runtime"):
        shutil.copytree(ROOT / name, folder / name, ignore=shutil.ignore_patterns(
            ".lite", "*.exe", "*.obj", "*.pdb", "*.ll", "*.map"))
    (folder / "tools").mkdir()
    for name in ("Cargo.toml", "Cargo.lock", "tools/llvm.py"):
        shutil.copyfile(ROOT / name, folder / name)
    env = {**os.environ, "CARGO_TARGET_DIR": str(folder / "target")}
    start = time.perf_counter_ns()
    run("cargo", "build", "--locked", "--offline", "--release", "--bins", cwd=folder, env=env)
    seconds = round((time.perf_counter_ns() - start) / 1e9, 3)
    return folder / "target/release", seconds


def package(compiler):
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
        for folder in ("examples", "std", "selfhost"):
            for src in sorted((ROOT / folder).glob("*.lite")):
                if src.is_file():
                    z.write(src, src.relative_to(ROOT))
        for doc in sorted((ROOT / "docs").rglob("*.md")):
            z.write(doc, doc.relative_to(ROOT))
        for samples in sorted((ROOT / "docs/experiments").glob("*.json")):
            z.write(samples, samples.relative_to(ROOT))
        for name in ("ast.lite", "main.lite", "sum.lite"):
            z.write(ROOT / "tests/v03" / name, "examples/tree/" + name)
        z.write(ROOT / "tests/v03_protocol/nodes.txt", "tests/v03_protocol/nodes.txt")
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
    if name == "parser":
        assert [json.loads(s) for s in p.stdout.splitlines()] == [
            dict(event="Node", kind="File", role="root", start=0, end=0, children=0),
            dict(event="Summary", version=1, status="ok", bytes=0, nodes=1, errors=0, truncated=False)]
    else:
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
    io = name in ("player", "builder", "lexer", "parser")
    lists = name == "parser"
    mapping = (build_dir / "program.map").read_bytes().lower()
    ir = (build_dir / "program.ll").read_bytes()
    assert (b"gc.obj" in mapping) == (b"lite_gc_" in mapping) == gc
    assert (b"@lite_gc_" in ir) == (b"%Root" in ir) == gc
    assert (b"io.obj" in mapping.split()) == (b"lite_io_end" in mapping) == io
    assert (b"@lite_io_" in ir) == io
    assert (build_dir / "io.obj").is_file() == io
    assert (build_dir / "gc.obj").is_file() == gc
    assert (build_dir / "list.obj").is_file() == (b"list.obj" in mapping.split()) == lists
    assert (b"@lite_list_" in ir) == lists
    assert b"@lite_report" not in ir and b"lite_gc_probe" not in mapping
    if not gc:
        # Relink only the actual dependencies, with no GC object available.
        only_core = build_dir.parent / (name + "-relink")
        only_core.mkdir()
        objects = ["program.obj", "core.obj"] + (["io.obj"] if io else []) + (["list.obj"] if lists else [])
        for file in objects:
            shutil.copyfile(build_dir / file, only_core / file)
        run("link.exe", "/nologo", "/out:again.exe", "/map:again.map", "/subsystem:console", "/stack:67108864",
            *objects, cwd=only_core)
        assert b"lite_gc_" not in (only_core / "again.map").read_bytes().lower()
        if name == "unused":
            assert not run(only_core / "again.exe", cwd=only_core).stdout
        else:
            launch(only_core / "again.exe", name)
    return [s.decode() for s in deps]


def verify(work, clean):
    with zipfile.ZipFile(PACKAGE) as archive:
        assert archive.testzip() is None
        archive.extractall(work)
        package_bytes = sum(info.file_size for info in archive.infolist())
    compiler = work / "lite.exe"
    src = work / "examples"
    env = {**os.environ, "LITE_PYTHON": sys.executable}
    env.pop("LITE_LLC", None)
    # The compiler must work without the source tree on PATH or an adjacent
    # std/ directory. Only the embedded standard modules are trusted.
    env["PATH"] = os.pathsep.join(p for p in env["PATH"].split(os.pathsep)
                                  if str(ROOT).lower() not in p.lower())
    alone = work / "compiler-only"
    alone.mkdir()
    isolated = alone / "lite.exe"
    shutil.copyfile(compiler, isolated)
    disabled = {**env, "LITE_PYTHON": str(alone / "missing.exe"), "LITE_LLC": str(alone / "missing.exe")}
    for module in ("std.io", "std.ascii", "std.identity"):
        api = json.loads(run(isolated, "api", module, "--json", cwd=alone, env=disabled).stdout)
        assert api["stdlib_version"] == VERSION and not api["requires_gc"]
    run(isolated, "api", work / "selfhost/ast.lite", "--json", cwd=alone, env=disabled)
    run(isolated, "check", work / "selfhost/parser.lite", "--no-gc", cwd=alone, env=disabled)
    run(compiler, "build", "main.lite", "--no-gc", cwd=src / "tree", env=env)
    assert run(src / "tree/main.exe", cwd=src / "tree").stdout == b"42\n"
    missing = b"int Main(){return 1\n}"
    (alone / "preview.lite").write_bytes(missing)
    preview = json.loads(run(isolated, "fix", "preview.lite", "--json", code=1, cwd=alone, env=disabled).stdout)
    assert not preview["applied"] and (alone / "preview.lite").read_bytes() == missing
    (alone / "bad.lite").write_text("import missing; int Main(){return 0;}", encoding="utf8")
    bad = run(isolated, "build", "bad.lite", "--json", code=1, cwd=alone, env=disabled)
    assert json.loads(bad.stdout)["diagnostics"][0]["code"] == "E0601"
    assert not (alone / ".lite").exists()
    run(isolated, "build", src / "add.lite", code=2, cwd=alone, env=disabled)
    for name in CASES:
        base = "selfhost" if name in ("lexer", "parser") else "examples"
        flags = [] if name == "cycle" else ["--no-gc"]
        run(compiler, "build", f"{base}/{name}.lite", *flags, cwd=clean, env=env)
        launch(clean / base / (name + ".exe"), name)

    def build(name, *flags, fail=False):
        folder = work / "selfhost" if name in ("lexer", "parser") else src
        p = run(compiler, "build", name + ".lite", "--json", *flags,
                cwd=folder, env=env, code=1 if fail else 0)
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
            folder = work / "selfhost" if name in ("lexer", "parser") else src
            exe = folder / (name + ".exe")
            build_dir = folder / ".lite" / name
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
                "alloc_calls": int(counts[1]), "probes": probes, "exit": CASES[name][0],
                "objects": sorted(p.name for p in build_dir.glob("*.obj")),
                "instances": len(json.loads((build_dir / "instances.json").read_bytes())),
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
    with zipfile.ZipFile(SAMPLES) as archive:
        assert archive.testzip() is None
        for name in CASES:
            output = work / "standalone" / name
            archive.extract(name + ".exe", output)
            launch(output / (name + ".exe"), name)
    reference = clean / "target/release/lexer-reference.exe"
    parser_ref = clean / "target/release/parser-reference.exe"
    parser = work / "standalone/parser/parser.exe"
    lexer = work / "standalone/lexer/lexer.exe"
    # Run before either test-only reference is put on a command line.
    for module in sorted((work / "selfhost").glob("*.lite")):
        if not module.is_file():
            continue
        data = module.read_bytes()
        for tool in [lexer, parser]:
            stdout = run(tool, cwd=tool.parent, data=data).stdout
            assert stdout == run(clean / "selfhost" / tool.name, cwd=clean, data=data).stdout
            assert stdout == run(work / f"selfhost/.lite/{tool.stem}-relink/again.exe", cwd=work, data=data).stdout
    identity = work / "identity"
    identity.mkdir()
    for folder in (work / "selfhost", ROOT / "tests/identity"):
        for module in folder.glob("*.lite"):
            if module.is_file():
                shutil.copyfile(module, identity / module.name)
    result["identity"] = {}
    for name, expected in (("mixed", "E0104"), ("forged", "E0604")):
        failed = run(compiler, "check", name + ".lite", "--no-gc", "--json", cwd=identity, code=1, env=env)
        assert expected in {d["code"] for d in json.loads(failed.stdout)["diagnostics"]}
        result["identity"][name] = expected
    for name, text in (("identity","A14 storage"), ("reparse","A14 parse")):
        run(compiler, "build", name+".lite", "--no-gc", "--test-runtime", cwd=identity, env=env)
        p = run(identity / (name + ".exe"), cwd=identity)
        assert p.stdout == (text + "\n").encode() and p.stderr.strip().endswith(b"live=0"), p
        result["identity"][name] = p.stderr.decode().strip()
    for script, report, extra in (
        ("conformance", "conformance", ["--reference", reference, "--lexer", lexer, "--stress"]),
        ("ai_cases", "ai", ["--reference", reference]),
        ("parser_conformance", "parser-conformance", ["--reference", parser_ref, "--parser", parser]),
        ("ai_v03", "ai-v03", []),
        ("ast_replay", "ast-replay", ["--reference", parser_ref]),
        ("cost_v03", "cost", []),
        ("parse_bench", "parse", ["--folder", work / "selfhost"]),
        ("scan_bench", "scan", ["--folder", work / "selfhost"]),
    ):
        path = DIST / (report + ".json")
        print(f"Running {script} ...", flush=True)
        driver = [] if script == "parser_conformance" else ["--lite", compiler]
        run(sys.executable, "-I", ROOT / f"tools/{script}.py", *driver, "--out", path,
            *extra, env=env, cwd=work, timeout=600)
        obj = json.loads(path.read_text(encoding="utf8"))
        if report == "parser-conformance":
            assert obj["complete"] and obj["ok"]
            obj = {"total":obj["total"], "passed":obj["passed"], "first_failure":obj.get("first_failure"),
                   "seed":obj["seed"], "cases":{c["name"]:c["parser"].get("summary", c["parser"]["exit"])
                                               for c in obj["cases"]}}
        if report == "conformance":
            dual = [c for c in obj["cases"] if "reference" in c]
            obj = {"total": obj["total"], "failed": obj["failed"], "first_failure": obj["first_failure"],
                   "generated": sum(c["name"].startswith("generated-") for c in dual),
                   "independent_oracles": sum(c["independent_oracle"] for c in dual),
                   "events_per_lexer": sum(c["lexer"]["events"] for c in dual),
                   "pairs": len(dual), "cases": {c["name"]: {"exit": c["expected_exit"], "events": c["lexer"]["events"]}
                                              for c in dual if not c["name"].startswith("generated-")}}
        result[report] = obj
    return result


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("release verification requires Python assertions")
    DIST.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="release 副本 ") as directory:
        clean = Path(directory) / "clean"
        binaries, seconds = clean_build(clean)
        package(binaries / "lite.exe")
        report = verify(Path(directory) / "unpacked", clean)
        report["clean_cargo_build_seconds"] = seconds
        report["command"] = "tools/verify.ps1 -Release"
    (DIST / "baseline.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    for name, p in report["programs"].items():
        print(name, p["exe_bytes"], "bytes", p["build"]["median_ms"], "ms build",
              p["run"]["median_ms"], "ms run", p["probes"])
