"""A15/A30 local cost regression. Run in an x64 MSVC developer shell."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]
FORBIDDEN = ("retain", "release", "owned", "concat")


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


def fixture(file, marker):
    text = (ROOT / file).read_bytes()
    require(text.count(marker) == 1, marker)
    return text.split(marker, 1)[1].split(b'r#"', 1)[1].split(b'"#', 1)[0]


def run(directory, name, command, env, expected=0):
    cmd = [str(s) for s in command]
    (directory / (name + ".argv")).write_text(json.dumps(cmd), encoding="utf-8")
    p = subprocess.run(cmd, cwd=directory, stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=180)
    (directory / (name + ".stdout")).write_bytes(p.stdout)
    (directory / (name + ".stderr")).write_bytes(p.stderr)
    (directory / (name + ".exit")).write_text(str(p.returncode), encoding="ascii")
    require(p.returncode == expected, (directory, name, p.returncode, p.stdout[:500], p.stderr[:500]))
    return p


def build(folder, source, tool, profile, mir, env):
    folder.mkdir()
    (folder / "main.lite").write_bytes(source)
    command = [tool, "build", "main.lite", "--profile", profile, "--mir-opt", mir, "--linker", "lld",
               "--no-cache", "--no-gc", "--test-runtime", "--json", "--json-version", "2"]
    doc = json.loads(run(folder, "build", command, env).stdout)
    cache = doc["cache"]
    if isinstance(cache, dict):
        require(cache["enabled"] is False and len(doc["targets"]) == 1, cache)
        cache = doc["targets"][0]["cache"]
    require(doc["ok"] and cache == "disabled" and doc["config"]["mir_opt"] == mir and
            doc["config"]["profile"] == profile, folder)
    files = {}
    for key in ("ir", "instances", "exe", "object"):
        path = Path(doc["artifacts"][key]).resolve()
        require(path.is_relative_to(folder) and
                hashlib.sha256(path.read_bytes()).hexdigest() == doc["sha256"][key], key)
        files[key] = path
    require(files["exe"] == Path(doc["output"]).resolve(), "wrong output")
    # Read the complete unmodified artifact. Identify each private function by
    # this build's own instance id and verify the selected signature exists.
    ir = files["ir"].read_text("utf-8")
    bodies = {}
    for row in json.loads(files["instances"].read_bytes())["instances"]:
        key = (row["name"], tuple(row["type_arguments"]))
        require(key not in bodies, key)
        symbol = r"^define internal [^\n]* @F\." + str(row["id"]) + r"\([^\n]*\) \{\n(.*?)^\}"
        hits = re.findall(symbol, ir, re.M | re.S)
        require(len(hits) == 1, (key, len(hits)))
        bodies[key] = hits[0]
    return files, bodies


def count(ir, name):
    return ir.count("@lite_" + name + "(")


def measure(folder, files, counter, env):
    exe = folder / "measured.exe"
    library = Path(env["LITE_TOOLCHAIN"]) / "lib/lite_rt_test.lib"
    run(folder, "link", ["link.exe", "/NOLOGO", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE", "/INCREMENTAL:NO",
                         "/OPT:REF", "/MAP:measured.map", "/OUT:" + str(exe), files["object"], counter, library], env)
    require(b":core.obj" not in (folder / "measured.map").read_bytes().lower(), "counter bypassed")
    p = run(folder, "measure", [exe], env)
    require(not p.stdout and p.stderr.endswith(b"lite:alloc calls=1 live=0\r\n"), p.stderr)
    return {k: int(n) for k, n in re.findall(r"(\w+)=(\d+)", p.stderr.decode("ascii"))}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tool", required=True, type=Path)
    parser.add_argument("--toolchain", required=True, type=Path)
    args = parser.parse_args()
    out = ROOT / "target/v07/C/hot" / str(time.time_ns())
    out.mkdir(parents=True)
    print(out, flush=True)
    tool = args.tool.resolve()
    env = dict(os.environ, LITE_TOOLCHAIN=str(args.toolchain.resolve()))
    source = ROOT / "tools/v07/v/hot/counter.c"
    run(out, "counter", ["cl.exe", "/nologo", "/c", "/std:c11", "/utf-8", "/MT", "/O2", "/DLITE_TEST",
                         "/I" + str(ROOT / "runtime"), source], env)
    hot = fixture("tests/v02/native.rs", b"fn a07_hot_view_path_")
    capture = fixture("tests/native_v05.rs", b"fn one_lambda_uses_each_methods_")
    dynamic = hot.replace(b'v.Equals("let")', b'v.Equals("l" + "et")')
    require(dynamic != hot and hot.count(b"4096") == 1, "unexpected source")
    results = []
    for profile, mir in [("dev", "off"), ("release", "on")]:
        for n in (0, 1, 4096):
            folder = out / f"{profile}-{n}"
            program = hot.replace(b"4096", str(n).encode())
            files, bodies = build(folder, program, tool, profile, mir, env)
            run_hot = run(folder, "run", [files["exe"]], env)
            require(not run_hot.stdout and run_hot.stderr == b"lite:alloc calls=1 live=0\r\n", folder)
            metrics = measure(folder, files, out / "counter.obj", env)
            result = dict(profile=profile, mir=mir, n=n, metrics=metrics, calls={})
            for func in ("EqualWord", "Forward", "Repeat", "Main"):
                result["calls"][func] = {k: count(bodies[func, ()], k) for k in FORBIDDEN}
            results.append(result)
            (out / "observations.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
            for func in ("EqualWord", "Forward", "Repeat"):
                require(not any(result["calls"][func].values()), (func, result))
            equal = bodies["EqualWord", ()]
            require(count(equal, "view_equal") == 1, "missing comparison")
            require("store ptr zeroinitializer" in equal.split("@lite_view_equal(", 1)[1], "literal slot not cleared")
            require(result["calls"]["Main"]["release"] == result["calls"]["Main"]["concat"] == 1, result)
            require([metrics[k] for k in ("let_release", "let_retain", "inc", "dec", "alloc", "copied", "live")]
                    == [0, 0, 0, 1, 1, 5, 0], result)

        # A computed temporary at exactly the same use must still be released
        # every iteration. The allocation count includes Main's source string.
        folder = out / (profile + "-dynamic")
        files, bodies = build(folder, dynamic, tool, profile, mir, env)
        equal = bodies["EqualWord", ()]
        require(count(equal, "concat") == count(equal, "release") == 1, equal)
        p = run(folder, "run", [files["exe"]], env)
        require(not p.stdout and p.stderr == b"lite:alloc calls=4097 live=0\r\n", p.stderr)

        folder = out / (profile + "-capture")
        files, bodies = build(folder, capture, tool, profile, mir, env)
        text = bodies["<lambda>", ("string",)]
        integer = bodies["<lambda>", ("int",)]
        require(count(text, "retain") == 1 and count(text, "release") == 0, text)
        require(count(integer, "retain") == count(integer, "release") == 0, integer)
        p = run(folder, "run", [files["exe"]], env, 42)
        require(not p.stdout and p.stderr == b"lite:alloc calls=1 live=0\r\n", p.stderr)
    (out / "passed.json").write_text(json.dumps(dict(builds=10, tool=str(tool),
        sha256=hashlib.sha256(tool.read_bytes()).hexdigest())), encoding="utf-8")
    print("10 builds, 6 instrumented relinks passed")


if __name__ == "__main__":
    main()
