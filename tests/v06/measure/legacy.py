"""Optional real old-compiler control. Requires x64 MSVC LIB plus --link path."""
import argparse
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools"))
from v06_measure.common import compiler, execute, file_info, materialize, require, result, run
from v06_measure.workload import cases, launch, sources
from v06_repro import archive, compare, inspect_pair


def experiment(args, base, report):
    tools = compiler(report, "old")
    files, inputs = sources(), cases(base, report)
    report.update(comparisons=[], matches=[], legacy=[], linker=file_info(args.link),
                  scope="v0.5.0 control with separate MSVC relink, not locked A30")
    groups = []
    for i, name in enumerate(("a", "第二 目录")):
        folder = base / name
        order = materialize(folder, files, reverse=bool(i))
        row = run(report, folder, [tools, "build", "--project", "lite.toml", "--target", "lexer",
                                   "--json", "--no-gc"], phase="old", creation_order=order)
        result(row, "old")
        built = folder / ".lite/lexer"
        launch(report, "old", built / "lexer.exe", inputs["run"], "legacy", i)
        paths = {key: built / ("program." + ext) for key, ext in
                 zip(("ir", "object", "exe", "map", "pdb"), ("ll", "obj", "exe", "map", "pdb"))}
        # Keep original program.map and lexer.exe intact.
        paths["map"] = built / "relinked.map"
        link = run(report, built, [args.link, "/NOLOGO", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE",
                   "/STACK:67108864", "/INCREMENTAL:NO", "/OPT:REF", "/OPT:ICF", "/Brepro",
                   "/DEBUG:FULL", "/PDB:program.pdb", "/PDBALTPATH:program.pdb",
                   "/MAP:relinked.map", "/OUT:program.exe", "program.obj", "core.obj", "io.obj",
                   "kernel32.lib"], phase="link")
        require(link["exit"] == 0, "MSVC /Brepro failed")
        launch(report, "old", paths["exe"], inputs["run"], "relinked", i)
        group = {"lexer": paths}
        groups.append((group, archive(folder / "programs.zip", group)))
    for name, kind in (("lexer.exe", "exe"), ("program.map", "map"),
                       ("core.obj", "object"), ("io.obj", "object")):
        left, right = (g["lexer"]["exe"].parent / name for g, _ in groups)
        report["legacy"].append(compare(left, right, kind))
    inspect_pair(report, "legacy_relink", *groups)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--link", type=Path, required=True)
    parser.add_argument("--json", action="store_true")
    sys.exit(execute("legacy", parser.parse_args(), experiment))
