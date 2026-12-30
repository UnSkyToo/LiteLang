"""A17. Reuse frozen fault inputs, manually specified coordinates and LLVM expectations."""
from pathlib import Path
import re
import shutil

from run import FLAGS, expect, streams
from v06_measure.common import ROOT, Failure, describe, file_info, require
from v06_debug import ENTRY, FAULTS, MODES, oracle, verify_build
from v06_measure.images import pe_info, sections
from v06_measure.workload import COUNTERS
from symbols import WrongPair, check


def behavior(suite, cwd, exe, phase):
    for n in (0, *FAULTS):
        row = suite.call(cwd, [exe, *(["x"] * n)], phase, timeout=10)
        expect(row, *oracle(n))
    return 1 + len(FAULTS)


def reject(record, reason, paths, sources, mode, linker):
    try:
        check(paths, sources, ENTRY, mode, linker)
    except WrongPair as exc:
        require(str(exc) == reason, "wrong failure reason")
        record.append(dict(rejected=reason, pdb=file_info(paths["pdb"]), sources=sources))
    else:
        raise Failure("accepted " + reason + " mismatch", "divergence", 1)


def pipeline(data, mode, linker, debug):
    if data["backend"] == "selfhost":
        require([p["result"] for p in data["phases"]] == ["rebuilt"] * 3,
                "unexpected cache usage")
        data = data | {"phases": data["commands"]}
    return verify_build(data, mode, linker, debug == "lines")


def probe(suite, root, source, linker):
    records = []
    for enabled in (False, True):
        cwd = root / ("probe" if enabled else "ordinary")
        cwd.mkdir()
        (cwd / "batch.lite").write_bytes(source)
        suite.lock(cwd, linker)
        flags = [linker if f == "lld" else f for f in FLAGS] + ["--no-cache"]
        if enabled:
            flags.append("--test-runtime")
        data, paths, build = suite.build(cwd, "batch.lite", flags, "probe-build")
        pipeline(data, "speed", linker, "none")
        row = suite.call(cwd, [paths["exe"]], "probe" if enabled else "ordinary",
                         probe=enabled, timeout=10)
        if enabled:
            exit_code, output, error = streams(row)
            match = re.fullmatch(COUNTERS, error)
            require(exit_code == 42 and not output and match, "probe behavior or missing counters")
            counts = dict(zip(("copy_bytes", "list_copies", "retains", "releases",
                               "alloc_calls", "live"), map(int, match.groups())))
            require(counts["alloc_calls"] > 0 and counts["live"] == 0, "probe allocation balance")
            row["counters"] = counts
        else:
            expect(row, 42)
        records.append(dict(probe=enabled, build=build["index"], run=row["index"],
                            exe=build["files"]["exe"], counters=row.get("counters")))
    require(records[0]["exe"]["sha256"] != records[1]["exe"]["sha256"], "identical runtime builds")
    return records


def mutation(suite, root, ordinary, linker):
    # Isolate an erroneous optimizer output. Never change the source or published IR.
    cwd = root / "mutant"
    cwd.mkdir()
    build = suite.report["commands"][ordinary["build"]]
    ir = Path(build["files"]["ir"]["path"])
    shutil.copyfile(ir, cwd / "program.ll")
    tools = Path(suite.env["LITE_TOOLCHAIN"])
    opt = tools / "bin/opt.exe"
    llc = tools / "bin/llc.exe"
    link = tools / "bin/lld-link.exe" if linker == "lld" else Path(suite.env["LITE_LINK"])
    expect(suite.call(cwd, [opt, "-S", "-passes=verify,default<O2>,verify", "program.ll",
                            "-o", "optimized.ll"], "repeat-opt"), 0)
    original = (cwd / "optimized.ll").read_bytes()
    mutant, count = re.subn(rb"(?m)^  ret i32 [^,\r\n]+", b"  ret i32 22", original)
    require(count == 1 and original != mutant, "expected one optimized integer return")
    result = dict(input=file_info(ir), original=describe(original), mutant=describe(mutant))
    for name, data in [("correct", original), ("incorrect", mutant)]:
        folder = cwd / name
        folder.mkdir()
        (folder / "verified.ll").write_bytes(data)
        expect(suite.call(folder, [llc, "-filetype=obj", "-mtriple=x86_64-pc-windows-msvc",
                                   "-mcpu=x86-64", "-O=2", "verified.ll", "-o", "program.obj"],
                          "control-llc"), 0)
        expect(suite.call(folder, [link, "/NOLOGO", "/WX", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE",
                                   "/STACK:67108864", "/INCREMENTAL:NO", "/OPT:REF", "/OPT:ICF",
                                   "/OUT:program.exe", "/MAP:program.map", "/Brepro", "program.obj",
                                   tools / "lib/lite_rt.lib", "libcmt.lib", "kernel32.lib"],
                          "control-link"), 0)
        row = suite.call(folder, [folder / "program.exe"], "behavior-control", timeout=10)
        expect(row, 42 if name == "correct" else 22)
        result[name] = dict(run=row["index"], exe=file_info(folder / "program.exe"))
    try:
        expect(dict(row), 42)
    except Failure as error:
        require(error.status == "divergence", "wrong mutation failure")
        return dict(result, rejection=str(error))
    raise Failure("accepted optimizer behavior change")


def matrix(suite, source):
    report = suite.report
    fixtures = ROOT / "tests/v06/debug"
    inputs = {ENTRY if n == "main.lite" else n:
              (fixtures / n).read_text("utf8").replace("\n", "\r\n").encode()
              for n in ("main.lite", "left.lite", "right.lite")}
    expected = {k: describe(v)["sha256"] for k, v in inputs.items()}
    report.update(sources=expected, builds=[], runs=0, rejected=[], probes={}, mutations={})
    first_ir = {}
    for linker in ("lld", "msvc"):
        root = suite.root / linker
        root.mkdir()
        pairs = {}
        for mode, (profile, _, _) in MODES.items():
            for debug in ("lines", "none"):
                cwd = root / f"{mode}-{debug}"
                cwd.mkdir()
                for name, raw in inputs.items():
                    (cwd / name).write_bytes(raw)
                lock = suite.lock(cwd, linker)
                flags = ["--profile", profile, "--optimize", mode, "--linker", linker,
                         "--debug", debug, "--no-gc", "--locked", "--no-cache", "--why"]
                data, files, row = suite.build(cwd, ENTRY, flags, "matrix")
                build = pipeline(data, mode, linker, debug)
                report["builds"].append(build)
                build.update(command=row["index"], files=row["files"], mode=mode)
                ir = files["ir"].read_bytes()
                require(first_ir.setdefault(debug, ir) == ir, "input IR changed across modes")
                require((b"!llvm.dbg.cu" in ir) == (debug == "lines"), "IR debug policy")
                obj = sections(files["object"].read_bytes())
                require(any(s["name"] == ".debug$S" for s in obj) == (debug == "lines"),
                        "COFF debug policy")
                if debug == "lines":
                    build["decoded"] = check(files, expected, ENTRY, mode, linker)
                    pairs[mode] = files
                    report["runs"] += behavior(suite, cwd, files["exe"], "with-symbols")
                else:
                    require("pdb" not in data["artifacts"] and
                            "pdb" not in pe_info(files["exe"].read_bytes()), "unexpected RSDS")
                standalone = cwd / "standalone"
                standalone.mkdir()
                copy = standalone / "standalone.exe"
                shutil.copyfile(files["exe"], copy)
                require(file_info(copy)["sha256"] == row["files"]["exe"]["sha256"], "standalone copy")
                report["runs"] += behavior(suite, standalone, copy, "standalone")
                require((cwd / "lite.toolchain.lock").read_bytes() == lock and
                        all((cwd / name).read_bytes() == raw for name, raw in inputs.items()),
                        "lock or source changed")
        wrong_source = root / ENTRY
        wrong_source.write_bytes(inputs[ENTRY].replace(b"return 98;", b"return 97;"))
        wrong = expected | {ENTRY: file_info(wrong_source)["sha256"]}
        for mode, files in pairs.items():
            other = "fast-build" if mode != "fast-build" else "speed"
            reject(report["rejected"], "PDB identity", files | {"pdb": pairs[other]["pdb"]},
                   expected, mode, linker)
            reject(report["rejected"], "source checksum", files, wrong, mode, linker)
        report["probes"][linker] = probe(suite, root, source, linker)
        report["mutations"][linker] = mutation(suite, root, report["probes"][linker][0], linker)
    require(report["runs"] == 324 and len(report["rejected"]) == 12, "incomplete matrix")
