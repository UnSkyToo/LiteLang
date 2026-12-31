"""Local A62 rehearsal. Only explicitly frozen public inputs can enter a ZIP."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import INSTALL, SDK, TABLE, TARGETS, execute
from release06.integrity import describe_file, deterministic_zip, inventory, member, metadata, read_json, require, unique
from release07.archives import (PROGRAMS, EXITS, build_programs, compare, digest, environment,
                                run, sample_programs, save, verify_zip)
from check_delivery import links

DEVELOPER = "lite-0.8.0-windows-x64.zip"
SAMPLES = "lite-samples-0.8.0-windows-x64.zip"
INDEX = "knowledge/manifest.json"
# The first three files are the signed-off C0 vocabulary. v4 is the
# independently reviewed public delta. A delta never replaces its base.
NODE_TABLES = {
    "tests/v03_protocol/nodes.txt": "5ab0698af314cefa130d1ae83391f46f8c3e22285217d66809a77c44bf90dbeb",
    "tests/v03_protocol/nodes-v2.txt": "b8b908fe0ee8899c5fffa97a104955718a413bf0ecc3c6d8fbf05f210aa867b2",
    "tests/v03_protocol/nodes-v3.txt": "0d4aa09768e3a0eeffadbbc65c8411bd07e7212b21804aeeb201cec540d2567b",
    "tests/v08/syntax-events/nodes-v4.txt": "6e5552c15c78e3663f9b6637da44f2135acfbce69a417c06aa85194748210ed6",
}
SETUP = {"tools/setup-runtime.ps1", "tools/toolchain/common.ps1"}
PROJECT = {"selfhost/lite.toml", "selfhost/lite.test.toml", "selfhost/lite.arch.toml", "selfhost/lite.quality.toml"}
SECTIONS = {"unit", "regression", "support", "bench", "integration"}
ALIASES = {"README.md": "bootstrap/README.md",
           **{f"examples/tree/{stem}.lite": f"tests/v03/{stem}.lite" for stem in ("ast", "sum", "main")},
           **{f"examples/{stem}.lite": f"tests/v04_language/{stem}.lite" for stem in ("lookup", "report")}}


def check_vocabulary(hashes):
    for name, pin in NODE_TABLES.items():
        require(name in hashes, f"missing syntax vocabulary {name}")
        require(hashes[name] == pin, f"changed syntax vocabulary {name}")


def check_project(files):
    required = PROJECT | SETUP | {"std/generator.lite", "std/test.lite", "bootstrap/modules.txt",
                                  "bootstrap/rebuild.ps1", "bootstrap/prepare.ps1", "bootstrap/inputs.ps1",
                                  "bootstrap/stage.ps1", "tools/v07/g/process.ps1", "bootstrap/L0-v08.txt"}
    require(required <= files.keys(), f"missing SDK inputs {required - files.keys()}")
    config = tomllib.loads(files["selfhost/lite.test.toml"].read_text(encoding="utf-8-sig"))
    require(config.get("test") == {"root": "tests", "target": "lite"} and
            set(config) <= SECTIONS | {"test", "retry", "resources"}, "unexpected compiler test configuration")
    registered = set()
    for section in SECTIONS:
        for path in config.get(section, {}):
            require(path.startswith(section + "/") and path.endswith(".lite"), f"invalid registration {path}")
            registered.add("selfhost/tests/" + path)
    actual = {name for name in files if name.startswith("selfhost/tests/")}
    require(registered and registered == actual, f"test registration mismatch {registered ^ actual}")
    for name in ("selfhost/lite.arch.toml", "selfhost/lite.quality.toml"):
        require(tomllib.loads(files[name].read_text(encoding="utf-8-sig")).get("version") == 1, name)


def check_image(files, spec):
    # Generated members, tool binaries and aliases are the only additions to S.
    expected = set(spec["files"]) | set(ALIASES) | INSTALL | {TABLE, "bootstrap/source.json", INDEX}
    require(expected == set(files) - {"SHA256SUMS"}, f"SDK member mismatch {expected ^ set(files)}")
    require(read_json(files["bootstrap/source.json"]) == spec, "wrong packaged source manifest")
    for name, sha in spec["files"].items():
        require(digest(files[name]) == sha, f"changed packaged source {name}")
    for alias, original in ALIASES.items():
        require(digest(files[alias]) == spec["files"][original], f"changed public copy {alias}")
    require(digest(files[TABLE]) == spec["generated"], "changed embedded table")
    check_project(files)
    llvm = metadata(files["toolchain/bin/llvm.txt"])
    runtime = metadata(files["toolchain/lib/runtime.txt"])
    require(llvm["version"] == spec["platform"]["llvm"] and runtime["abi"] == spec["abi"], "platform mismatch")
    for leaf in ("llc.exe", "opt.exe", "lld-link.exe", "LLD.txt", "LLVM.txt", "THIRD-PARTY.txt"):
        folder = "bin" if leaf.endswith(".exe") else "licenses"
        require(digest(files[f"toolchain/{folder}/{leaf}"]) == llvm["sha256." + leaf], f"tool or notice mismatch {leaf}")
    for role in ("jobs", "legacy"):
        require(digest(files[f"toolchain/bin/lite-{role}.exe"]) == spec["platform"][role], role)
    for leaf, sha in spec["runtime"].items():
        require(digest(files["toolchain/lib/" + leaf]) == sha, f"runtime mismatch {leaf}")
        if leaf.endswith(".lib"):
            require(runtime["sha256." + leaf] == sha, f"runtime metadata mismatch {leaf}")
    recorded = {"runtime/" + key[7:]: sha for key, sha in runtime.items()
                if key.startswith("sha256.") and key.endswith((".c", ".h"))}
    require(recorded == {k: v for k, v in spec["files"].items() if k.startswith("runtime/")}, "runtime source set")


def check_response(cmd, status, data, files):
    if cmd == "test":
        config = tomllib.loads(files["selfhost/lite.test.toml"].read_text(encoding="utf-8-sig"))
        modules = {module for section in ("unit", "regression", "integration")
                   for module in config.get(section, {}).values()}
        ids = [row["id"] for row in data["cases"]]
        require(status == 0 and data["schema"] == "lite.test-plan/1" and data["output"] == "" and
                data["project"] == "compiler" and data["target"] == "lite" and ids and ids == sorted(set(ids)) and
                all(any(key.startswith(f"compiler/{module}/") for key in ids) for module in modules),
                "incomplete registered test list")
    elif cmd in ("fmt", "lint"):
        require(status in (0, 1) and data["schema"] == "lite.maintenance/1" and data["command"] == cmd and
                sorted(data["targets"]) == TARGETS and not data["applied"] and not data["unanalysed"] and
                data["ok"] == (status == 0) and not data["runtimeVerified"], f"incomplete {cmd} check")
        if cmd == "lint":
            require(data["tests"]["status"] == "checked" and data["tests"]["target"] == "lite",
                    "registered test lint missing")
    else:
        policy = data["policy"]
        require(data["schema"] == "lite.quality/1" and data["command"] == cmd and data["staticOnly"] and
                sorted(data["inventory"]["targets"]) == TARGETS and data["inventory"]["complete"] and
                policy["arch"] == policy["approvedArch"] == digest(files["selfhost/lite.arch.toml"]) and
                policy["quality"] == policy["approvedQuality"] == digest(files["selfhost/lite.quality.toml"]),
                f"incomplete {cmd} policy or target coverage")
        if cmd == "arch":
            require(status == 0 and data["ok"], "architecture check failed")
        else:
            require(status == 1 and data["release"] == "blocked" and "runtime" in data["gaps"] and
                    not data["changedFiles"], "quality must preserve static-only limitations")


def check_commands(dev, work, files):
    # The runner may create a listing journal. Keep it outside the installation.
    env = environment(work)
    manifest = str(dev / "selfhost/lite.toml")
    result = {}
    for cmd, flags in (("test", ["--list"]), ("arch", ["--check"]), ("quality", ["--compare", manifest]),
                       ("fmt", ["--check"]), ("lint", [])):
        command = [str(dev / "lite.exe"), cmd, "--project", manifest, "--json", *flags]
        log = work / cmd
        log.mkdir()
        save(log / "command.json", {"argv": command, "program": digest(files["lite.exe"]), "cwd": work})
        with (log / "stdout").open("xb") as stdout, (log / "stderr").open("xb") as stderr:
            proc = subprocess.run(command, cwd=work, env=env, stdin=subprocess.DEVNULL, stdout=stdout,
                                  stderr=stderr, timeout=300)
        result[cmd] = {"exit": proc.returncode, "stdout": digest(log / "stdout"), "stderr": digest(log / "stderr")}
        save(work / "commands.json", result)
        require(not (log / "stderr").stat().st_size, f"unexpected stderr {cmd}")
        check_response(cmd, proc.returncode, read_json(log / "stdout"), files)
    return result


def payload(source, spec, table):
    files = {}
    for name, expected in spec["files"].items():
        require(name in PROJECT | SETUP or name in NODE_TABLES or name in ("AGENTS.md", "tests/checker/protocol.md")
                or name.startswith(("bootstrap/", "selfhost/src/",
                                                       "selfhost/tests/", "sdk/", "std/", "runtime/",
                                                       "docs/", "examples/", "knowledge/", "tests/fixtures/v03/",
                                                       "tests/fixtures/v04/", "tests/v03/", "tests/v04_language/")) or
                name in ("tools/v07/g/process.ps1", "tools/v07/b/switch.ps1"), f"non-public member {name}")
        require(not set(p.lower() for p in name.split("/")) &
                {"private", "holdout", "variant", "answer", "answers", "oracle", "target", "dist", ".lite"}
                and name not in (TABLE, INDEX, "bootstrap/source.json") and name not in ALIASES
                and not name.endswith((".lock", ".exe", ".lib", ".obj", ".dll")), f"private or generated input {name}")
        path = member(source, name)
        require(digest(path) == expected, f"wrong frozen member {name}")
        files[name] = path
    require(digest(table) == spec["generated"], "wrong generated standard library")
    check_vocabulary(spec["files"])
    check_project(files)
    require(spec["copies"] == ALIASES, "unexpected public copies")
    files[TABLE] = table
    for alias, original in spec["copies"].items():
        files[alias] = files[original]
    return files


def check_docs(files):
    check_vocabulary({name: digest(files[name]) for name in NODE_TABLES if name in files})
    count = links(set(files), lambda name: files[name].read_bytes())
    examples = read_json(files["docs/examples/manifest.json"])["examples"]
    require(len(examples) == len({row["id"] for row in examples}) == 8, "wrong number of examples")
    for row in examples:
        data = files["examples/docs/" + row["file"]].read_bytes()
        require(digest(data) == row["digest"], f"changed example {row['file']}")
        expected = row["expect"]
        if "anchor" in expected:
            start, end = expected["start"], expected["end"]
            require(0 <= start < end <= len(data) and data[start:end] == expected["anchor"].encode(), "example coordinates")
    return count


def knowledge(root, work, export, sources):
    work.mkdir(parents=True)
    names = {"lite.exe", "knowledge/bootstrap.md", "docs/spec/README.md", "docs/spec/rules.json",
             "docs/guide/README.md", "docs/examples/manifest.json", "std/binary.lite", "examples/docs/boundary.txt"}
    names.update(name for name in sources if name.startswith(("knowledge/examples/", "examples/docs/"))
                 and name.endswith(".lite"))
    pins = {name: digest(sources[name]) for name in sorted(names)}

    def audit(mode):
        log = work / mode
        expected = work / (mode + "-inputs.json")
        save(expected, pins)
        command = ["pwsh", "-NoProfile", "-File", str(Path(__file__).with_name("knowledge.ps1")),
                   "-Root", str(root.resolve()), "-Mode", mode, "-Pins", str(expected.resolve()), "-Log", str(log.resolve())]
        with (work / (mode + "-observer.log")).open("xb") as stream:
            subprocess.run(command, check=True, stdout=stream, stderr=subprocess.STDOUT, timeout=300)
        return (log / "stdout").read_bytes()

    if export:
        raw = audit("export")
        require(raw.endswith(b"\n") and b"\r" not in raw and not raw.startswith(b"\xef\xbb\xbf"), "index encoding")
        data = json.loads(raw, object_pairs_hook=unique)
        require(data["schema"] == "lite.knowledge-index/1" and len(data["entries"]) == 26, "incomplete knowledge index")
        expected = {name: sha for name, sha in pins.items() if not name.startswith(("knowledge/examples/", "examples/docs/"))}
        require(unique((item["file"], item["sha256"]) for item in data["attachments"]) == expected,
                "wrong knowledge attachments")
        with (root / INDEX).open("xb") as stream:
            stream.write(raw)
    pins[INDEX] = digest(raw) if export else digest(sources[INDEX])
    require(audit("index") == member(root, INDEX).read_bytes(), "index mismatch")
    return digest(root / INDEX)


def unpack(archive, destination, expected):
    destination.mkdir(parents=True)
    with zipfile.ZipFile(archive) as z:
        names = inventory(z)
        require(names == set(expected) | {"SHA256SUMS"}, "changed ZIP inventory")
        z.extractall(destination)
    files = {name: member(destination, name) for name in names}
    for name, value in expected.items():
        compare(value, files[name])
    return files


def stage_image(source, manifest, stage, work, spec):
    root = work / "image"
    sources = payload(source, spec, stage / "source" / TABLE)
    check_docs(sources)
    sources["bootstrap/source.json"] = manifest
    sources.update({name: member(stage / "install", name) for name in INSTALL})
    for name, file in sources.items():
        dest = root / name
        dest.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(file, dest)
        compare(file, dest)
    index = knowledge(root, work / "knowledge", True, sources)
    sources[INDEX] = root / INDEX
    check_image(sources, spec)
    return sources, index


def prepare_image(chain, stage, work, spec):
    require("preflight" not in spec, "development projection cannot authorize packaging")
    return stage_image(chain / "S", chain / "input.json", chain / stage, work, spec)


def pack(chain, output, spec, result, review):
    result["archives"] = {}
    for stage in ("C2", "C3"):
        work = output / stage
        install = chain / stage / "install"
        sources, index = prepare_image(chain, stage, work, spec)
        root = work / "image"
        require(index == review["knowledge"], "different M6 knowledge index")
        small = build_programs(root, work / "examples", root)
        samples = sample_programs(install, small)
        result["archives"][stage] = {}
        for name, members in ((DEVELOPER, sources), (SAMPLES, samples)):
            archive = work / name
            deterministic_zip(archive, members, checksums=True)
            result["archives"][stage][name] = {**describe_file(archive), **verify_zip(archive, members)}
            if name == DEVELOPER:
                require(digest(archive) == review["developer"], "different M6 developer ZIP")
            if stage == "C3":
                compare(output / "C2" / name, archive)
        save(work / "archives.json", result["archives"][stage])
        if stage == "C2":
            dev = output / "离线 安装" / "开发包"
            only = dev.parent / "运行样例"
            extracted = unpack(work / DEVELOPER, dev, sources)
            check_image(extracted, spec)
            result["links"] = check_docs(extracted)
            unpack(work / SAMPLES, only, samples)
            logs = output / "unpacked"
            require(knowledge(dev, logs / "knowledge", False, sources) == index, "unpacked knowledge index")
            result["commands"] = check_commands(dev, logs / "project", extracted)
            for target in ("native", "lite", *SDK):
                text = run(logs / target, dev / (target + ".exe"), ["--version"], logs, environment(logs))
                require(text == (target + " 0.8.0\n").encode(), f"wrong {target}")
            for program in PROGRAMS:
                code, expected = EXITS[program]
                text = run(logs / program, only / (program + ".exe"), [], logs, environment(logs), code=code)
                require(text == expected, program)
            for name, file in build_programs(dev, logs / "examples", dev).items():
                compare(only / name, file)
    result["knowledge"] = index
    result["scope"] = "local archives only"


if __name__ == "__main__":
    execute(pack)
