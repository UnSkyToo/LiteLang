"""External M7 verifier. No compiler discovery or writes in the installation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.dont_write_bytecode = True
sys.path[:0] = [str(HERE), str(ROOT / "tools/v07/vp"), str(ROOT / "tools")]
from images import archive, foreign_dbi, line_table, mapping
from run import process_env
from v06_debug import ENTRY, FAULTS, MODES, oracle, verify_build
from v06_measure.common import Failure, artifacts, describe, file_info, require, save
from v06_measure.images import number, pdb_field, pe_info
from v06_measure.workload import COUNTERS
from v08.boot.compare import INSTALL, digest, member, products, verified

PILOT = "714871d6bb75613a8139ced89651e7f3ff784b8973fbf822e2d77d41b51ae80e"
INPUTS = ("tests/v06/debug/main.lite", "tests/v06/debug/left.lite", "tests/v06/debug/right.lite",
          "examples/batch.lite", "examples/cycle.lite", "tests/v08/debug/msvc.json")
DRIVER = ("v08/debug/verify.py", "v08/debug/images.py", "v08/boot/compare.py", "v07/vp/run.py",
          "v07/vp/symbols.py", "v06_debug.py", "v06_measure/common.py", "v06_measure/images.py",
          "v06_measure/workload.py", "release06/integrity.py", "release07/archives.py")


def inventory(root):
    files = {key: member(root, key).read_bytes() for key in INPUTS}
    pins = {key: describe(data) for key, data in files.items()}
    identity = hashlib.sha256(json.dumps(pins, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return files, dict(sha256=identity, files=pins)


def read_lock(data):
    lines = data.decode().splitlines()
    result = dict(line.split("=", 1) for line in lines)
    require(len(result) == len(lines), "duplicate lock key")
    return result


def difference(left, right):
    a, b = left.read_bytes(), right.read_bytes()
    if a == b:
        return None
    pos = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    delta = dict(offset=pos, left=a[pos:pos+16].hex(), right=b[pos:pos+16].hex())
    if left.suffix == ".pdb" and pos < min(len(a), len(b)):
        delta.update(left_stream=pdb_field(a, pos), right_stream=pdb_field(b, pos))
    return delta


def debug_deltas(left, right):
    # Debug EXEs are side products. Account for every changed byte in the
    # two original images without canonicalizing either file.
    a, b = left.read_bytes(), right.read_bytes()
    require(len(a) == len(b), "debug image length changed")
    pe = pe_info(a)
    fields = {pe["timestamp_offset"]: ("COFF timestamp", 4), pe["rsds_offset"] + 4: ("RSDS GUID", 16)}
    for entry in pe["debug"]:
        fields[entry["timestamp_offset"]] = (f"debug {entry['kind']} timestamp", 4)
    changed = {}
    for i, (x, y) in enumerate(zip(a, b)):
        if x == y:
            continue
        for offset, (field, width) in fields.items():
            if offset <= i < offset + width:
                changed[i] = [field, x, y]
                break
        else:
            raise Failure(f"unexplained debug EXE difference at {i}")
    return changed


def unchanged(files):
    for name, sha in files.items():
        require(digest(Path(name)) == sha, f"changed input: {name}")


class Trial:
    def __init__(self, report, base, stage, generation, pin, inputs):
        self.base, self.inputs = base, inputs
        self.log = report["commands"]
        self.row = report["stages"][generation] = dict(directory=str(stage), receipt=pin,
                                                       products={}, builds={}, controls=[])
        self.stage = stage
        self.install = stage / "install"
        self.exe = self.install / "lite.exe"
        self.env = process_env(base, self.install / "toolchain")
        r = self.record = verified(stage / "record.json", pin)
        require(r["format"] == 2 and r["version"] == "0.8.0" and r["stage"] == generation
                and r["status"] == "complete" and r["audit"] is True and set(r["install"]) == INSTALL,
                f"bad stage {generation}")
        self.row.update(source=r["source"], jobs=r["jobs"], reverse=r["reverse"], parent=r["parent"],
                        environment=self.env, installation=r["install"])
        self.pins = {str(member(self.install, k)): v for k, v in r["install"].items()}
        self.pins.update({str(stage / "record.json"): pin, str(stage / "child.lock"): r["childLock"]})
        self.msvc = json.loads(inputs["tests/v08/debug/msvc.json"])
        link = Path(self.env["LITE_LINK"])
        for name, sha in self.msvc.items():
            self.pins[str(member(link.parent, name))] = sha
        self.lock = (stage / "child.lock").read_bytes()
        lld = read_lock(self.lock)
        require(lld["linker"] == "lld" and lld["lite"] == r["install"]["lite.exe"] and
                lld["native"] == r["install"]["native.exe"], "child lock identity")
        libs = [Path(d) for d in self.env["LIB"].split(";")]
        for key, sha in lld.items():
            if key.startswith("lib."):
                path = next((d / key[4:] for d in libs if (d / key[4:]).is_file()), None)
                require(path and r["platform"].get(str(path)) == sha, f"platform library {key}")
                self.pins[str(path)] = sha
        unchanged(self.pins)
        self.row["pins"] = self.pins
        self.groups = products(stage, r)
        for name, files in self.groups.items():
            self.row["products"][name] = dict(files={k: file_info(v) for k, v in files.items()},
                                              mapping=mapping(files, "lld", False))
        self.outputs = {}

    def runtimes(self):
        folder = self.install / "toolchain/lib"
        metadata = read_lock((folder / "runtime.txt").read_bytes())
        require((metadata["msvc"], metadata["sdk"], metadata["target"]) ==
                ("14.52.37025", "10.0.26100.0", "x86_64-pc-windows-msvc"), "wrong runtime platform")
        self.row["archives"] = {}
        for key in ("rt", "gc", "rt_test", "gc_test"):
            path = folder / f"lite_{key}.lib"
            entries = archive({"lib": path})
            self.row["archives"][path.name] = entries
            prefix = "obj_test" if key.endswith("_test") else "obj"
            require(metadata["sha256." + path.name] == digest(path) == read_lock(self.lock)[key]
                    and sorted(entries) == sorted(metadata["members." + path.name].split(","))
                    and all(metadata[f"sha256.{prefix}.{obj}"] == row["sha256"] for obj, row in entries.items()),
                    f"runtime inventory {key}")
        raw = bytearray((folder / "lite_gc_test.lib").read_bytes())
        start = self.row["archives"]["lite_gc_test.lib"]["gc.obj"]["offset"]
        raw[start:start+2] = b"\x64\xaa"
        bad = self.base / "wrong-machine.lib"
        bad.write_bytes(raw)
        self.reject("runtime machine", archive, {"lib": bad})

    def call(self, cwd, argv, expected, phase, probe=False):
        index = len(self.log)
        log = self.base / "logs"
        log.mkdir(exist_ok=True)
        out, err = (log / f"{index:04d}.{suffix}" for suffix in ("stdout", "stderr"))
        row = dict(index=index, stage=self.record["stage"], phase=phase, cwd=str(cwd),
                   argv=list(map(str, argv)), probe=probe, expected=expected,
                   stdout=str(out), stderr=str(err))
        self.log.append(row)
        env = self.env.copy()
        if probe:
            env.update(LITE_TEST_COPIES="1", LITE_TEST_LIST="1")
        with out.open("xb") as stdout, err.open("xb") as stderr:
            p = subprocess.run(row["argv"], cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=stdout,
                               stderr=stderr, timeout=60 if argv[0] == self.exe else 10)
        row.update(exit=p.returncode, hashes=[digest(out), digest(err)])
        require(p.returncode == expected, f"{phase} command {index}: expected exit {expected}, got {p.returncode}")
        return out.read_bytes(), err.read_bytes()

    def expect(self, cwd, argv, expected, phase):
        code, output, error = expected
        actual = self.call(cwd, argv, code, phase)
        self.log[-1].update(expected_stdout=output.decode(), expected_stderr=error.decode())
        require(actual == (output, error), f"{phase} command {len(self.log)-1}: output mismatch")

    def lock_msvc(self):
        cwd = self.base / "msvc-lock"
        cwd.mkdir()
        out, err = self.call(cwd, [self.exe, "toolchain", "lock", "--linker", "msvc", "--json"], 0, "lock")
        require(not err and json.loads(out)["ok"], "MSVC lock")
        data = (cwd / "lite.toolchain.lock").read_bytes()
        expected = read_lock(self.lock)
        expected.update(linker="msvc", link=self.msvc["link.exe"])
        expected.update({"dep.link." + n: sha for n, sha in self.msvc.items() if n != "link.exe"})
        require(read_lock(data) == expected, "MSVC lock differs from approved kit and dependencies")
        self.locks = dict(lld=self.lock, msvc=data)
        self.row["locks"] = {k: describe(v) for k, v in self.locks.items()}

    def build(self, tag, linker, mode, source, inputs, lines=False, gc=False, probe=False, denied=False):
        cwd = self.base / tag
        cwd.mkdir()
        material = inputs | {"lite.toolchain.lock": self.locks[linker]}
        for name in sorted(material, reverse=self.record["reverse"]):
            (cwd / name).write_bytes(material[name])
        flags = ["--profile", MODES[mode][0], "--optimize", mode, "--linker", linker, "--jobs", "1",
                 "--debug", "lines" if lines else "none", "--locked", "--no-cache", "--reproducible",
                 "--why", "--json", "--json-version", "2"]
        if not gc:
            flags.append("--no-gc")
        if probe:
            flags.append("--test-runtime")
        row = self.row["builds"][tag] = dict(command=len(self.log), inputs={k: describe(v) for k,v in material.items()})
        out, err = self.call(cwd, [self.exe, "build", source, *flags], int(denied), tag)
        result = json.loads(out)
        require(not err and result["version"] == 2 and result["backend"] == "selfhost"
                and result["ok"] is (not denied) and not result["truncated"], "wrong CLI result")
        require(all((cwd / k).read_bytes() == v for k,v in material.items()), "changed source or lock")
        if denied:
            require(result["status"] == "source_error" and result["publication"] == "not_published" and
                    [d["code"] for d in result["diagnostics"]] == ["E0501"] and
                    not result["artifacts"] and not result.get("commands") and
                    len(result["outputs"]) == 1 and not result["outputs"][0]["phases"] and
                    not result["outputs"][0]["artifacts"], "GC refusal")
            return
        require(len(result["outputs"]) == 1 and result["publication"] == "published", "target publication")
        data, = result["outputs"]
        cfg = data["config"]
        require(data["compiler"] == self.record["install"]["lite.exe"] and
                cfg["gc"] is gc and cfg["no_gc"] is not gc and cfg["test_runtime"] is probe and
                cfg["reproducible"] and result["output"] == data["output"] and
                [p["result"] for p in data["phases"]] == ["rebuilt"] * 3, "unexpected build configuration")
        commands = data["commands"]
        row["pipeline"] = verify_build(data | {"phases": commands}, mode, linker, lines)
        _, pipeline, level = MODES[mode]
        require(commands[0]["argv"] == ["-S", "-passes=" + pipeline, "program.ll", "-o", "verified.ll"]
                and commands[1]["argv"] == ["-filetype=obj", "-mtriple=x86_64-pc-windows-msvc",
                    "-mcpu=x86-64", f"-O={level}", "verified.ll", "-o", "program.obj"]
                and data["toolchain"]["planned"] == [dict(stage=c["stage"], argv=c["argv"]) for c in commands],
                "wrong LLVM target or plan")
        tools = self.install / "toolchain"
        programs = [tools / "bin/opt.exe", tools / "bin/llc.exe",
                    tools / "bin/lld-link.exe" if linker == "lld" else Path(self.env["LITE_LINK"])]
        registered = data["toolchain"]["files"]
        pins = read_lock(self.locks[linker])
        for key, item in registered.items():
            require(item["sha256"] == pins[key] == self.pins.get(str(Path(item["file"]))),
                    f"wrong toolchain pin {key}")
        launched = [Path(c["executable"]) for c in commands]
        require([Path(registered[k]["file"]) for k in ("opt", "llc", "link")] == programs,
                "incorrect registered tool path")
        if linker == "msvc" and launched[-1] != programs[-1]:
            # IsolatedLink checks and retires the copy to avoid spawning vctip.
            folder = launched[-1].parent
            require(launched[-1].name == "link.exe" and folder.parent == cwd / ".lite"
                    and re.fullmatch("msvc-[a-f0-9]{32}", folder.name) and not folder.exists()
                    and data["cleanup"] == "none" and
                    {key[9:] for key in registered if key.startswith("dep.link.")} ==
                    set(self.msvc) - {"link.exe"}, "invalid isolated MSVC invocation")
            programs[-1] = launched[-1]
        require(launched == programs, "incorrect tool path")
        link = commands[-1]["argv"]
        suffix = "_test" if probe else ""
        archives = [tools / "lib" / f"lite_{part}{suffix}.lib" for part in (["rt","gc"] if gc else ["rt"])]
        require("/MACHINE:X64" in link and "/Brepro" in link and
                link[link.index("program.obj")+1:] == [*map(str, archives), "libcmt.lib", "kernel32.lib"],
                "runtime selection or architecture")
        keys = ["exe", "ir", "object", "map", "instances"] + (["pdb"] if lines else [])
        require(set(data["artifacts"]) == set(keys), "missing or extra artifact")
        files = artifacts(cwd, data, keys)
        row["files"] = {k: file_info(v) for k, v in files.items()}
        require(all(meta["sha256"] == data["sha256"][k] for k, meta in row["files"].items()), "digest mismatch")
        row["mapping"] = mapping(files, linker, lines)
        ir = files["ir"].read_bytes()
        require((b"!llvm.dbg.cu" in ir) == lines and (b"@lite_gc_alloc(" in ir) == gc and
                (b"@lite_report(" in ir) == probe, "IR debug, GC or probe mismatch")
        raw = files["map"].read_bytes()
        require((b" lite_gc_alloc " in raw) == gc and (b" lite_report " in raw) == probe, "linked runtime symbols")
        if lines:
            hashes = {k: describe(v)["sha256"] for k, v in inputs.items()}
            row["symbols"] = line_table(files, hashes, source, mode, linker)
        self.outputs[tag] = files
        return files

    def reject(self, reason, checker, *args):
        try:
            checker(*args)
        except Failure as error:
            require(str(error) == reason, f"expected {reason}, got {error}")
            self.row["controls"].append(dict(rejected=reason, files={k: file_info(v) for k,v in args[0].items()}))
            return
        raise Failure(f"accepted {reason} negative control")

    def controls(self, linker, inputs):
        hashes = {k: describe(v)["sha256"] for k, v in inputs.items()}
        folder = self.base / f"{linker}-controls"
        folder.mkdir()
        changed = inputs[ENTRY].replace(b"return 98;", b"return 97;")
        require(changed != inputs[ENTRY] and len(changed) == len(inputs[ENTRY]), "source control")
        (folder / ENTRY).write_bytes(changed)
        for mode in MODES:
            files = self.outputs[f"{linker}-{mode}-lines"]
            other = "speed" if mode == "fast-build" else "fast-build"
            pdb = self.outputs[f"{linker}-{other}-lines"]["pdb"]
            self.reject("PDB identity", line_table, files | {"pdb": pdb}, hashes, ENTRY, mode, linker)
            self.reject("source checksum", line_table, files, hashes | {ENTRY: digest(folder / ENTRY)},
                        ENTRY, mode, linker)

        files = self.outputs[f"{linker}-fast-build-lines"]
        bad_pdb = folder / "program.pdb"
        bad_pdb.write_bytes(foreign_dbi(files["pdb"].read_bytes()))
        self.reject("PDB machine", line_table, files | {"pdb": bad_pdb}, hashes, ENTRY, "fast-build", linker)
        # Exercise both halves of the pipeline check with a real build record.
        index = self.row["builds"][f"{linker}-speed-lines"]["command"]
        for stage, prefix, value in ((0, "-passes=", "verify,verify"), (1, "-O=", "0")):
            output = json.loads(Path(self.log[index]["stdout"]).read_bytes())["outputs"][0]
            cmd = output["commands"][stage]
            cmd["argv"] = [prefix + value if arg.startswith(prefix) else arg for arg in cmd["argv"]]
            bad = folder / f"wrong-{cmd['stage']}.json"
            save(bad, output)
            try:
                verify_build(output | {"phases": output["commands"]}, "speed", linker, True)
            except Failure as error:
                require(str(error) == "unexpected native LLVM pipeline", "wrong pipeline rejection")
                self.row["controls"].append(dict(rejected=str(error), files=dict(report=file_info(bad))))
            else:
                raise Failure(f"accepted incorrect {prefix}")
        for key in ("exe", "object"):
            raw = bytearray(files[key].read_bytes())
            offset = number(raw, 0x3c) + 4 if key == "exe" else 0
            require(raw[offset:offset+2] == b"\x64\x86", "control architecture")
            raw[offset:offset+2] = b"\x64\xaa"  # ARM64, never executed
            bad = folder / files[key].name
            bad.write_bytes(raw)
            self.reject("expected AMD64 COFF", mapping, files | {key: bad}, linker, True)

        # Keep image base, time stamp and entry point intact. A header-only
        # map checker cannot notice the wrong program symbol address.
        raw = files["map"].read_bytes()
        wrong, count = re.subn(rb"(?mi)^(\s*[0-9a-f]+:[0-9a-f]+\s+wmain\s+)[0-9a-f]+",
                               rb"\g<1>0000000000000000", raw)
        require(count == 1 and wrong != raw, "map control")
        bad_map = folder / "program.map"
        bad_map.write_bytes(wrong)
        self.reject("map COFF symbol address", mapping, files | {"map": bad_map}, linker, True)

    def faults(self, linker):
        inputs = {ENTRY if key.endswith("/main.lite") else Path(key).name: data
                  for key, data in self.inputs.items() if key.startswith("tests/v06/debug/")}
        for mode in MODES:
            for debug in ("lines", "none"):
                tag = f"{linker}-{mode}-{debug}"
                files = self.build(tag, linker, mode, ENTRY, inputs, debug == "lines")
                standalone = self.base / tag / "standalone"
                standalone.mkdir()
                exe = standalone / "standalone.exe"
                shutil.copyfile(files["exe"], exe)
                require(digest(exe) == digest(files["exe"]), "standalone copy")
                runs = [(standalone, exe, "standalone")]
                if debug == "lines":
                    runs.append((self.base / tag, files["exe"], "paired"))
                for cwd, binary, label in runs:
                    for n in (0, *FAULTS):
                        self.expect(cwd, [binary, *(["x"] * n)], oracle(n), f"{tag}-{label}-{n}")
                require(list(standalone.iterdir()) == [exe], "unexpected runtime files")
        self.controls(linker, inputs)

    def resources(self, linker):
        for gc, name in ((True, "cycle.lite"), (False, "batch.lite")):
            inputs = {name: self.inputs["examples/" + name]}
            if gc:
                self.build(f"{linker}-no-gc", linker, "speed", name, inputs, denied=True)
            for mode in MODES:
                pair = []
                for probe in (False, True):
                    tag = f"{linker}-{mode}-{name[:-5]}-" + ("probe" if probe else "ordinary")
                    files = self.build(tag, linker, mode, name, inputs, gc=gc, probe=probe)
                    pair.append(digest(files["exe"]))
                    out, err = self.call(self.base / tag, [files["exe"]], 0 if gc else 42, tag, probe)
                    require(not out, f"{tag}: unexpected stdout")
                    if not probe:
                        require(not err, f"{tag}: unexpected stderr")
                        continue
                    prefix = b"lite:gc live=2\r\nlite:gc live=0\r\n" if gc else b""
                    match = re.fullmatch(prefix + COUNTERS, err)
                    require(match, f"{tag}: GC reachability or probe records")
                    counts = list(map(int, match.groups()))
                    require(counts[-1] == 0 and (counts[-2] == 2 if gc else counts[-2] > 0),
                            f"{tag}: allocation balance")
                    self.row["builds"][tag]["counters"] = dict(zip(
                        ("copyBytes", "listCopies", "retains", "releases", "allocations", "live"), counts))
                require(pair[0] != pair[1], "ordinary and probe executables identical")

    def run(self):
        unchanged(self.pins)
        self.runtimes()
        self.expect(self.base, [self.exe, "--version"], (0, b"lite 0.8.0\n", b""), "version")
        self.lock_msvc()
        for linker in ("lld", "msvc"):
            self.faults(linker)
            self.resources(linker)
        for debug in ("lines", "none"):
            ir = {digest(self.outputs[f"{linker}-{mode}-{debug}"]["ir"])
                  for linker in ("lld", "msvc") for mode in MODES}
            require(len(ir) == 1, f"emitted {debug} IR changed across modes")
        require(len(self.outputs) == 36 and len(self.row["controls"]) == 25, "incomplete matrix")
        unchanged(self.pins)
        self.row["passed"] = True


def compare(report, first, second):
    results = report["comparison"] = {}
    for group, a, b in (("stage", first.groups, second.groups), ("samples", first.outputs, second.outputs)):
        require(a.keys() == b.keys(), f"different {group} products")
        for tag, files in a.items():
            require(files.keys() == b[tag].keys(), f"different {tag} artifacts")
            for kind, path in files.items():
                other = b[tag][kind]
                key = f"{group}/{tag}/{kind}"
                delta = difference(path, other)
                debug_exe = kind == "exe" and "pdb" in files
                fixed = kind not in ("map", "pdb") and not debug_exe
                results[key] = dict(C2=file_info(path), C3=file_info(other), first=delta, fixed=fixed)
                require(not fixed or delta is None, f"{key} first difference {delta}")
                if debug_exe and delta is not None:
                    results[key]["fields"] = debug_deltas(path, other)
            if group == "samples" and "pdb" in files:
                x, y = (trial.row["builds"][tag]["symbols"] for trial in (first, second))
                for field in ("lines", "checksums", "wmain_rva", "inlinees"):
                    require(x.get(field) == y.get(field), f"symbol mapping difference {tag}/{field}")
            source = "products" if group == "stage" else "builds"
            x, y = (trial.row[source][tag] for trial in (first, second))
            require(x.get("counters") == y.get("counters"), f"runtime counters differ {tag}")
            for field in ("code", "name", "rva"):
                require(x["mapping"][field] == y["mapping"][field], f"map {field} differs {tag}")


def arguments():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--inputs", type=Path, default=ROOT, help="root containing tests/ and examples/")
    p.add_argument("--inventory", action="store_true", help="read-only input identities")
    p.add_argument("--inputs-sha256")
    p.add_argument("--source-sha256")
    p.add_argument("--pilot", action="store_true", help="only the assigned sdk02 C2 record")
    for stage in ("c2", "c3"):
        p.add_argument("--" + stage, type=Path, help="stage directory containing record.json and install/")
        p.add_argument("--" + stage + "-sha256")
    return p.parse_args()


def main():
    args = arguments()
    if args.inventory:
        print(json.dumps(inventory(args.inputs.resolve(strict=True))[1], indent=2))
        return 0
    parent = ROOT / "target/v08/NB/debug"
    parent.mkdir(parents=True, exist_ok=True)
    base = Path(tempfile.mkdtemp(dir=parent))
    path = base / "report.json"
    report = dict(version=1, pilot=args.pilot, argv=[sys.executable, "-I", "-B", *sys.argv],
                  cwd=os.getcwd(), stages={}, commands=[], passed=False)
    try:
        report["driver"] = {key: digest(ROOT / "tools" / key) for key in DRIVER}
        inputs, report["inventory"] = inventory(args.inputs.resolve(strict=True))
        require(report["inventory"]["sha256"] == args.inputs_sha256, "unapproved raw inputs")
        for key, data in inputs.items():
            target = base / "inputs" / key
            target.parent.mkdir(exist_ok=True, parents=True)
            target.write_bytes(data)
        require(args.c2 and args.c2_sha256 and args.source_sha256, "missing C2 or source identity")
        if args.pilot:
            require(not args.c3 and not args.c3_sha256 and args.c2_sha256 == PILOT, "wrong pilot")
        else:
            require(args.c3 and args.c3_sha256 and args.c3_sha256 != args.c2_sha256, "missing independent C3")
        first = Trial(report, base / "C2", args.c2.resolve(strict=True), "C2", args.c2_sha256, inputs)
        require(first.record["source"] == args.source_sha256, "wrong C2 input")
        if not args.pilot:
            second = Trial(report, base / "C3", args.c3.resolve(strict=True), "C3", args.c3_sha256, inputs)
            x, y = first.record, second.record
            require(not first.stage.samefile(second.stage) and y["parent"] == args.c2_sha256
                    and y["source"] == args.source_sha256 and x["childLock"] == y["lock"]
                    and y["builders"] == {k: x["install"][k + ".exe"] for k in ("lite","native")}
                    and x["jobs"] != y["jobs"] and x["reverse"] != y["reverse"], "stage independence")
        first.run()
        if not args.pilot:
            second.run()
            compare(report, first, second)
            require(first.record["install"] == second.record["install"], "installation differs")
        require(inventory(args.inputs.resolve())[1] == report["inventory"], "verification inputs changed")
        require(all(digest(ROOT / "tools" / k) == v for k,v in report["driver"].items()), "driver changed")
        report["passed"] = True
    except Exception as exc:
        first_difference = dict(reason=str(exc), error=type(exc).__name__, last_command=len(report["commands"])-1)
        report["first_difference"] = first_difference
        save(base / "first-difference.json", first_difference)
    finally:
        save(path, report)
    print(json.dumps(dict(report=str(path), sha256=digest(path), pilot=args.pilot, passed=report["passed"],
                          commands=len(report["commands"]), first_difference=report.get("first_difference"))))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
