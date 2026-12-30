"""Independent B checks. The Python process observes local tests only."""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import time
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
BOOT = ROOT / "bootstrap"
KIT = ROOT / "dist/lite-0.6.0-windows-x64.zip"
L0 = "c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab"
ZIP = "f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c"
C0 = "65b4d4d68762fb3b725f04997d3386511bf11d1cb1889204aa9a2e83011f92d1"
TABLE = "34d30b63fc72262b4a4a70107e267590be0149c3e58aa4a7ac63f2f11655835b"
MODULES = "ascii binary env fs identity io path process".split()
LOCK = "lite.toolchain.lock"
FLAGS = "--debug none --no-gc --locked --no-cache --reproducible --json --json-version 2".split()
LLD = ["--linker", "lld"]
WORK = ROOT / "target/v07/B/check" / str(time.time_ns())
SYSTEM = Path(os.environ["SystemRoot"])
ENV = {"SystemRoot": str(SYSTEM), "PATH": str(SYSTEM / "System32")}
RESULTS = []


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(file):
    return sha(Path(file).read_bytes())


def record(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf8")


def run(name, cwd, argv, expected=0, env=None, host=False):
    log = WORK / "logs" / name
    tmp = log / "tmp"
    tmp.mkdir(parents=True)
    args = list(map(str, argv))
    variables = {**ENV, "TMP": str(tmp), "TEMP": str(tmp), **(env or {})}
    item = dict(name=name, cwd=str(cwd), argv=args, sha256=digest(args[0]),
                expected=expected, env="test-host" if host else variables)
    record(log / "command.json", item)
    result = subprocess.run(args, cwd=cwd, env=None if host else variables, input=b"",
                            capture_output=True, timeout=360, check=False)
    (log / "stdout").write_bytes(result.stdout)
    (log / "stderr").write_bytes(result.stderr)
    item["exit"] = result.returncode
    record(log / "command.json", item)
    assert result.returncode == expected, (name, result.returncode, result.stderr[:500], result.stdout[:900])
    RESULTS.append(name)
    return result.stdout


def prepare():
    assert digest(KIT) == ZIP and digest(BOOT / "L0.txt") == L0
    shell = [shutil.which("pwsh"), "-NoProfile", "-NonInteractive", "-Command",
             "$ErrorActionPreference='Stop'; & ./bootstrap/prepare.ps1 -Kit $env:B_KIT "
             "-Destination $env:B_DEST -Std $env:B_STD | ConvertTo-Json"]
    # Use named test variables to avoid interpreting input paths as PowerShell.
    os.environ.update(B_KIT=str(KIT), B_STD=str(ROOT / "std"), B_DEST=str(WORK / "C0"))
    data = json.loads(run("prepare", ROOT, shell, host=True))
    assert digest(data["Native"]) == C0 and digest(data["Lock"]) == L0
    assert {p.name for p in (WORK / "C0").rglob("*.exe")} == {
        "native.exe", "opt.exe", "llc.exe", "lld-link.exe"}
    ENV.update(LITE_TOOLCHAIN=data["Toolchain"], LIB=data["Lib"])
    run("reuse-destination", ROOT, shell, 1, host=True)
    os.environ["B_DEST"] = str(WORK / "rejected")
    os.environ["B_KIT"] = str(BOOT / "L0.txt")
    run("bad-kit", ROOT, shell, 1, host=True)
    os.environ["B_KIT"] = str(KIT)
    copy = WORK / "changed-std"
    shutil.copytree(ROOT / "std", copy)
    (copy / "io.lite").write_bytes(b"!"+(copy / "io.lite").read_bytes()[1:])
    os.environ["B_STD"] = str(copy)
    run("bad-std", ROOT, shell, 1, host=True)
    assert not (WORK / "rejected").exists()
    os.environ["B_STD"] = str(ROOT / "std")
    broken = WORK / "bad-lock"
    broken.mkdir()
    shutil.copyfile(BOOT / "prepare.ps1", broken / "prepare.ps1")
    probe = [*shell[:-1], shell[-1].replace("./bootstrap/prepare.ps1", "./prepare.ps1")]
    run("no-L0", broken, probe, 1, host=True)
    (broken / "L0.txt").write_bytes((BOOT / "L0.txt").read_bytes() + b"\n")
    run("bad-L0", broken, probe, 1, host=True)
    vc = broken / "lib/x64"
    vc.mkdir(parents=True)
    for name in ["libcmt.lib", "libvcruntime.lib", "oldnames.lib"]:
        (vc / name).write_bytes(b"unapproved")
    os.environ["B_VC"] = str(broken)
    run("bad-crt", ROOT, [*shell[:-1], shell[-1].replace("-Kit", "-Vc $env:B_VC -Kit")], 1, host=True)
    assert not (WORK / "rejected").exists()
    return Path(data["Native"])


def compile_one(name, root, compiler, flags, linker="lld", env=None):
    result = json.loads(run(name, root, [compiler, "build", *flags, *FLAGS, "--linker", linker], env=env))
    assert result["ok"] and result["publication"] == "published", result
    output = Path(result["output"])
    assert output.is_relative_to(root) and output.is_file()
    return output


def embed(name, compiler, lock, negatives=False):
    work = WORK / name
    work.mkdir()
    (work / LOCK).write_bytes(lock)
    shutil.copyfile(BOOT / "embed.lite", work / "main.lite")
    exe = compile_one(name+"-build", work, compiler, ["main.lite", "--profile", "release", "--optimize", "speed"])
    # Reverse creation order, verify names, lengths, literal decoding and exclusion independently.
    src = work / "库 std"
    src.mkdir()
    for file in reversed(sorted((ROOT / "std").iterdir())):
        shutil.copyfile(file, src / file.name)
    dest = work / "sources.lite"
    report = run(name+"-generate", work, [exe, src, dest])
    assert digest(dest) == TABLE and digest(work / LOCK) == sha(lock)
    rows = dest.read_text(encoding="utf8").splitlines()[2:-2]
    assert len(rows) == len(MODULES)
    for row, module in zip(rows, MODULES, strict=True):
        prefix = f'    if (module == "std.{module}") {{ return Some('
        assert row.startswith(prefix) and row.endswith("); }")
        raw = (src / (module+".lite")).read_bytes()
        assert json.loads(row[len(prefix):-4]).encode() == raw
        assert f"std.{module}.lite={len(raw)}:{sha(raw)}\n".encode() in report
    if negatives:
        for test in ["extra", "missing", "same-length", "utf8", "option", "stale", "order"]:
            case = work / test
            tree = shutil.copytree(src, case / "std")
            file = tree / "ascii.lite"
            out = case / "sources.lite"
            if test == "extra":
                (tree / "other.lite").write_bytes(b"")
            if test == "missing":
                file.rename(case / "missing.lite")
            if test == "same-length":
                file.write_bytes(b"!" + file.read_bytes()[1:])
            if test == "utf8":
                file.write_bytes(b"\xff")
            if test == "option":
                (tree / "option.lite").write_bytes(b"")
            if test == "stale":
                out.write_bytes(b"old")
            if test == "order":
                out.write_bytes(b"\n".join(reversed(dest.read_bytes().splitlines())))
            prior = out.read_bytes() if out.exists() else None
            run("embed-"+test, case, [exe, tree, out], 2)
            assert (out.read_bytes() if out.exists() else None) == prior


def previous_sources(work, lock):
    with zipfile.ZipFile(KIT) as kit:
        for entry in kit.namelist():
            if entry == "selfhost/lite.toml" or entry.startswith("selfhost/src/") and entry.endswith(".lite"):
                file = work / entry.removeprefix("selfhost/")
                file.parent.mkdir(parents=True, exist_ok=True)
                if entry == "selfhost/src/semantics/builtin/sources.lite":
                    shutil.copyfile(WORK / "initial/sources.lite", file)
                else:
                    file.write_bytes(kit.read(entry))
    (work / LOCK).write_bytes(lock)


def baseline(c0, lock):
    work = WORK / "baseline"
    previous_sources(work / "selfhost", lock)
    output = compile_one("baseline", work, c0, ["--project", "selfhost/lite.toml", "--target", "native",
                                               "--profile", "dev"])
    expected = {
        "exe": "50873faf294b75f54011fa4c99b1b40790a804faf5ea91304e78b5eac3c2f71f",
        "ir": "8078d8e3a58b8b362e261d01731276d0f5e61b8fa64f953b1ca712b29bce5271",
        "object": "cbffc307f5d84d24399b306d5ca6430720a3acae792fe7cbf99af95cd7f5a963",
        "map": "ada43e29950c80a7ed65d4165f32b06f376d576a9e82b2af7e0efb3c7c1767bf",
        "instances": "4e3def23326c05382df80c06004011773ec003c496f45f542dad3bd512a981a1",
    }
    artifacts = json.loads((WORK / "logs/baseline/stdout").read_bytes())["artifacts"]
    assert digest(output) == expected["exe"]
    assert {key: digest(path) for key, path in artifacts.items()} == expected
    assert digest(work / "selfhost" / LOCK) == L0


def local_pair(c0, lock):
    # Isolated harness, never an integrated candidate. Keep v0.6 source and
    # replace only B driver files, a version string and a test dispatcher.
    target = WORK / "pair"
    target.mkdir()
    for role in ("native", "lite"):
        work = WORK / ("build-"+role)
        previous_sources(work, lock)
        src = work / "src"
        driver = src / "driver"
        for glob in ["tools.lite", "lock*.lite", "formats.lite", "toolchain*.lite"]:
            for file in (ROOT / "selfhost/src/driver").glob(glob):
                shutil.copyfile(file, driver / file.name)
        main = driver / "main.lite"
        main.write_bytes(main.read_bytes().replace(b"native 0.6.0", b"native 0.7.0"))
        if role == "lite":
            cmd = src / "cmd/native/main.lite"
            cmd.write_bytes(cmd.read_bytes().replace(b"return driver.Run(args);",
                b'if (args.Count > 0 && args[0] == "toolchain") { return driver.Toolchain(args); }\n'
                b'    if (args.Count == 2 && args[0] == "delegate") {\n'
                b'        let check = driver.VerifyNativeLock(["build", "main.lite", "--locked", "--linker", "lld"], args[1]);\n'
                b'        if (check == "") { return 0; } return 2;\n    }\n'
                b'    return driver.Run(args);'))
        output = compile_one("build-"+role, work, c0, ["--project", "lite.toml", "--target", "native", "--profile", "dev"])
        shutil.copyfile(output, target / (role+".exe"))
    return target

def expected_lock(pair, lock):
    fields = dict(line.split("=", 1) for line in lock.decode().splitlines())
    del fields["seed"]
    fields.update(format="2", version="0.7.0", llvm="20.1.8", target="x86_64-pc-windows-msvc",
                  lite=digest(pair / "lite.exe"), native=digest(pair / "native.exe"))
    for name in MODULES:
        raw = (ROOT / "std" / (name+".lite")).read_bytes()
        fields["std."+name+".lite"] = f"{len(raw)}:{sha(raw)}"
    return "".join(f"{key}={value}\n" for key, value in sorted(fields.items())).encode()


def verify_pair(pair, old, local, helper):
    lite, native = pair / "lite.exe", pair / "native.exe"
    wanted = expected_lock(pair, old)
    cwd = WORK / "锁 tests"
    cwd.mkdir()
    lock = cwd / LOCK
    source = cwd / "main.lite"
    shutil.copyfile(ROOT / "examples/batch.lite", source)
    show = [lite, "toolchain", "show", "--json", *LLD]
    make = [lite, "toolchain", "lock", "--json", *LLD]
    build = [lite, "build", "main.lite", *FLAGS, *LLD]
    first = run("show", cwd, show)
    assert len(first) <= 4096 and not lock.exists() and set(cwd.iterdir()) == {source}
    result = json.loads(first)
    assert result["sha256"] == sha(wanted) and result["migration"]["status"] == "missing"
    cursor = result["page"]["next"]
    assert cursor
    files = result["files"]
    while not result["page"]["complete"]:
        raw = run(f"page-{len(files)}", cwd, [*show, "--cursor", result["page"]["next"]])
        result = json.loads(raw)
        assert len(raw) <= 4096 and result["page"]["start"] == len(files)
        assert not files.keys() & result["files"].keys()
        files.update(result["files"])
    assert result["page"]["total"] == len(files) == 17
    for file in files.values():
        assert file["sha256"] == digest(file["path"])
    for name, flags in [("budget", ["--max-bytes", "100"]), ("bad-version", ["--json-version", "1"]),
                        ("duplicate", ["--json"]), ("bad-cursor", ["--cursor", "0.1"])]:
        assert not json.loads(run(name, cwd, [*show, *flags], 2))["ok"]
    run("missing-lock", cwd, build, 2)
    lock.write_bytes(old)
    run("stale-cursor", cwd, [*show, "--cursor", cursor], 2)
    run("old-lock", cwd, build, 2)
    preview = json.loads(run("changes", cwd, show))["migration"]
    assert preview["from"] == "1" and {"format", "seed", "lite", "native"} <= set(preview["changed"])
    run("no-upgrade", cwd, make, 2)
    assert lock.read_bytes() == old
    conflict = cwd / f"{LOCK}.{L0}.bak"
    conflict.write_bytes(b"keep")
    run("backup-conflict", cwd, [*make, "--upgrade"], 2)
    assert lock.read_bytes() == old and conflict.read_bytes() == b"keep"
    conflict.rename(cwd / "conflict")
    upgrade = json.loads(run("upgrade", cwd, [*make, "--upgrade"]))
    assert Path(upgrade["backup"]).read_bytes() == old and lock.read_bytes() == wanted
    before = lock.stat().st_mtime_ns
    run("unchanged", cwd, make)
    assert before == lock.stat().st_mtime_ns
    assert json.loads(run("matched", cwd, show))["migration"]["status"] == "matched"
    if local:
        run("delegate", cwd, [lite, "delegate", digest(native)])
        run("bad-delegate", cwd, [lite, "delegate", "0"*64], 2)
    for role, tool in [("lite", lite), ("native", native)]:
        exe = compile_one("locked-"+role, cwd, tool, ["main.lite"])
        assert run("run-"+role, cwd, [exe], 42) == b""
    for key in ("abi", "version", "std", "std.fs.lite", "lite", "native", "link", "opt",
                "llc", "gc_test", "rt", "lib.kernel32.lib"):
        stage = WORK / ("wrong-"+key)
        stage.mkdir()
        shutil.copyfile(source, stage / source.name)
        row = next(line for line in wanted.splitlines() if line.startswith((key+"=").encode()))
        bad = wanted.replace(row, row[:-1]+(b"0" if row[-1:] != b"0" else b"1"))
        (stage / LOCK).write_bytes(bad)
        if key == "gc_test":
            run("unused-gc-test", stage, [*build, "--plan"])
            shutil.copyfile(ROOT / "examples/cycle.lite", stage / source.name)
            command = [flag for flag in build if flag != "--no-gc"] + ["--test-runtime"]
        else:
            command = build
        report = json.loads(run("wrong-"+key, stage, command, 2))
        assert not report["ok"] and key in json.dumps(report) and not list(stage.rglob("program.exe"))
        assert (stage / LOCK).read_bytes() == bad
    for name, data in [("duplicate-key", wanted+b"format=2\n"), ("unknown", wanted+b"foo=x\n"),
                       ("crlf", wanted.replace(b"\n", b"\r\n")), ("short", wanted[:-1])]:
        lock.write_bytes(data)
        run(name, cwd, build, 2)
        assert lock.read_bytes() == data
    lock.write_bytes(wanted)
    bad_native = cwd / "native.exe"
    bad_native.write_bytes(native.read_bytes()+b"!")
    run("same-version", cwd, build, 2, {"LITE_NATIVE": str(bad_native)})
    run("old-native", cwd, show, 2, {"LITE_NATIVE": str(WORK / "C0/native.exe")})
    for variable in ["LITE_LLC", "LITE_OPT", "LITE_LLD", "LITE_NATIVE", "LIB"]:
        run("missing-"+variable, cwd, show, 2, {variable: str(cwd / "missing")})
    run("relative-lib", cwd, show, 2, {"LIB": ENV["LIB"]+";."})
    assert lock.read_bytes() == wanted
    project = cwd / "project"
    project.mkdir()
    shutil.copyfile(ROOT / "tests/v06/lock/project.toml", project / "lite.toml")
    argv = ["--project", "project/lite.toml"]
    selected = json.loads(run("project", cwd, [*show, *argv, "--max-bytes", "65536"]))
    assert selected["configuration"]["release"] == "size" and selected["page"]["complete"]
    assert not (project / LOCK).exists()
    override = {"LITE_LLC": files["llc"]["path"]}
    run("project-lock", cwd, [*make, *argv], env=override)
    assert (project / LOCK).read_bytes() == wanted
    shadow = cwd / "bcrypt.lib"
    shutil.copyfile(files["lib.bcrypt.lib"]["path"], shadow)
    stamp = shadow.stat().st_mtime_ns
    libs = {"LIB": str(cwd)+";"+ENV["LIB"]}
    hit = json.loads(run("first-lib", cwd, [*show, "--max-bytes", "65536"], env=libs))
    assert hit["files"]["lib.bcrypt.lib"]["search_index"] == 0
    raw = shadow.read_bytes()
    shadow.write_bytes(raw[:-1] + bytes([raw[-1] ^ 1]))
    os.utime(shadow, ns=(stamp, stamp))
    run("replaced-lib", cwd, build, 2, libs)
    shadow.write_bytes(b"broken")
    run("invalid-lib", cwd, show, 2, libs)
    # Platform default path with no LIB, PATH limited to system32.
    msvc = WORK / "msvc"
    msvc.mkdir()
    shutil.copyfile(source, msvc / source.name)
    dirs = ENV.pop("LIB")
    try:
        roots = {key: os.environ[key] for key in ("ProgramFiles", "ProgramFiles(x86)")}
        run("msvc-lock", msvc, [lite, "toolchain", "lock", "--json"], env=roots)
        exe = compile_one("msvc-build", msvc, lite, ["main.lite"], "msvc", roots)
        assert run("msvc-run", msvc, [exe], 42) == b""
    finally:
        ENV["LIB"] = dirs
    embed("next", lite, wanted)
    if helper:
        jobs = WORK / "jobs"
        tools = shutil.copytree(ENV["LITE_TOOLCHAIN"], jobs / "toolchain")
        executor = tools / "bin/lite-jobs.exe"
        shutil.copyfile(helper, executor)
        env = {"LITE_TOOLCHAIN": str(tools)}
        run("helper", jobs, make, env=env)
        # Sort by the key alone. Comparing whole rows would put std.* ahead of std=.
        expected = sorted(wanted.splitlines(keepends=True) + [f"jobs={digest(helper)}\n".encode()],
                          key=lambda line: line.partition(b"=")[0])
        assert (jobs / LOCK).read_bytes() == b"".join(expected)
        executor.write_bytes(executor.read_bytes()+b"!")
        run("bad-helper", jobs, show, 2, env)


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("--bin", type=Path, help="use a separately verified lite.exe/native.exe pair")
    cli.add_argument("--jobs", type=Path, help="also verify the approved lite-jobs.exe")
    options = cli.parse_args()
    WORK.mkdir(parents=True)
    print(WORK, flush=True)
    c0 = prepare()
    old = (WORK / "C0/L0.txt").read_bytes()
    embed("initial", c0, old, True)
    baseline(c0, old)
    pair = options.bin.resolve() if options.bin else local_pair(c0, old)
    verify_pair(pair, old, options.bin is None, options.jobs)
    assert digest(BOOT / "L0.txt") == digest(WORK / "C0/L0.txt") == L0
    record(WORK / "report.json", dict(pair=str(pair), local_harness=options.bin is None,
                                      commands=RESULTS, status="passed", audit=False))
    print(f"Passed {len(RESULTS)} local invocations")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        import traceback
        if WORK.is_dir():
            (WORK / "failure.txt").write_text(traceback.format_exc(), encoding="utf8")
        raise
