"""External A60 public upper-bound judge. Keep the private variant independent."""
from pathlib import Path
import argparse
import json
import os
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "boot"))
from compare import check_actions, products, verified, digest, require, save, compare

CASES = [("-2147483649", 22), ("-2147483648", 17), ("0", 17), ("2147483646", 17),
         ("2147483647", 42), ("2147483648", 22), ("invalid", 3)]
EMITTER = "selfhost/src/backend/mir_builtin_numeric.lite"
INSTRUCTION = b"icmp sgt i{source} {input}, {MMaximum(to)}"


def command(cwd, name, args, env, code):
    proc = subprocess.run(args, cwd=cwd, env=env, capture_output=True,
                          stdin=subprocess.DEVNULL, timeout=180)
    (cwd / (name + ".out")).write_bytes(proc.stdout)
    (cwd / (name + ".err")).write_bytes(proc.stderr)
    save(cwd / (name + ".json"), dict(argv=list(map(str, args)), program=digest(Path(args[0])),
                                     exit=proc.returncode, expected=code))
    require(proc.returncode == code, f"{cwd}/{name}: expected {code}, got {proc.returncode}")
    return proc.stdout, proc.stderr


def exercise(stage, receipt, tool, changed, out):
    out.mkdir(parents=True)
    root = stage / "install"
    sample = HERE.parents[1] / "tests/v08/variant/boundary.lite"
    shutil.copyfile(sample, out / "main.lite")
    lock = stage / "child.lock"
    require(digest(lock) == receipt["childLock"], "wrong compiler lock")
    shutil.copyfile(lock, out / "lite.toolchain.lock")
    exe = root / (tool + ".exe")
    require(digest(exe) == receipt["install"][exe.name], "wrong compiler")
    env = {k: os.environ[k] for k in ("SystemRoot", "LIB") if k in os.environ}
    env.update(PATH=str(Path(env["SystemRoot"]) / "System32"), TEMP=str(out), TMP=str(out),
               LITE_TOOLCHAIN=str(root / "toolchain"))
    argv = [exe, "build", "main.lite", "--profile", "release", "--optimize", "speed", "--debug", "none",
            "--test-runtime", "--no-gc", "--linker", "lld", "--no-cache", "--locked",
            "--reproducible", "--json", "--json-version", "2"]
    stdout, stderr = command(out, "build", argv, env, 0)
    doc = json.loads(stdout)
    require(not stderr and doc["ok"] and doc["publication"] == "published"
            and doc["stage"] == "complete" and not doc["diagnostics"], "incomplete build")
    row = doc["outputs"][0] if "outputs" in doc else doc
    program = Path(row["output"]).resolve(strict=True)
    require(program.is_relative_to(out / ".lite") and program == Path(row["artifacts"]["exe"])
            and digest(program) == row["sha256"]["exe"], "foreign program")
    ir = Path(row["artifacts"]["ir"]).resolve(strict=True)
    require(ir.parent == program.parent and digest(ir) == row["sha256"]["ir"], "wrong IR")
    expected = b"sge" if changed else b"sgt"
    require(re.search(rb"icmp " + expected + rb" i64 [^,\n]+, 2147483647", ir.read_bytes()),
            "expected explicit bound in raw IR")
    counts = {}
    for i, (arg, code) in enumerate(CASES):
        expected = 22 if changed and arg == "2147483647" else code
        stdout, stderr = command(out, f"case-{i}", [program, arg], env, expected)
        stats = re.fullmatch(rb"lite:alloc calls=(\d+) live=0\r\n", stderr)
        require(not stdout and stats, "unexpected streams or live allocations: " + arg)
        counts[arg] = int(stats[1])
    return dict(program=digest(program), ir=digest(ir), allocations=counts)


def examine(args):
    chain, work = args.chain.resolve(), args.variation.resolve()
    manifest = verified(chain / "input.json", args.source)
    parent = verified(chain / "C2/record.json", args.parent)
    baseline = (chain / "S" / EMITTER).read_bytes()
    require(baseline.count(INSTRUCTION) == 1, "ambiguous mutation")
    expected = baseline.replace(INSTRUCTION, INSTRUCTION.replace(b"sgt", b"sge"))
    require((work / "S" / EMITTER).read_bytes() == expected, "unexpected source edit")
    changed = verified(work / "input.json", args.variant_source)
    modified = dict(manifest["files"])
    modified[EMITTER] = digest(work / "S" / EMITTER)
    require(changed == dict(manifest, files=modified), "extra source or configuration change")
    evidence = {}
    built = {}
    for name, stage, pin in (("C3", chain / "C3", args.base),
                             ("Variant", work / "Variant", args.changed),
                             ("Restore", work / "Restore", args.restored)):
        record = verified(stage / "record.json", pin)
        mutated = name == "Variant"
        require(record["stage"] == name and record["status"] == "complete" and record["audit"] is True
                and record["parent"] == args.parent and record["lock"] == parent["childLock"]
                and record["source"] == (args.variant_source if mutated else args.source), "wrong stage")
        check_actions(stage, record)
        built[name] = products(stage, record)
        evidence[name] = {}
        for compiler in ("lite", "native"):
            evidence[name][compiler] = exercise(stage, record, compiler, mutated, args.output / name / compiler)
    for tool in ("lite", "native"):
        require(digest(built["C3"][tool]["exe"]) != digest(built["Variant"][tool]["exe"]), "mutation not compiled")
        require(evidence["C3"][tool] == evidence["Restore"][tool], "restored execution differs")
        require(evidence["C3"][tool]["program"] != evidence["Variant"][tool]["program"], "program did not change")
        require(evidence["C3"][tool]["allocations"] == evidence["Variant"][tool]["allocations"], "resource change")
    for tool, items in built["C3"].items():
        for kind, file in items.items():
            if kind != "map":
                compare(file, built["Restore"][tool][kind])
    return evidence


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("chain", "variation", "output"):
        parser.add_argument(field, type=lambda s: Path(s).resolve())
    for field in ("source", "parent", "base", "variant-source", "changed", "restored"):
        parser.add_argument("--" + field, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True)
    save(args.output / "before.json", dict(original=args.source, variation=args.variant_source,
                                          cases=CASES, delta={"2147483647": 22}))
    try:
        save(args.output / "result.json", examine(args))
    except Exception as exc:
        save(args.output / "first-difference.json", dict(reason=str(exc)))
        raise
