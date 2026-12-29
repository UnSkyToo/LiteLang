"""A25 Windows x64. Run after setup-llvm.ps1, setup-runtime.ps1 and a seed build.

python -I tools/v06_debug.py --seed target/debug/lite.exe --json
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from v06_measure.common import (Failure, ROOT, artifacts, compiler, describe, execute,
                                file_info, materialize, require, result, run)
from v06_measure.images import map_info, pe_info, sections

ENTRY = "中文𐐀.lite"
MODES = {
    "fast-build": ("dev", "verify,verify", 0),
    "speed": ("release", "verify,default<O2>,verify", 2),
    "size": ("release", "verify,default<Oz>,verify", 2),
}
# Number of x arguments -> (line, scalar column, reason). Coordinates are
# handwritten, independent of the AST, emitted site constants and PDB.
FAULTS = {
    1: (9, 22, "integer overflow"),
    2: (11, 26, "integer overflow"),
    3: (12, 26, "integer overflow"),
    4: (13, 26, "integer overflow"),
    5: (14, 26, "integer overflow"),
    6: (15, 26, "division by zero"),
    7: (16, 26, "division by zero"),
    8: (17, 26, "list index out of bounds: index=8 length=2"),
    9: (18, 26, "list index out of bounds: index=9 length=1"),
    10: (19, 27, "byte index out of bounds"),
    11: (20, 27, "not a UTF-8 scalar boundary"),
    12: (21, 27, "invalid UTF-8 byte range"),
    13: (22, 27, "invalid UTF-8 byte range"),
    14: (23, 27, "list range out of bounds: start=1 end=14 length=2"),
    15: (24, 27, "integer overflow"),
    16: (25, 27, "byte index out of bounds"),
    17: (26, 27, "list index out of bounds: index=-17 length=2"),
}


def oracle(n):
    stdout = "left\nright\n"
    if not n:
        return 42, (stdout + "safe\nafter\n").encode(), b""
    if n == 1:
        stdout += "中𐐀\n"
    line, col, reason = FAULTS[n]
    return 1, stdout.encode(), f"lite: {ENTRY}:{line}:{col}: {reason}\r\n".encode()


def behavior(report, directory, exe, label):
    for n in (0, *FAULTS):
        expected = oracle(n)
        row = run(report, directory, [exe, *(["x"] * n)], phase=label, timeout=10)
        actual = (row["exit"], Path(row["stdout"]).read_bytes(), Path(row["stderr"]).read_bytes())
        row["expected"] = [expected[0], expected[1].decode(), expected[2].decode()]
        if actual != expected:
            report["first_difference"] = dict(command=row["index"], n=n,
                                              expected=repr(expected), actual=repr(actual))
            raise Failure(f"{label}: input {n}", "divergence", 1)
    return 1 + len(FAULTS)


def tool(report, folder, argv, stdin=None):
    row = run(report, folder, argv, stdin=stdin, phase="symbols", timeout=60)
    require(not row["exit"] and not Path(row["stderr"]).read_bytes(),
            f"symbol tool failed at command {row['index']}")
    return Path(row["stdout"]).read_bytes()


class WrongPdb(Failure):
    pass


def pair(report, paths, pdbutil, linker, sources):
    pe = pe_info(paths["exe"].read_bytes())
    pdb = paths["pdb"]
    require(pe["pdb_name"] == pdb.name, "unexpected PDB path")
    raw_map = paths["map"].read_bytes()
    mapping = map_info(raw_map, pe)
    # LLD 20.1.8 /Brepro emits zero in the map, a content hash in the PE
    # timestamp and an IMAGE_DEBUG_TYPE_REPRO record in the image.
    if linker == "lld" and b"Timestamp is 00000000 (Repro mode)" in raw_map:
        require(mapping["timestamp"] == 0 and any(row["kind"] == 16 for row in pe["debug"])
                and mapping["entry"] == pe["entry"] and mapping["image_base"] == pe["image_base"],
                "LLD reproducible map/image mismatch")
    else:
        require(mapping["matches"], "wrong link map")
    raw = tool(report, pdb.parent, [pdbutil, "dump", "-summary", "-files", "-modi=0", pdb.name])
    text = raw.decode("utf-8")
    guid = re.findall(r"GUID: \{([0-9a-fA-F-]+)\}", text)
    age = re.findall(r"Age: (\d+)", text)
    require(len(guid) == len(age) == 1, "missing or ambiguous PDB identity")
    identity = dict(guid=guid[0].lower(), age=int(age[0]))
    if pe.get("pdb") != identity:
        raise WrongPdb(f"{pe.get('pdb')} != {identity}")
    files = re.findall(r"\(SHA-256: ([0-9a-fA-F]+)\) (.+)", text)
    require({Path(name.strip()).name: digest.lower() for digest, name in files}
            == {k: v["sha256"] for k, v in sources.items()}, "PDB source mismatch")
    return pe


def addresses(report, directory, paths, mode, linker, symbolizer):
    pe = pair(report, paths, symbolizer.with_name("llvm-pdbutil.exe"), linker, report["sources"])
    require(paths["exe"].parent == paths["pdb"].parent, "PDB is not beside executable")
    # Sample the program's actual .text range recorded in the link map.
    # Do not use PDB line entries to select the addresses we check.
    matches = re.findall(rb"^\s*([0-9a-f]+):([0-9a-f]+)\s+([0-9a-f]+)H\s+\.text\s+CODE\s*$",
                         paths["map"].read_bytes(), re.M | re.I)
    require(len(matches) == 1, "missing or ambiguous .text in link map")
    segment, offset, size = [int(v, 16) for v in matches[0]]
    require(1 <= segment <= len(pe["sections"]), "invalid mapped segment")
    section = pe["sections"][segment - 1]
    require(section["name"] == ".text" and 0 < size <= 65536 and offset + size <= section["raw"],
            "invalid mapped program size")
    text = [s["raw"] for s in sections(paths["object"].read_bytes()) if s["name"] == ".text"]
    # MSVC includes the padding before .text$mn in the .text map entry.
    require(len(text) == 1 and size == ((text[0] + 15) & ~15 if linker == "msvc" else text[0]),
            "object/map program size mismatch")
    start = section["rva"] + offset
    queries = directory / "addresses.txt"
    rvas = range(start, start + text[0], 2)
    queries.write_bytes("".join(f"{rva:#x}\n" for rva in rvas).encode())
    output = tool(report, paths["exe"].parent, [
        symbolizer, "--obj=" + paths["exe"].name, "--relative-address", "--inlines",
        "--output-style=JSON"], queries)
    wanted = {("left.lite", 2): "F.left$Step", ("right.lite", 2): "F.right$Step",
              (ENTRY, 9): "F.Run", (ENTRY, 35): "wmain"}
    hits = {}
    inlined = set()
    for rva, raw in zip(rvas, output.splitlines(), strict=True):
        row = json.loads(raw)
        require(int(row["Address"], 16) == rva, "symbolizer address mismatch")
        frames = row["Symbol"]
        frame = frames[0]
        key = Path(frame["FileName"]).name, frame["Line"]
        fn = frame["FunctionName"]
        if wanted.get(key) != fn:
            continue
        if mode == "fast-build" and fn == "F.Run" and frame["Column"] != 22:
            continue
        if len(frames) > 1 and key[0] in ("left.lite", "right.lite"):
            parent = frames[1]
            require(parent["FunctionName"] == "F.Main" and parent["Line"] == 36
                    and Path(parent["FileName"]).name == ENTRY, "wrong inline caller")
            inlined.add(fn)
        hits.setdefault(fn, row)
    require(len(hits) == len(wanted), f"{mode}: missing address evidence {set(wanted.values()) - hits.keys()}")
    if mode != "fast-build":
        require(len(inlined) == 2, f"{mode}: missing inline sites")
    return dict(identity=pe["pdb"], samples=len(rvas), hits=hits, inline=sorted(inlined),
                variables="unavailable")


def verify_build(data, mode, linker, symbols):
    profile, pipeline, level = MODES[mode]
    if data["backend"] == "selfhost":
        config = data["config"]
        require(config["locked"] and config["profile"] == profile and config["optimize"] == mode
                and config["debug"] == ("lines" if symbols else "none")
                and config["linker"] == linker and data["cache"] == "disabled", "wrong native configuration")
        phases = data["phases"]
        require([r["stage"] for r in phases] == ["opt", "llc", "link"]
                and all(r["exit"] == 0 for r in phases), "unexpected native phases")
        opt, llc, link = phases
        require("-passes=" + pipeline in opt["argv"] and f"-O={level}" in llc["argv"],
                "unexpected native LLVM pipeline")
        require(("/DEBUG:FULL" in link["argv"]) == symbols, "unexpected native symbol policy")
        require(Path(link["executable"]).name.lower() == {"msvc": "link.exe", "lld": "lld-link.exe"}[linker],
                "unexpected native linker")
        return dict(pipeline=pipeline, machine_level=level, linker=linker, symbols=symbols)
    config = data["configuration"]
    require(data["locked"] and config["profile"] == profile and config["optimize"] == mode
            and config["debug"] == ("lines" if symbols else "none"), "wrong build configuration")
    stages = {row["phase"]: row for row in data["phases"]}
    for stage in ("emit", "object", "link"):
        row = stages[stage]
        require(row["result"] == "rebuilt" and row["reason"] == "disabled", f"cached {stage}")
    obj = stages["object"]["evidence"]
    link = stages["link"]["evidence"]["link"]
    require(obj["pipeline"] == pipeline and obj["machine_level"] == level
            and "-passes=" + pipeline in obj["opt"]["argv"] and f"-O={level}" in obj["llc"]["argv"],
            "unexpected LLVM pipeline")
    require(("/DEBUG:FULL" in link["argv"]) == symbols, "unexpected symbol policy")
    kit = data["tools"]["base"]
    require(kit["llvm"] == "20.1.8" and kit["linker"] == linker, "wrong toolchain")
    require(Path(link["tool"]).name.lower() == {"msvc": "link.exe", "lld": "lld-link.exe"}[linker],
            "unexpected linker")
    return dict(pipeline=pipeline, machine_level=level, linker=linker, symbols=symbols)


def folded_entry(report, work, exe, linker, symbolizer):
    # O2 can eliminate every call, including F.Main. Check that the sole
    # return instruction in the CRT entry still yields a real CodeView line.
    source = work / "add.lite"
    shutil.copyfile(ROOT / "examples/add.lite", source)
    row = run(report, work, [exe, "build", source.name, "--profile", "release", "--linker", linker,
                             "--debug", "lines", "--no-gc", "--locked", "--no-cache", "--why",
                             "--json", "--json-version", "2"], phase="folded")
    data = result(row, report["backend"])
    check = verify_build(data, "speed", linker, True)
    paths = artifacts(work, data, ("ir", "object", "exe", "map", "pdb"))
    pe = pair(report, paths, symbolizer.with_name("llvm-pdbutil.exe"), linker,
              {source.name: file_info(source)})
    va = re.findall(rb"^\s*\w+:\w+\s+main\s+([0-9a-fA-F]+)\s", paths["map"].read_bytes(), re.M)
    require(len(va) == 1, "missing or ambiguous CRT entry")
    rva = int(va[0], 16) - pe["image_base"]
    hit = json.loads(tool(report, paths["exe"].parent, [
        symbolizer, "--obj=" + paths["exe"].name, "--relative-address", "--output-style=JSON",
        hex(rva)]))[0]
    frame = hit["Symbol"][0]
    require(int(hit["Address"], 16) == rva and frame["FunctionName"] == "main"
            and Path(frame["FileName"]).name == source.name and frame["Line"] == 2,
            "folded return lost its source")
    trial = run(report, work, [paths["exe"]], phase="folded-run", timeout=10)
    require(trial["exit"] == 42 and not Path(trial["stdout"]).read_bytes()
            and not Path(trial["stderr"]).read_bytes(), "folded entry behavior")
    report.setdefault("folded", []).append(dict(check, command=row["index"], hit=hit, identity=pe["pdb"]))


def main(args, base, report):
    exe = Path(os.environ.get("LITE_VERIFY_SEED", ""))
    require(exe.is_absolute() and exe.is_file(), "pass --seed or set LITE_VERIFY_SEED")
    seed = file_info(exe)
    locker = exe
    report["backend"] = "selfhost" if args.native else "seed"
    if args.native:
        exe = args.native.resolve(strict=True)
        os.environ["LITE_NATIVE"] = os.environ["LITE_VERIFY_NATIVE"] = str(exe)
    directory = args.llvm_tools.resolve()
    symbolizer = directory / "llvm-symbolizer.exe"
    pdbutil = directory / "llvm-pdbutil.exe"
    for binary in (symbolizer, pdbutil):
        version = tool(report, base, [binary, "--version"])
        require(b"LLVM version 20.1.8" in version, f"wrong {binary.name} version")
        report[binary.name] = file_info(binary)
    fixtures = ROOT / "tests/v06/debug"
    sources = {}
    for name in ("main.lite", "left.lite", "right.lite"):
        raw = (fixtures / name).read_text(encoding="utf-8")
        sources[ENTRY if name == "main.lite" else name] = raw.replace("\n", "\r\n").encode()
    report.update(sources={k: describe(v) for k, v in sources.items()}, builds=[], runs=0)
    first_ir = {}
    for linker in ("msvc", "lld"):
        work = base / linker
        materialize(work, sources)
        lock = run(report, work, [locker, "toolchain", "lock", "--linker", linker, "--json"], phase="lock")
        require(lock["exit"] == 0, "toolchain lock failed")
        compiler(report, "seed", (work / "lite.toolchain.lock").read_bytes())
        if args.native:
            compiler(report, "selfhost", (work / "lite.toolchain.lock").read_bytes())
        require(seed == file_info(locker), "seed identity changed")
        candidate = file_info(exe)
        before = file_info(work / "lite.toolchain.lock")
        folded_entry(report, work, exe, linker, symbolizer)
        pairs = {}
        for mode, (profile, _, _) in MODES.items():
            for debug in ("lines", "none"):
                symbols = debug == "lines"
                folder = work / f"{mode}-{debug}"
                folder.mkdir()
                argv = [exe, "build", ENTRY, "--profile", profile, "--optimize", mode, "--linker", linker,
                        "--debug", debug, "--no-gc", "--locked", "--no-cache", "--why", "--json",
                        "--json-version", "2"]
                row = run(report, work, argv, phase="build")
                data = result(row, report["backend"])
                check = verify_build(data, mode, linker, symbols)
                report["builds"].append(check)
                check.update(command=row["index"], lock=before)
                keys = ["ir", "object", "exe", "map"] + (["pdb"] if symbols else [])
                paths = artifacts(work, data, keys)
                check["files"] = {k: file_info(p) for k, p in paths.items()}
                ir = paths["ir"].read_bytes()
                require((b"!llvm.dbg.cu" in ir) == symbols, "IR debug mode mismatch")
                require(first_ir.setdefault(debug, ir) == ir, "input IR changed between profiles")
                coff = sections(paths["object"].read_bytes())
                require(any(s["name"] == ".debug$S" for s in coff) == symbols, "COFF debug mismatch")
                if symbols:
                    check["addresses"] = addresses(report, folder, paths, mode, linker, symbolizer)
                    pairs[mode] = (paths, check)
                    report["runs"] += behavior(report, work, paths["exe"], "with-pdb")
                else:
                    require("pdb" not in data["artifacts"] and "pdb" not in pe_info(paths["exe"].read_bytes()),
                            "debug none unexpectedly published symbols")
                # Never move a published artifact. Run the exact image on its own.
                standalone = folder / "program.exe"
                shutil.copyfile(paths["exe"], standalone)
                require(file_info(standalone)["sha256"] == check["files"]["exe"]["sha256"]
                        and not standalone.with_suffix(".pdb").exists(), "bad standalone image")
                report["runs"] += behavior(report, folder, standalone, "without-pdb")
        # O2 and Oz may emit identical code and therefore have matching
        # reproducible GUIDs. Cross-pair the fast and optimized images.
        for mode, (paths, check) in pairs.items():
            other = "speed" if mode == "fast-build" else "fast-build"
            wrong = pairs[other][0]["pdb"]
            require(pairs[other][1]["addresses"]["identity"] != check["addresses"]["identity"],
                    "the wrong-PDB control needs a distinct identity")
            try:
                pair(report, dict(paths, pdb=wrong), pdbutil, linker, report["sources"])
            except WrongPdb as error:
                check["rejected_pdb"] = dict(path=str(wrong), mismatch=str(error))
            else:
                raise Failure("accepted an incompatible PDB")
        require(file_info(work / "lite.toolchain.lock") == before and seed == file_info(locker)
                and candidate == file_info(exe), "toolchain lock or compiler changed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=Path)
    parser.add_argument("--native", type=Path, help="test the independent driver with locks from the seed")
    parser.add_argument("--llvm-tools", type=Path, default=ROOT / "target/v06/llvm/extract")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.seed:
        os.environ["LITE_VERIFY_SEED"] = str(args.seed.resolve())
    os.environ.setdefault("LITE_VERIFY_ROOT", str(ROOT / "target/v06/debug"))
    sys.exit(execute("debug", args, main))
