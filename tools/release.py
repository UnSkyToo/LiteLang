"""Package an offline compiler, rebuild from its ZIP and measure native programs."""

import argparse
import json
import os
from pathlib import Path
import platform
import re
import runpy
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import tomllib
import traceback
import zipfile

# -I deliberately excludes this script's directory from sys.path.
TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))
import check_delivery as delivery
from check_delivery import DIST, DRIVERS, ROOT, VERSION, describe, digest

TARGET = ROOT / "target"
WORK = TARGET / "v05/release"
CASES = {
    "add": (42, ""),
    "player": (0, "阿青 100 -> 90\n"),
    "builder": (0, "LiteLang\n"),
    "cycle": (0, ""),
    "lexer": (0, '{"kind":"Eof","start":0,"end":0}\n'),
    "parser": (0, ""),
    "resolver": (0, ""),
    "checker": (0, ""),
}
sizes = runpy.run_path(str(TOOLS / "cost_v03.py"))["sizes"]


def run(*args, cwd=ROOT, code=0, env=None, data=b"", timeout=180):
    p = subprocess.run(args, cwd=cwd, env=env, input=data, capture_output=True, timeout=timeout)
    if p.returncode != code:
        raise RuntimeError(f"{args} exited {p.returncode}, expected {code}\n{p.stdout[-4000:]!r}\n{p.stderr[-4000:]!r}")
    return p


def clean_build(folder, files):
    # Copy only repository inputs, including untracked candidate sources.
    # Cargo and its locked registry cache are external prerequisites.
    for name in sorted(files):
        if name.startswith(("src/", "std/", "selfhost/", "examples/", ".cargo/", "runtime/")) or (
                name in ("Cargo.toml", "Cargo.lock", "tools/llvm.py")):
            (folder / name).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(ROOT / name, folder / name)
    env = {**os.environ, "CARGO_TARGET_DIR": str(folder / "target"), "CARGO_BUILD_JOBS": "2",
           "RUST_TEST_THREADS": "2", "CARGO_NET_OFFLINE": "true"}
    start = time.perf_counter_ns()
    run("cargo", "build", "--locked", "--offline", "--release", "--bins", cwd=folder, env=env, timeout=1800)
    seconds = round((time.perf_counter_ns() - start) / 1e9, 3)
    binaries = folder / "target/release"
    for name in ("lite", *(t + "-reference" for t in DRIVERS)):
        assert (binaries / (name + ".exe")).is_file(), name
    return binaries, seconds


def package(compiler, archive, files):
    assert run(compiler, "--version").stdout.decode().strip() == f"lite {VERSION}"
    metadata = json.loads(run("cargo", "metadata", "--locked", "--offline", "--format-version", "1",
                              "--filter-platform", "x86_64-pc-windows-msvc").stdout)
    rust_docs = Path(run("rustc", "--print", "sysroot").stdout.decode().strip()) / "share/doc/rust"
    llvm = TARGET / "llvm"
    assert (llvm / "llvmlite/binding/llvmlite.dll").is_file(), "run tools/setup-llvm.ps1 first"
    with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as z:
        z.write(compiler, "lite.exe")
        z.writestr("README.md", delivery.usage())
        for name, source in sorted(delivery.kit_sources(files).items()):
            z.write(ROOT / source, name)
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
                    z.write(file, (Path("llvm") / rel).as_posix())
    # ZipInfo.from_file normalizes orig_filename using the host path
    # separator. Reopen the finished directory to hash exactly the member
    # names and bytes an offline reader sees, including on Windows.
    with zipfile.ZipFile(archive, "a", zipfile.ZIP_DEFLATED) as z:
        z.writestr("SHA256SUMS", delivery.checksum_list(z))


def detached_environment():
    # These programs only need Windows and their explicit input files.
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
    env["PATH"] = str(Path(env["SystemRoot"]) / "System32")
    return env


def check_summary(summary, targets):
    assert summary["event"] == "Summary" and summary["phase"] == "check" and summary["version"] == 1
    assert summary["targets"] == sorted(targets) and summary["status"] == "ok", summary
    assert summary["errors"] == summary["blocked"] == 0 and summary["truncated"] is False, summary
    assert summary["files"] > 0 and all(summary["counts"][kind] > 0 for kind in (
        "Declaration", "Body", "Expression", "Instance", "Effects")), summary


def launch(exe, name, probe=False, env=None):
    code, expected = CASES[name]
    if name in ("resolver", "checker"):
        source = exe.parent / "simple.lite"
        if not source.exists():
            source.write_bytes(b"int Main() { let x = 42; return x; }")
        p = run(exe, source, cwd=exe.parent, env=env)
        records = [json.loads(line) for line in p.stdout.splitlines()]
        assert records[-1]["event"] == "Summary" and records[-1]["status"] == "ok"
        if name == "resolver":
            assert any(e.get("role") == "read" and e["start"] == 32 and e["definition"]["start"] == 17
                       for e in records)
        else:
            check_summary(records[-1], ["simple"])
            assert any(e["event"] == "Expression" and e["start"] == 32 and e["type"] == "int"
                       for e in records)
    else:
        p = run(exe, cwd=exe.parent, code=code, env=env)
        if name == "parser":
            assert [json.loads(s) for s in p.stdout.splitlines()] == [
                dict(event="Node", kind="File", role="root", start=0, end=0, children=0),
                dict(event="Summary", version=3, status="ok", bytes=0, nodes=1, errors=0, truncated=False)]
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
    io = name in ("player", "builder", *DRIVERS)
    lists = name in ("parser", "resolver", "checker")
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
    for obj in ("fs.obj","args.obj","table.obj"):
        assert (build_dir / obj).is_file() == (obj.encode() in mapping.split()) == (name in ("resolver", "checker"))
    assert b"@lite_report" not in ir and b"lite_gc_probe" not in mapping
    if not gc:
        # Relink only the actual dependencies, with no GC object available.
        only_core = build_dir.parent / (name + "-relink")
        only_core.mkdir()
        objects = ["program.obj", "core.obj"] + (["io.obj"] if io else []) + (["list.obj"] if lists else [])
        if name in ("resolver", "checker"):
            objects.extend(["fs.obj","args.obj","table.obj"])
        assert sorted(objects) == sorted(f.name for f in build_dir.glob("*.obj")), name
        for file in objects:
            shutil.copyfile(build_dir / file, only_core / file)
        run("link.exe", "/nologo", "/out:again.exe", "/map:again.map", "/subsystem:console", "/stack:67108864",
            *objects, cwd=only_core)
        assert b"lite_gc_" not in (only_core / "again.map").read_bytes().lower()
        if name == "unused":
            assert not run(only_core / "again.exe", cwd=only_core).stdout
        else:
            launch(only_core / "again.exe", name, env=detached_environment())
    return [s.decode() for s in deps]


def migration_checks(compiler, work, isolated, disabled, env):
    controls = work / "tests/fixtures/v04/controls"
    changes = {}
    for name, old_code in (("concrete", "E1001"), ("interface", "E0005"), ("two-phase", "E0204"),
                           ("sample", "E0005"), ("interface-method", "E0005")):
        path = controls / (name + ".lite")
        # File-mode entry names must be valid module names even for the hyphenated controls.
        folder = work / "migration" / name
        folder.mkdir(parents=True)
        shutil.copyfile(path, folder / "main.lite")
        code = int(name == "interface-method")
        p = run(isolated, "check", "main.lite", "--json", "--no-gc", cwd=folder, env=disabled, code=code)
        status = json.loads(p.stdout)
        assert status["version"] == 1 and status["ok"] == (code == 0), status
        errors = [d["code"] for d in status["diagnostics"]]
        if code:
            # v3 preserves the signature so the checker can diagnose the
            # prohibited method parameter at Run, without losing interface I.
            assert errors == ["E1001"], status
            start = path.read_bytes().index(b"Run")
            assert status["diagnostics"][0]["primary"] == {
                "file": "main.lite", "start": start, "end": start + 3}, status
        else:
            assert not errors, status
        changes[name] = dict(input=describe(path.read_bytes()), v04=old_code, exit=p.returncode, errors=errors)
        if name == "two-phase":
            run(compiler, "build", "main.lite", "--no-gc", cwd=folder, env=env)
            p = run(folder / "main.exe", cwd=folder, code=42, env=detached_environment())
            assert not p.stdout and not p.stderr
            changes[name]["native_exit"] = p.returncode
    assert (work / "examples/batch.lite").read_bytes() == (controls / "sample.lite").read_bytes()
    for verb, entry, options in (
        ("explain", "E1002", []),
        ("type", controls / "box.lite", ["--span", "148..157", "--why"]),
        ("ownership", work / "examples/batch.lite", ["--offset", "615"]),
    ):
        p = run(isolated, verb, entry, *options, "--json", cwd=isolated.parent, env=disabled)
        obj = json.loads(p.stdout)
        assert obj["version"] == 2 and obj["command"] == verb and obj["ok"] and obj["result"], obj
        if verb == "explain":
            assert obj["result"]["code"] == "E1002" and obj["result"]["rule"], obj
        elif verb == "type":
            facts = obj["result"]
            assert facts["actual"]["type"] == "byte" and facts["expected"]["type"] == "int", obj
            assert facts["conversion"]["kind"] == "numeric_widening", obj
        else:
            actions = [e["action"] for e in obj["result"]["accesses"]
                       if e["path"] == "total" and e["site"]["start"] == 615]
            assert actions.index("borrow_mut") < actions.index("release"), obj
        changes[verb] = describe(p.stdout)
    return changes


def documented_queries(isolated, examples, env):
    evidence = {}

    def query(verb, *args, code=0, budget=None):
        flags = ["--max-bytes", str(budget)] if budget else []
        p = run(isolated, verb, *args, *flags, "--json", cwd=examples, env=env, code=code)
        assert not p.stderr and p.stdout.endswith(b"\n") and (not budget or len(p.stdout) <= budget), verb
        obj = json.loads(p.stdout)
        evidence[verb] = dict(exit=p.returncode, **describe(p.stdout))
        if verb == "rename":
            assert obj["version"] == 1 and not obj["applied"]
            return obj["changeset"]
        assert obj["command"] == verb and obj["version"] == 2 and obj["ok"] == (code == 0), verb
        return obj

    before = (examples / "batch.lite").read_bytes()
    call = query("type", "batch.lite", "--span", "596..648", "--why", budget=4096)["result"]["call"]
    assert call["valid"] and call["member"] == "Batch<int>.ReportTo", call
    assert call["owner_type_arguments"] == ["int"] and call["method_type_arguments"] == ["Total"], call
    bad = query("check", "cycle.lite", "--no-gc", "--json-version", "2", code=1)
    assert bad["diagnostics"][0]["code"] == "E0501", bad
    args = ["cycle.lite", "--no-gc", "--diagnostic", bad["diagnostics"][0]["diagnostic_ref"]]
    for obj in (query("explain", *args, code=1), query("context", *args, "--intent", "fix", code=1, budget=8192)):
        assert obj["result"]["diagnostic"]["code"] == "E0501", obj
    plan = query("rename", "batch.lite", "--offset", "518", "--to", "minimum")
    assert len(plan["files"]) == 1 and plan["files"][0]["file"] == "batch.lite", plan
    assert sorted(e["start"] for e in plan["files"][0]["edits"]) == [518, 623, 642], plan
    patch = isolated.parent / "patch.json"
    patch.write_bytes(json.dumps(plan).encode())
    impact = query("impact", "batch.lite", "--patch", patch, "--json-version", "2")["result"]
    assert impact["before_ok"] and impact["after_ok"] and impact["behavior_verified"] is False, impact
    assert (examples / "batch.lite").read_bytes() == before
    return evidence


def prepare_harnesses(clean, stage):
    # Run A29 against the staged ZIPs, even when dist/ holds an older candidate.
    # Its ROOT comes from __file__. Copy its inputs and the historical drivers
    # next to the clean sources. Do not install any tools beside the samples.
    for folder in ("checker", "fixtures/v04", "cost", "ai_v04", "v04_perf", "v04_names",
                   "fixtures/v03"):
        shutil.copytree(ROOT / "tests" / folder, clean / "tests" / folder,
                        ignore=shutil.ignore_patterns(".lite", "__pycache__", "*.exe"))
    for name in ("history-0.4.0/resolve.json", "lite-0.4.0-windows-x64.zip",
                 "lite-samples-0.4.0-windows-x64.zip", delivery.KIT, delivery.SAMPLES):
        dest = clean / "dist" / name
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile((stage if name in (delivery.KIT, delivery.SAMPLES) else DIST) / name, dest)
    tools = {}
    for script in ("checker_bench", "parse_bench", "trials_v04", "cost_v03", "resolver_bench"):
        path = TOOLS / (script + ".py")
        code = path.read_bytes()
        if script in ("trials_v04", "cost_v03", "resolver_bench"):
            # The old harnesses pin the seed version, independently of the
            # corpus version. Retarget just their exact --version string in
            # the disposable copy, retaining the strict equality and all tests.
            pin = f"lite {VERSION}".encode()
            code = code.replace(b'"lite 0.4.0"', b'"' + pin + b'"')
            code = code.replace(b"expected lite 0.4.0,", b"expected " + pin + b",")
            assert pin in code and b"lite 0.4.0" not in code, path
        target = clean / "tools" / path.name
        target.write_bytes(code)
        if script != "parse_bench":
            tools[script] = target
    return tools


def verify(work, clean, stage):
    package_path, samples = stage / delivery.KIT, stage / delivery.SAMPLES
    with zipfile.ZipFile(package_path) as archive:
        assert archive.testzip() is None
        assert archive.read("SHA256SUMS") == delivery.checksum_list(archive)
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
    alone = work.parent / "compiler-only"
    alone.mkdir()
    isolated = alone / "lite.exe"
    shutil.copyfile(compiler, isolated)
    detached = detached_environment()
    disabled = {**detached, "LITE_PYTHON": str(alone / "missing.exe"), "LITE_LLC": str(alone / "missing.exe")}
    assert run(isolated, "--version", cwd=alone, env=disabled).stdout == f"lite {VERSION}\n".encode()
    for module in ("std.io", "std.ascii", "std.identity", "std.env", "std.fs", "std.path"):
        api = json.loads(run(isolated, "api", module, "--json", cwd=alone, env=disabled).stdout)
        assert api["stdlib_version"] == VERSION and not api["requires_gc"]
    manifest = work / "selfhost/lite.toml"
    assert tomllib.loads(manifest.read_text(encoding="utf-8-sig"))["targets"] == {
        name: "cmd." + name for name in DRIVERS}
    for verb in ("api", "check", "fix", "deps", "symbols"):
        p = run(isolated, verb, "--project", manifest, "--all-targets", "--json", "--no-gc", cwd=alone, env=disabled)
        if verb == "check":
            status = json.loads(p.stdout)
            assert status["version"] == 1 and status["ok"] and not status["truncated"], status
            assert sorted(t["target"] for t in status["targets"]) == sorted(DRIVERS), status
            assert all(t["ok"] and not t["requires_gc"] for t in status["targets"]), status
    for verb in ("definition", "references", "resolve", "implementations", "context", "impact", "rename"):
        symbol = "semantics.source.SourceProvider" if verb == "implementations" else "syntax.scanner.Next"
        options = {"context": ["--intent", "change-signature"], "rename": ["--to", "Advance"]}.get(verb, [])
        answer = json.loads(run(isolated, verb, "--project", manifest, "--all-targets",
                                "--symbol", symbol, *options, "--json", cwd=alone, env=disabled).stdout)
        assert answer["coverage"]["complete"] and answer["query"] == verb
        if verb == "rename":
            assert not answer["applied"] and len(answer["changeset"]["files"]) == 4
        if verb == "references":
            assert len(answer["references"]) == 3
        if verb == "implementations":
            assert len(answer["implementations"]) == 2
    migration = migration_checks(compiler, work, isolated, disabled, env)
    queries = documented_queries(isolated, src, disabled)
    for stem, expected in (("main", b"42\n"), ("sum", b"42 4\n")):
        run(compiler, "build", stem + ".lite", "--no-gc", cwd=src / "tree", env=env)
        p = run(src / "tree" / (stem + ".exe"), cwd=src / "tree", env=detached)
        assert p.stdout == expected and not p.stderr, stem
    for name in ("lookup", "report", "batch"):
        run(compiler, "build", name + ".lite", "--no-gc", cwd=src, env=env)
        p = run(src / (name + ".exe"), code=42, cwd=src, env=detached)
        assert not p.stdout and not p.stderr, name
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
        flags = [] if name == "cycle" else ["--no-gc"]
        if name in DRIVERS:
            run(compiler, "build", "--project", "selfhost/lite.toml", "--target", name, *flags, cwd=clean, env=env)
            launch(clean / "selfhost/.lite" / name / (name + ".exe"), name)
        else:
            run(compiler, "build", f"examples/{name}.lite", *flags, cwd=clean, env=env)
            launch(clean / "examples" / (name + ".exe"), name)

    def build(name, *flags, fail=False):
        entry = ["--project", manifest, "--target", name] if name in DRIVERS else [name + ".lite"]
        p = run(compiler, "build", *entry, "--json", *flags,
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
        "version": VERSION, "compiler_sha256": digest(compiler.read_bytes()), "migration": migration,
        "offline_queries": queries,
        "package_bytes": package_bytes, "package_zip_bytes": package_path.stat().st_size,
        "programs": {},
    }
    with zipfile.ZipFile(samples, "x", zipfile.ZIP_DEFLATED) as archive:
        for name in CASES:
            folder = work / "selfhost" if name in DRIVERS else src
            build_dir = folder / ".lite" / name
            exe = (build_dir if name in DRIVERS else folder) / (name + ".exe")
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
            build(name, *flags)
            launch(exe, name)
            builds = measure(lambda: build(name, *flags), 5)
            imports = inspect(exe, build_dir, name)
            launch(exe, name)
            launches = measure(lambda: launch(exe, name), 21)
            result["programs"][name] = {
                "build": builds, "run": launches, **sizes(exe), "sha256": digest(exe.read_bytes()),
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
    result["samples_zip_bytes"] = samples.stat().st_size
    isolated_tools = work.parent / "独立 程序"
    with zipfile.ZipFile(samples) as archive:
        assert archive.testzip() is None
        for name in CASES:
            output = isolated_tools / name
            archive.extract(name + ".exe", output)
            launch(output / (name + ".exe"), name, env=detached)
    references = {n: clean / f"target/release/{n}-reference.exe" for n in DRIVERS}
    result["references"] = {k: describe(p.read_bytes()) for k, p in references.items()}
    binaries = {n: isolated_tools / n / (n + ".exe") for n in DRIVERS}
    # Only the copied manifest and raw sources are visible in the working directory.
    standalone = work.parent / "独立 源码"
    shutil.copytree(work / "selfhost/src", standalone / "src")
    shutil.copyfile(manifest, standalone / "lite.toml")
    project = ["--project", "lite.toml"]
    result["standalone"] = {}
    result["checker_targets"] = {}

    def stream(binary, *args, data=b""):
        p = run(binary, *args, cwd=standalone, env=detached, data=data, timeout=600)
        assert not p.stderr and p.stdout.endswith(b"\n") and b"\r" not in p.stdout, (binary, p.stderr)
        return p.stdout

    def compare_streams(name, *args, data=b""):
        output = stream(binaries[name], *args, data=data)
        for other in (clean / f"selfhost/.lite/{name}/{name}.exe",
                      work / f"selfhost/.lite/{name}-relink/again.exe"):
            again = stream(other, *args, data=data)
            if output != again:
                at = next((i for i, (a, b) in enumerate(zip(output, again)) if a != b),
                          min(len(output), len(again)))
                raise ValueError(f"{other}: byte {at}: {output[at:at+100]!r} != {again[at:at+100]!r}")
        return output

    for name in ("resolver", "checker"):
        args = [*project, "--all-targets"]
        if name == "checker":
            args.append("--no-gc")
        answer = compare_streams(name, *args)
        summary = json.loads(answer.rstrip(b"\n").rsplit(b"\n", 1)[-1])
        count = stream(binaries[name], *args, "--count-only")
        assert count.count(b"\n") == 1 and json.loads(count) == summary, name
        assert summary["status"] == "ok" and not summary["truncated"] and not summary["errors"]
        if name == "checker":
            check_summary(summary, DRIVERS)
            assert sum(summary["counts"].values()) == answer.count(b"\n") - 1
            for target in DRIVERS:
                one = stream(binaries[name], *project, "--target", target, "--no-gc", "--count-only")
                check_summary(json.loads(one), [target])
                result["checker_targets"][target] = json.loads(one)
        result["standalone"][name] = summary
        result["standalone"][name + "_stream"] = describe(answer)
        del answer
    sources = [p for p in sorted((standalone / "src").rglob("*.lite")) if p.is_file()]
    result["standalone"]["source_files"] = len(sources)
    result["standalone"]["source_bytes"] = sum(p.stat().st_size for p in sources)
    for module in sources:
        for name in ("lexer", "parser"):
            compare_streams(name, data=module.read_bytes())
    identity = work / "identity"
    identity.mkdir()
    for folder in (work / "tests/fixtures/v03/selfhost", ROOT / "tests/identity"):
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
    run_reports(work, clean, stage, env, binaries, references, result)
    return result


def run_reports(work, clean, stage, env, binaries, references, result):
    compiler = work / "lite.exe"
    manifest = work / "selfhost/lite.toml"
    package_path, samples = stage / delivery.KIT, stage / delivery.SAMPLES
    # Keep v0.4's exact three-target source shape and recorded edit positions.
    legacy_project = work / "tests/fixtures/v04/selfhost/lite.toml"
    result["reports"] = {}
    result["commands"] = []
    legacy_tools = prepare_harnesses(clean, stage)
    for tool, name, args in (
        ("history_v04", "checker-history", ["--reference", references["checker"],
                                            "--checker", binaries["checker"], "--lite", compiler, "--reports"]),
        ("checker_hand", "checker-hand", ["--reference", references["checker"],
                                          "--checker", binaries["checker"], "--lite", compiler, "--native"]),
        ("practice_v05", "practice-v05", ["--lite", compiler, "--source", manifest.parent]),
    ):
        print(f"Running {tool} ...", flush=True)
        script = TOOLS / f"{tool}.py"
        argv = [sys.executable, "-I", "-X", "utf8", script, *args]
        start = time.monotonic()
        p = run(*argv, env=env, cwd=ROOT, timeout=1800)
        command = dict(argv=list(map(str, argv)), script=describe(script.read_bytes()),
                       exit=p.returncode, seconds=round(time.monotonic() - start, 3),
                       stdout=p.stdout.decode(), stderr=p.stderr.decode())
        result["commands"].append(command)
        data = dict(compiler_sha256=result["compiler_sha256"], command=command,
                    checker_sha256=result["programs"]["checker"]["sha256"],
                    reference_sha256=result["references"]["checker"]["sha256"])
        if tool == "practice_v05":
            data["experiment"] = json.loads(Path(command["stdout"].splitlines()[0]).read_bytes())
            assert data["experiment"]["ok"]
        elif tool == "checker_hand":
            cases = (ROOT / "tests/checker/hand/cases.jsonl").read_bytes().splitlines()
            data["cases"] = len(cases)
            data["native"] = sum("run" in json.loads(line) for line in cases)
            assert f"passed ({len(cases)} cases)" in command["stdout"]
        else:
            assert "Both checker projections passed" in command["stdout"]
        path = stage / f"{name}.json"
        path.write_bytes((json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode())
        result["reports"][path.name] = describe(path.read_bytes())
    for script, report, extra in (
        ("conformance", "conformance", ["--reference", references["lexer"], "--lexer", binaries["lexer"], "--stress"]),
        ("parser_conformance", "parser-conformance", ["--reference", references["parser"],
                                                     "--parser", binaries["parser"], "--protocol", "3"]),
        ("resolver_conformance", "resolver-conformance", ["--reference", references["resolver"],
                                                         "--resolver", binaries["resolver"], "--project", manifest]),
        ("checker_conformance", "checker-conformance", ["--reference", references["checker"],
                                                       "--checker", binaries["checker"], "--project", manifest]),
        ("ai_cases", "ai", ["--reference", references["lexer"]]),
        ("ai_v03", "ai-v03", []),
        ("ast_replay", "ast-replay", ["--reference", references["parser"]]),
        ("trials_v04", "ai-v04", ["--project", legacy_project]),
        ("trials_v05", "ai-v05", []),
        ("query_trials_v05", "query-v05", []),
        ("cost_v03", "cost", []),
        ("resolver_bench", "resolve", ["--project", legacy_project, "--package", package_path, "--samples", samples]),
        ("parse_bench", "parse", ["--folder", work / "tests/fixtures/v03/selfhost"]),
        ("scan_bench", "scan", ["--folder", work / "identity"]),
        ("checker_bench", "checker-bench", ["--reference", references["checker"], "--checker", binaries["checker"]]),
    ):
        path = stage / (report + ".json")
        print(f"Running {script} ...", flush=True)
        driver = [] if script.endswith("_conformance") else ["--lite", compiler]
        tool = legacy_tools.get(script, TOOLS / f"{script}.py")
        if script == "trials_v05":
            driver.append("recorded")
        argv = [sys.executable, "-I", "-X", "utf8", tool, *driver, "--out", path, *extra]
        command = dict(argv=list(map(str, argv)), script=describe(tool.read_bytes()))
        start = time.monotonic()
        p = run(*argv, env=env, cwd=work, timeout=7200 if script == "checker_bench" else 1800)
        command.update(exit=p.returncode, seconds=round(time.monotonic() - start, 3),
                       stdout=p.stdout.decode("utf8", "replace"), stderr=p.stderr.decode("utf8", "replace"))
        result["commands"].append(command)
        raw = path.read_bytes()
        result["reports"][path.name] = describe(raw)
        obj = json.loads(raw)
        assert obj, path
        if script in legacy_tools:
            assert obj["compiler"] == f"lite {VERSION}", path
        if report in ("cost", "resolve"):
            assert obj["compiler_sha256"] == result["compiler_sha256"], path
        if report == "checker-bench":
            assert obj["complete"] and obj["ok"] and not obj["first_difference"], path
            assert obj["benchmark"] == "A29" and not obj["quick"] and not obj["unmet"] and not obj["not_compared"]
            assert (obj["builds"], obj["runs"], obj["warmups"]) == (5, 21, 1)
            assert obj["series"] and obj["comparison"]
            for archive in (package_path, samples):
                assert obj["packages"][archive.name] == describe(archive.read_bytes())
            for label, binary in (("lite", compiler), ("checker", binaries["checker"]),
                                  ("reference", references["checker"])):
                assert obj["tools"][label]["sha256"] == digest(binary.read_bytes()), label
            obj = {k: obj[k] for k in ("benchmark", "compiler", "tools", "packages", "comparison")}
        if report == "checker-conformance":
            assert obj["ok"] and obj["phase"] == "check" and obj["version"] == 1, path
            assert obj["total"] == obj["passed"] == len(obj["cases"]) > 0, path
            names = {case["case"] for case in obj["cases"]}
            assert len(names) == obj["total"] and not obj.get("first_difference"), path
            assert {f"selfhost-{t}" for t in (*DRIVERS, "all")} <= names, path
            assert {f"v04-{t}" for t in ("lexer", "parser", "resolver", "all")} <= names, path
            for case in obj["cases"]:
                assert case["ok"] and not case["errors"] and not case["unverified"], case["case"]
                assert set(case["sides"]) == {"checker", "reference"}, case["case"]
                for side in case["sides"].values():
                    assert not side["errors"] and not side["unverified"], case["case"]
            assert obj["programs"]["checker"]["sha256"] == result["programs"]["checker"]["sha256"]
            assert obj["programs"]["reference"]["sha256"] == result["references"]["checker"]["sha256"]
            obj = {k: obj[k] for k in ("total", "passed", "evidence", "programs", "ok")}
        if report == "ai-v04":
            assert obj["mode"] == "replay" and len(obj["trials"]) == 5
        if report == "ai-v05":
            assert obj["mode"] == "replay" and obj["ok"] and len(obj["trials"]) == 20
            assert obj["compiler"]["sha256"] == result["compiler_sha256"]
            obj = {"first": sum(t["first_success"] for t in obj["trials"].values()),
                   "final": sum(t["final"] for t in obj["trials"].values())}
        if report == "query-v05":
            assert obj["ok"] and obj["stable_binary"] and obj["cases"] >= 34
            assert obj["sha256"] == result["compiler_sha256"]
            obj = {k: obj[k] for k in ("sha256", "cases", "commands", "failed", "ok")}
        if report in ("ai", "ai-v03", "ast-replay"):
            assert len(obj) == {"ai": 3, "ai-v03": 5, "ast-replay": 2}[report], path
        if report == "resolver-conformance":
            assert obj["ok"] and obj["complete"] and obj["total"] == obj["passed"] == len(obj["cases"])
            assert obj["binary_sha256"]["resolver"] == result["programs"]["resolver"]["sha256"]
            obj = {"total":obj["total"],"passed":obj["passed"],
                   "cases":[item["name"] for item in obj["cases"]]}
        if report == "parser-conformance":
            assert obj["complete"] and obj["ok"] and obj["version"] == 3
            assert obj["total"] == obj["passed"] == len(obj["cases"])
            obj = {"total":obj["total"], "passed":obj["passed"], "first_failure":obj.get("first_failure"),
                   "seed":obj["seed"], "cases":{c["name"]:c["parser"].get("summary", c["parser"]["exit"])
                                               for c in obj["cases"]}}
        if report == "conformance":
            assert obj["ok"] and not obj["failed"] and obj["total"] == len(obj["cases"])
            dual = [c for c in obj["cases"] if "reference" in c]
            obj = {"total": obj["total"], "failed": obj["failed"], "first_failure": obj["first_failure"],
                   "generated": sum(c["name"].startswith("generated-") for c in dual),
                   "independent_oracles": sum(c["independent_oracle"] for c in dual),
                   "events_per_lexer": sum(c["lexer"]["events"] for c in dual),
                   "pairs": len(dual), "cases": {c["name"]: {"exit": c["expected_exit"], "events": c["lexer"]["events"]}
                                              for c in dual if not c["name"].startswith("generated-")}}
        result[report] = obj


def publish(stage, report):
    # Keep old archives and every versioned baseline in place. Only install
    # files from this run, after validating both ZIPs and the raw reports.
    copies = DIST / delivery.RECORDS
    copies.mkdir(exist_ok=True)
    for name in [delivery.KIT, delivery.SAMPLES, *report["reports"], "baseline.json"]:
        source = stage / name
        if name.endswith(".json"):
            duplicate = stage / (name + ".copy")
            shutil.copyfile(source, duplicate)
            duplicate.replace(copies / name)
        source.replace(DIST / name)


def main():
    if not __debug__:
        raise RuntimeError("release verification requires Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checks", type=Path, help="PowerShell check log from tools/verify.ps1 -Release")
    parser.add_argument("--source-sha256", help="worktree digest taken before the PowerShell checks")
    args = parser.parse_args()
    if bool(args.checks) != bool(args.source_sha256):
        parser.error("--checks and --source-sha256 must be supplied together")
    checks = []
    if args.checks:
        checks = [json.loads(row) for row in args.checks.read_bytes().splitlines()]
        delivery.check_log(checks, args.source_sha256)
    delivery.check_history()
    files = delivery.source_files()
    before = delivery.fingerprint(files)
    if checks:
        assert before == args.source_sha256, "sources changed since verification started"
    assert set(CASES) == set(delivery.PROGRAMS)
    for name in ("checker_bench", "checker_conformance"):
        assert (TOOLS / f"{name}.py").is_file(), name
    WORK.mkdir(exist_ok=True, parents=True)
    stage = Path(tempfile.mkdtemp(dir=WORK, prefix="candidate-"))
    print("Candidate reports (kept on failure):", stage, flush=True)
    try:
        with tempfile.TemporaryDirectory(dir=WORK, prefix="干净 构建 ") as directory:
            clean = Path(directory) / "clean"
            binaries, seconds = clean_build(clean, files)
            package(binaries / "lite.exe", stage / delivery.KIT, files)
            archives = {delivery.KIT: describe((stage / delivery.KIT).read_bytes())}
            report = verify(Path(directory) / "解压 复测", clean, stage)
            assert report["compiler_sha256"] == digest((binaries / "lite.exe").read_bytes())
            assert sorted(files) == sorted(delivery.source_files()), "release input file set changed"
            archives[delivery.SAMPLES] = describe((stage / delivery.SAMPLES).read_bytes())
            report.update(clean_cargo_build_seconds=seconds, sources_sha256=before,
                          archives=archives, checks=checks, command=list(sys.argv))
        (stage / "baseline.json").write_bytes((json.dumps(report, ensure_ascii=False, indent=2) + "\n").encode())
        delivery.check_packages(files, stage)
        if checks:
            delivery.check_final_docs(files)
            publish(stage, report)
        else:
            print("Staged only. Use tools/verify.ps1 -Release for a complete run.")
    except Exception:
        (stage / "failure.txt").write_text(traceback.format_exc(), encoding="utf8")
        raise
    for name, p in report["programs"].items():
        print(name, p["exe_bytes"], "bytes", p["build"]["median_ms"], "ms build",
              p["run"]["median_ms"], "ms run", p["probes"])


if __name__ == "__main__":
    main()
