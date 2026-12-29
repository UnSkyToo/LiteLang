"""A34. Rotate the same frozen lexer sources through old, seed and selfhost builds."""
import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import shutil
from statistics import median
import sys
import zipfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from v06_measure.common import (ENGINES, LOCK, NEW_FLAGS, ROOT, artifacts, check_identity, compiler,
                                describe, execute, file_info, materialize, release_config, require,
                                result, run, runtime_path)
from v06_measure.images import companions, pe_info, sections
from v06_measure.workload import SCAN, cases, edit, launch, sources


def distribution(values):
    mid = median(values)
    return dict(n=len(values), median=mid, min=min(values), max=max(values),
                mad=median(abs(v-mid) for v in values), samples=values)


def summarize(commands):
    groups = defaultdict(lambda: defaultdict(list))
    for row in commands:
        if row.get("iteration", 0) <= 0 or row["phase"] not in (
                "cold", "repeat", "incremental", "startup", "run", "relink"):
            continue
        stats = groups[row["engine"] + "." + row["phase"]]
        for key in ("wall_ns", "peak_working_set_bytes"):
            require(row.get(key, 0) > 0, f"missing {key} for sample {row['index']}")
            stats[key].append(row[key])
        for key, value in row.get("timings", {}).items():
            if key.endswith("_us") and isinstance(value, int):
                stats["driver_" + key].append(value)
        for event in row.get("stages", []):
            if "elapsed_us" in event:
                stats[(event.get("phase") or event["stage"]) + "_us"].append(event["elapsed_us"])
    return {group: {metric: distribution(values) for metric, values in stats.items()}
            for group, stats in groups.items()}


def package_info(path, identities):
    with zipfile.ZipFile(path) as archive:
        names = {info.filename: info.file_size for info in archive.infolist()}
        require(len(names) == len(archive.infolist()), "duplicate developer package entries")
        for name, record in identities.items():
            require(name in names and describe(archive.read(name))["sha256"] == record["sha256"],
                    f"missing or different {name} in {path}")
        return dict(**file_info(path), uncompressed_bytes=sum(names.values()),
                    executables={k: v for k, v in names.items() if k.endswith(".exe")})


def build_files(folder, engine, data):
    if engine == "old":
        root = folder / ".lite/lexer"
        return dict(exe=root / "lexer.exe", ir=root / "program.ll", object=root / "program.obj",
                    map=root / "program.map", instances=root / "instances.json")
    return artifacts(folder, data, ("exe", "ir", "object", "instances", "map", "pdb"))


def sizes(paths):
    files = {k: file_info(p) for k, p in paths.items()}
    instances = json.loads(paths["instances"].read_bytes())
    mir = None
    if isinstance(instances, dict):
        mir = instances["mir"]
        require(mir["verified"] is True and mir["bodies"] > 0, "missing MIR verification")
        instances = instances["instances"]
    require(isinstance(instances, list) and instances, "missing instance records")
    if "pdb" in paths:
        matches = companions(paths)
        require(matches["pdb_matches"] and matches["map"]["matches"], "mismatched PDB or map")
        pe = matches["pe"]
    else:
        pe = pe_info(paths["exe"].read_bytes())
    obj = sections(paths["object"].read_bytes())
    return dict(files=files, instance_count=len(instances), imports=pe["imports"],
                pe_text_raw_bytes=sum(s["raw"] for s in pe["sections"] if s["name"] == ".text"),
                coff_text_raw_bytes=sum(s["raw"] for s in obj if s["name"].startswith(".text")),
                pdb=pe.get("pdb"), mir=mir)


def stages(data, engine, phase):
    if engine == "old":
        return dict(cache="no artifact cache", timings={}, stages=[])
    events = data["phases"]
    if engine == "seed":
        require(data["cache"]["enabled"] is True, "seed benchmark needs enabled cache")
        require([e["phase"] for e in events] == ["emit", "object", "link"], "missing build stage")
        for event in events:
            expected = "hit" if phase == "repeat" else "rebuilt"
            require(event["result"] == expected, f"{phase} {event['phase']} expected {expected}")
    else:
        require(data["cache"] == "disabled" and [e["stage"] for e in events] == ["opt", "llc", "link"]
                and all(e["exit"] == 0 for e in events), "incomplete selfhost execution")
    return dict(cache=data["cache"], timings=data.get("timings", {}),
                stages=[{k: e[k] for k in ("phase", "stage", "result", "exit", "reason", "elapsed_us", "key") if k in e}
                        for e in events])


def build(report, engine, tool, folder, phase, iteration):
    args = [tool, "build", "--project", folder / "lite.toml", "--target", "lexer", "--no-gc", "--json"]
    if engine != "old":
        args.extend(NEW_FLAGS)
    if engine == "seed":
        args.extend(["--timings", "--reproducible"])
    if engine == "selfhost":
        args.extend(["--no-cache", "--reproducible"])
    if phase == "instrument":
        args.append("--test-runtime")
    row = run(report, folder, args, engine=engine, phase=phase, iteration=iteration)
    data = result(row, engine)
    if engine != "old":
        config = release_config(data, engine, probe=phase == "instrument")
        require(config["no_gc"] is True and config["optimize"] == "speed", "wrong benchmark policy")
        row["configuration"] = config
    row.update(stages(data, engine, phase))
    paths = build_files(folder, engine, data)
    row["image"] = sizes(paths)
    return paths


def mir_size(report, tool, folder):
    row = run(report, folder, [tool, "build", "--project", folder / "lite.toml", "--target", "lexer",
                               "--no-gc", "--json", *NEW_FLAGS, "--emit", "mir", "--no-cache"],
              engine="selfhost", phase="mir")
    data = result(row, "selfhost")
    path = artifacts(folder, data, ["mir"])["mir"]
    bodies = json.loads(path.read_bytes())["bodies"]
    require(isinstance(bodies, list) and bodies, "empty MIR")
    counts = dict(bodies=len(bodies), blocks=sum(len(b["blocks"]) for b in bodies),
                  locals=sum(len(b["locals"]) for b in bodies),
                  instructions=sum(len(b["code"]) for b in bodies))
    report["mir"] = dict(**file_info(path), **counts)
    for sample in report["commands"]:
        if sample.get("engine") == "selfhost" and sample["phase"] in ("cold", "repeat"):
            require(all(sample["image"]["mir"][k] == v for k, v in counts.items()),
                    "emitted MIR does not match the measured image manifest")


def relink(report, folder, engine, tool, paths, iteration, check):
    """Measure a stand-alone MSVC invocation. Never publish over compiler outputs."""
    folder.mkdir(parents=True)
    args = [report["linker"]["path"], "/NOLOGO", "/MACHINE:X64", "/SUBSYSTEM:CONSOLE",
            "/STACK:67108864", "/INCREMENTAL:NO", "/OPT:REF", "/OPT:ICF", "/Brepro",
            "/OUT:program.exe", "/MAP:program.map"]
    if engine == "old":
        libs = [paths["object"].parent / name for name in ("core.obj", "io.obj")]
    else:
        args.extend(["/DEBUG:FULL", "/PDB:program.pdb", "/PDBALTPATH:program.pdb"])
        libs = [runtime_path(tool)]
        values = check_identity((paths["project"] / LOCK).read_bytes(), engine,
                                report["compilers"][engine]["sha256"])
        require(values["link"] == report["linker"]["sha256"] and
                values["rt"] == file_info(libs[0])["sha256"], "standalone link inputs changed")
    args.extend([paths["object"], *libs, "libcmt.lib", "kernel32.lib"])
    row = run(report, folder, args, phase="relink", engine=engine, iteration=iteration)
    require(row["exit"] == 0, "standalone MSVC link failed")
    row["linked"] = file_info(folder / "program.exe")
    launch(report, engine, folder / "program.exe", check, "validate_relink", iteration)


def rotate(order, iteration):
    shift = iteration % len(order)
    return order[shift:] + order[:shift]


def benchmark(args, base, report):
    order = args.backends
    require(len(order) == len(set(order)), "duplicate backend")
    require(min(args.builds, args.runs) >= 1, "sample counts must be positive")
    report.update(builds=args.builds, runs=args.runs, backends=order, warmups=1,
                  notes=[
                      "Cold uses a fresh project per iteration. OS file caches are not cleared.",
                      "Repeat reuses the project. Only seed must report artifact hits.",
                      "Incremental changes one scanner byte and preserves size and mtime.",
                      "All wall times include process creation and regular-file IO. Startup uses empty stdin.",
                      "Run includes startup. No subtraction or speed ranking. MAD is median absolute deviation.",
                      "Peak working set covers the invoked process, not its children. Stage times are not additive.",
                      "Old uses bundled llvmlite with the current Python, no module passes, machine level 2 and C at build time.",
                      "Both candidates use release O2/2, reproducible linking and lines.",
                      "Only seed exposes cache timings. MIR is a separate selfhost emission. Probes are untimed in summaries.",
                      "Relink, when configured, is a separate MSVC /Brepro run on each cold object, not driver time.",
                  ])
    files = sources()
    report["inputs"] = {name: describe(data) for name, data in files.items()}
    materialize(base / "original", files)
    if any(e != "old" for e in order):
        lock = args.project.resolve().with_name(LOCK)
        files[LOCK] = lock.read_bytes()
        report["lock"] = file_info(lock)
    inputs = cases(base, report)
    tools = {engine: compiler(report, engine, files.get(LOCK)) for engine in order}
    if "LITE_LINK" in os.environ and os.environ.get("LIB"):
        link = Path(os.environ["LITE_LINK"])
        require(link.is_absolute(), "LITE_LINK must be absolute")
        report["linker"] = file_info(link)
    packages = report["packages"] = {}
    if "old" in order:
        packages["old"] = package_info(ROOT / "dist/lite-0.5.0-windows-x64.zip",
                                       {"lite.exe": report["compilers"]["old"]})
    images = {}
    for i in range(args.builds + 1):
        for engine in rotate(order, i):
            folder = base / engine / str(i)
            materialize(folder, files)
            for phase in ("cold", "repeat", "incremental"):
                if phase == "incremental":
                    report.setdefault("edits", []).append(dict(engine=engine, iteration=i,
                                                              **edit(folder / SCAN)))
                paths = build(report, engine, tools[engine], folder, phase, i)
                exe = paths["exe"]
                case = "edited" if phase == "incremental" else "check"
                launch(report, engine, exe, inputs[case], "validate_" + phase, i)
                if phase == "cold" and "linker" in report:
                    relink(report, base / engine / "link" / str(i), engine, tools[engine],
                           dict(paths, project=folder), i, inputs["check"])
                if phase == "repeat" and i == args.builds:
                    # Old builds overwrite the image. Preserve the original for timed runs.
                    path = base / engine / "lexer.exe"
                    shutil.copyfile(exe, path)
                    require(file_info(path)["sha256"] == file_info(exe)["sha256"], "copy mismatch")
                    images[engine] = path
    for i in range(args.runs + 1):
        for phase in ("startup", "run"):
            for engine in rotate(order, i):
                launch(report, engine, images[engine], inputs[phase], phase, i)
    report["summary"] = summarize(report["commands"])
    for engine in order:
        folder = base / engine / "probe"
        materialize(folder, files)
        if engine == "selfhost":
            mir_size(report, tools[engine], folder)
        exe = build(report, engine, tools[engine], folder, "instrument", 0)["exe"]
        launch(report, engine, exe, inputs["run"], "probe", 0, probe=True)
    report["full_matrix"] = set(order) == set(ENGINES) and args.builds >= 5 and args.runs >= 21
    if args.package or report["full_matrix"]:
        ids = {name: report["compilers"][key] for key, name in (("seed", "lite.exe"), ("selfhost", "native.exe"))
               if key in order}
        packages["candidate"] = package_info(args.package or ROOT / "dist/lite-0.6.0-windows-x64.zip", ids)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--backends", nargs="+", choices=ENGINES, default=list(ENGINES))
    parser.add_argument("--project", type=Path, default=ROOT / "selfhost/lite.toml",
                        help="project whose sibling toolchain lock is used for both new compilers")
    parser.add_argument("--package", type=Path, help="candidate developer ZIP, defaults to dist for full matrix")
    parser.add_argument("--builds", type=int, default=5)
    parser.add_argument("--runs", type=int, default=21)
    parser.add_argument("--json", action="store_true")
    sys.exit(execute("bench", parser.parse_args(), benchmark))
