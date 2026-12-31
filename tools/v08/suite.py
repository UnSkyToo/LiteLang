"""Run independent, version-bound Windows SDK checks. This is an external test driver."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import uuid

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
from baseline import require, digest


def load(file):
    def unique(items):
        obj = dict(items)
        require(len(obj) == len(items), "duplicate field")
        return obj
    return json.loads(file.read_bytes(), object_pairs_hook=unique)


def sha(file):
    with file.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def save(file, value):
    with file.open("xb") as f:
        f.write((json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode())


def check_kit(kit, subject):
    for relative, expected in subject["install"].items():
        name = kit / relative
        require(not name.is_symlink() and name.resolve().is_relative_to(kit) and sha(name) == expected,
                "not the approved component " + relative)
    for tool in ("lexer", "parser", "resolver", "checker", "native", "lite", "codec", "runner", "bench"):
        require(tool + ".exe" in subject["install"], f"missing {tool} in stage record")


def tasks(kit, work):
    native, lite, checker = (kit / (key + ".exe") for key in ("native", "lite", "checker"))
    tools = kit / "toolchain"
    yield "numbers", "numbers/verify", ["-Checker", checker, "-Out", work / "numbers", "-SyntaxBin", kit,
                                        "-Native", native, "-Toolchain", tools]
    yield "native", "numeric-native/run", ["-Native", native, "-Toolchain", tools]
    yield "time", "time/verify", ["-Kit", kit]
    yield "random", "random/verify", ["-Kit", kit]
    yield "io", "io/verify", ["-Native", native, "-Source", ROOT]
    for profile in ("dev", "release"):
        yield "json-" + profile, "json/verify", ["-Lite", lite, "-Profile", profile]
    yield "codec", "codec/check", ["-Codec", kit / "codec.exe", "-Destination", work / "codec"]
    yield "codec-private", "codec/private", ["-Lite", lite, "-Destination", work / "codec-private"]
    yield "unit", "unit/verify", ["-Lite", lite, "-Compiler"]
    yield "runner", "runner/verify", ["-Kit", kit, "-Compiler", "-Coverage"]
    yield "properties", "property/core", ["-SDK", kit]
    yield "shrink", "property/runner", ["-SDK", kit]
    for profile in ("dev", "release"):
        yield "coverage-" + profile, "coverage/verify", ["-Lite", lite, "-Profile", profile]
    yield "agent", "agent/verify", ["-Lite", lite, "-Run", work.name, "-Scanner",
                                    ROOT / "selfhost/lite.toml", "-Native", "-Extended"]
    yield "rollback", "agent/recovery", ["-Lite", lite, "-Run", work.name + "-recovery"]
    yield "maintenance", "maintenance/verify", ["-Lite", lite, "-Run", work.name]
    yield "quality", "quality/verify", ["-Tool", lite, "-Kit", kit, "-Project", ROOT / "selfhost", "-Native"]
    yield "metadata", "metadata/verify", ["-Kit", kit, "-NativeKit", kit, "-Run", work.name]
    yield "knowledge", "knowledge/verify", ["-Kit", kit, "-Destination", work / "knowledge"]
    yield "docs", "doctest/verify", ["-Lite", lite, "-Destination", work / "docs"]


def execute(args):
    stage = args.stage.resolve(strict=True)
    raw = (stage / "record.json").read_bytes()
    require(digest(raw) == args.sha256, "stage digest mismatch")
    record = load(stage / "record.json")
    require(record["status"] == "complete" and record["audit"] is True and record["version"] == "0.8.0"
            and record["stage"] in ("C1", "C2", "C3", "Unpack"), "not an audited complete stage")
    kit = (args.kit or stage / "install").resolve(strict=True)
    check_kit(kit, record)
    pwsh = shutil.which("pwsh")
    require(pwsh, "PowerShell 7 missing")
    work = ROOT / "target/v08/G/suite" / uuid.uuid4().hex
    cases = list(tasks(kit, work))
    names = [row[0] for row in cases]
    chosen = args.only or names
    require(set(chosen) <= set(names) and len(set(chosen)) == len(chosen), f"unknown or duplicate test, choose {names}")
    if {"docs", "knowledge"}.intersection(chosen):
        require(args.kit and (kit / "SHA256SUMS").is_file(), "documentation checks require the unpacked kit")
    work.mkdir(parents=True)
    print(work, flush=True)
    child = os.environ.copy()
    child["LITE_TOOLCHAIN"] = str(kit / "toolchain")
    child["LITE_NATIVE"] = str(kit / "native.exe")
    for key in ("LITE_OPT", "LITE_LLC", "LITE_LLD", "LITE_LINK"):
        child.pop(key, None)
    commands = {}
    for name, path, extra in cases:
        if name in chosen:
            script = HERE / (path + ".ps1")
            commands[name] = {"script": str(script), "sha256": sha(script),
                              "argv": [pwsh, "-NoProfile", "-NonInteractive", "-File", str(script), *map(str, extra)]}
    plan = {"source": record["source"], "stage": record["stage"], "receipt": args.sha256,
            "kit": str(kit), "runner": sha(Path(__file__)), "host": sha(Path(pwsh)), "commands": commands,
            "omitted": sorted(set(names) - set(chosen))}
    save(work / "plan.json", plan)
    results = {}
    for name, task in commands.items():
        folder = work / ("raw-" + name)
        folder.mkdir()
        script = Path(task["script"])
        require(sha(script) == task["sha256"], f"judge changed before {name}")
        start = time.monotonic_ns()
        with (folder / "stdout").open("xb") as out, (folder / "stderr").open("xb") as err:
            proc = subprocess.run(task["argv"], cwd=ROOT, env=child, stdin=subprocess.DEVNULL, stdout=out, stderr=err)
        elapsed = time.monotonic_ns() - start
        result = {"exit": proc.returncode, "elapsed_ns": elapsed,
                  "stdout": sha(folder / "stdout"), "stderr": sha(folder / "stderr"),
                  "judge_unchanged": sha(script) == task["sha256"]}
        save(folder / "exit.json", result)
        results[name] = result
        print(name, proc.returncode, flush=True)
    check_kit(kit, record)
    failed = [key for key, row in results.items() if row["exit"] or not row["judge_unchanged"]]
    save(work / "result.json", {"plan": sha(work / "plan.json"), "results": results, "failed": failed,
                                "omitted": plan["omitted"]})
    return int(bool(failed))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("--kit", type=Path, help="matching unpacked installation with documentation")
    parser.add_argument("--only", nargs="+", help="run a named subset, record all omissions")
    sys.exit(execute(parser.parse_args()))
