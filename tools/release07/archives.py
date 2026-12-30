"""Rebuild the four user samples with each verified compiler, then compare
the two complete installations. This is an external release test, never
called from the compiler or bootstrap controller.
"""
import argparse
import filecmp
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
import check_delivery as docs
from release06.integrity import (describe_file, deterministic_zip, inventory, member,
                                 read_json, regular, require, toolchain, unique)

VERSION = "0.7.0"
KIT = f"lite-{VERSION}-windows-x64.zip"
SAMPLES = f"lite-samples-{VERSION}-windows-x64.zip"
REPORTS = f"reports-{VERSION}"
PROGRAMS = ("add", "player", "builder", "cycle")
TARGETS = ("lexer", "parser", "resolver", "checker", "native", "lite")
EXITS = {"add": (42, b""), "player": (0, "阿青 100 -> 90\n".encode()),
         "builder": (0, b"LiteLang\n"), "cycle": (0, b"")}
INPUT = b"int Main() { let x = 42; return x; }"
FLAGS = ["--profile", "release", "--optimize", "speed", "--debug", "none", "--linker", "lld",
         "--no-cache", "--reproducible", "--locked", "--json", "--json-version", "2"]


def save(path, data):
    path.write_bytes((json.dumps(data, indent=2, ensure_ascii=False, default=str) + "\n").encode())


def digest(value):
    if isinstance(value, bytes):
        return hashlib.sha256(value).hexdigest()
    return describe_file(value)["sha256"]


def verify_stage(stage, name, source, parent=None, *, audited=True):
    record = read_json(stage / "record.json")
    require(record["status"] == "complete" and record["stage"] == name and record["version"] == VERSION,
            f"invalid receipt {stage}")
    require(record["source"] == source and (record["audit"] or not audited), f"unapproved source or audit {name}")
    require(set(record["targets"]) == set(TARGETS), "missing stage targets")
    if parent:
        require(record["parent"] == digest(parent / "record.json"), f"wrong parent {name}")
        for key in ("native", "lite"):
            require(record["builders"][key] == digest(parent / "install" / (key + ".exe")), "wrong builder")
    labels = ["prepare", "embed"]
    labels += (["build-" + t for t in sorted(TARGETS)] if name == "C1" else ["build-all"])
    labels += ["probe-" + t for t in sorted(TARGETS)]
    require(labels == [a["name"] for a in record["actions"]], "missing or out-of-order actions")
    for item in record["actions"]:
        folder = stage / "log" / item["name"]
        for key in ("command", "stdout", "stderr", "events", "audit"):
            if key in ("events", "audit") and not record["audit"]:
                continue
            file = key + {"command": ".json", "audit": ".json", "events": ".jsonl"}.get(key, "")
            require(digest(folder / file) == item[key], f"action changed {folder}/{file}")
        command = read_json(folder / "command.json")
        require(command["exit"] == command["expected"] == 0 and not (folder / "stderr").stat().st_size, folder)
        if record["audit"]:
            report = read_json(folder / "audit.json")
            require(report["status"] == "passed" and report["code"] == 0 and report["events"] > 0, folder)
        if item["builds"]:
            compiler = "native" if name == "C1" else "lite"
            require(command["sha256"] == record["builders"][compiler] and
                    command["argv"][-len(FLAGS) - 1:] == FLAGS[:8] + ["--no-cache", "--no-gc"] + FLAGS[9:],
                    f"builder/config mismatch at {folder}")
            if item["name"] == "build-all":
                require(command["argv"][:6] == ["build", "--project", "selfhost/lite.toml",
                        "--all-targets", "--jobs", str(record["jobs"])], "not a full build")
    require(digest(stage / "temporary.lock") == record["lock"] == digest(stage / "source/selfhost/lite.toolchain.lock"),
            "lock changed")
    for target, row in record["targets"].items():
        require(set(row) == {"exe", "ir", "object", "map", "instances"}, f"missing products for {target}")
        for product in row.values():
            path = Path(product["file"])
            require(path.is_relative_to(stage / "source/selfhost/.lite") and digest(path) == product["sha256"]
                    and path.stat().st_size == product["bytes"] > 0, path)
        require(row["exe"]["sha256"] == record["install"][target + ".exe"], f"{target} was substituted")
    for path, sha in record["install"].items():
        require(digest(member(stage / "install", path)) == sha, f"changed {name}/{path}")
    return record


def confirm(chain, audited=True):
    spec = read_json(chain / "input.json")
    require(spec["version"] == VERSION and spec["targets"] == sorted(TARGETS), "bad source manifest")
    source = digest(chain / "input.json")
    for name, sha in spec["files"].items():
        require(digest(member(chain / "S", name)) == sha == digest(member(ROOT, name)), f"source drift {name}")
    expected = {n for n in spec["files"] if n.startswith(("selfhost/", "std/"))}
    expected.add("selfhost/src/semantics/builtin/sources.lite")
    live = {p.relative_to(ROOT).as_posix() for tree in ("selfhost/src", "std")
            for p in (ROOT / tree).rglob("*.lite")} | {"selfhost/lite.toml"}
    require(live == expected, f"source membership changed {live ^ expected}")
    parent = None
    for name in ("C1", "C2", "C3"):
        stage = chain / name
        rec = verify_stage(stage, name, source, parent, audited=audited)
        if not parent:
            require(rec["parent"] == spec["previous"]["kit"] and rec["builders"] == {"native": spec["previous"]["native"]}
                    and rec["lock"] == spec["previous"]["lock"], "C0 identity")
        for relative in expected:
            require(digest(member(stage / "source", relative)) == spec["files"].get(relative, spec["generated"]), relative)
        parent = stage
    return source


def compare(a, b):
    if filecmp.cmp(a, b, shallow=False) and digest(a) == digest(b):
        return
    with a.open("rb") as left, b.open("rb") as right:
        offset = 0
        while True:
            part = left.read(1 << 20)
            other = right.read(1 << 20)
            if part != other:
                offset += next((i for i, (x, y) in enumerate(zip(part, other)) if x != y), min(len(part), len(other)))
                break
            if not part:
                break
            offset += len(part)
    raise ValueError(f"first byte difference at {offset}: {a} vs {b}")


def run(log, app, args, cwd, env, *, data=b"", code=0):
    log.mkdir(parents=True)
    exe = app.resolve(strict=True)
    command = [str(exe), *map(str, args)]
    record = dict(argv=command, cwd=cwd, program=digest(exe), env=env, expected=code)
    save(log / "command.json", record)
    (log / "stdin").write_bytes(data)
    start = time.perf_counter_ns()
    proc = subprocess.run(command, input=data, cwd=cwd, env=env, capture_output=True, timeout=1200)
    record.update(exit=proc.returncode, ns=time.perf_counter_ns() - start)
    for key in ("stdout", "stderr"):
        (log / key).write_bytes(getattr(proc, key))
    save(log / "command.json", record)
    require(proc.returncode == code and not proc.stderr, f"see {log}: exit {proc.returncode}, {proc.stderr[-400:]!r}")
    return proc.stdout


def environment(folder, install=None):
    temp = folder / "temp"
    temp.mkdir(parents=True, exist_ok=True)
    win = os.environ["SystemRoot"]
    env = {"SystemRoot": win, "PATH": str(Path(win) / "System32"), "TMP": str(temp), "TEMP": str(temp)}
    if install:
        base = Path(os.environ["ProgramFiles(x86)"])
        sdk = base / "Windows Kits/10/Lib/10.0.26100.0"
        vc = base / "Microsoft Visual Studio/18/BuildTools/VC/Tools/MSVC/14.52.37025"
        env.update(LIB=";".join(str(x.resolve(strict=True)) for x in
                                [vc / "lib/x64", sdk / "ucrt/x64", sdk / "um/x64"]),
                   LITE_TOOLCHAIN=str((install / "toolchain").resolve(strict=True)))
    return env


def build_programs(install, work, sources):
    kit = install / "lite.exe"
    env = environment(work, install)
    output = {}
    for name in PROGRAMS:
        cwd = work / name
        cwd.mkdir()
        file = name + ".lite"
        shutil.copyfile(sources / "examples" / file, cwd / file)
        run(cwd / "lock", kit, ["toolchain", "lock", "--linker", "lld", "--json"], cwd, env)
        lock = digest(cwd / "lite.toolchain.lock")
        args = ["build", file, *FLAGS] + ([] if name == "cycle" else ["--no-gc"])
        result = json.loads(run(cwd / "build", kit, args, cwd, env), object_pairs_hook=unique)
        require(result["ok"] and result["publication"] == "published" and result["config"]["gc"] == (name == "cycle")
                and digest(cwd / "lite.toolchain.lock") == lock, f"invalid {name} build")
        app = Path(result["output"])
        require(app.is_relative_to(cwd / ".lite") and digest(app) == result["sha256"]["exe"], "stale program")
        code, text = EXITS[name]
        require(run(cwd / "run", app, [], cwd, environment(work), code=code) == text, name)
        output[name + ".exe"] = app
    return output


def kit_files(install, source_manifest, files):
    sources = docs.kit_sources(files)
    payload = {name: member(ROOT, path) for name, path in sources.items()}
    for name in read_json(source_manifest)["files"]:
        if name.startswith(("bootstrap/", "tools/")):
            payload[name] = member(ROOT, name)
    for name in ("bootstrap/README.md", "tools/v07/b/switch.ps1", "examples/questions.json"):
        payload[name] = member(ROOT, name)
    payload["bootstrap/source.json"] = source_manifest
    payload["README.md"] = docs.usage()
    payload["builders.txt"] = install / "builders.txt"
    for name in TARGETS:
        payload[name + ".exe"] = install / (name + ".exe")
    for name, expected in toolchain(ROOT / "target/toolchain", ROOT / "runtime").items():
        value = member(install, name)
        require(digest(value) == digest(expected), f"unconfirmed {name}")
        payload[name] = value
    for tool in ("jobs", "legacy"):
        helper = f"toolchain/bin/lite-{tool}.exe"
        payload[helper] = member(install, helper)
        require(digest(payload[helper]) == read_json(source_manifest)["platform"][tool], helper)
    return payload


def verify_zip(archive, expected):
    with zipfile.ZipFile(archive) as z:
        members = inventory(z)
        require(members == set(expected) | {"SHA256SUMS"}, f"wrong members {members ^ set(expected)}")
        for name, value in expected.items():
            require(docs.digest(z.read(name)) == digest(value), f"{archive}: wrong bytes in {name}")
        require(z.read("SHA256SUMS") == docs.checksum_list(z), "invalid checksums")
        require(all(i.date_time == (1980, 1, 1, 0, 0, 0) for i in z.infolist()), "varying timestamp")
        return {"members": len(members), "links": docs.links(members, z.read)}


def sample_programs(install, small):
    return {**small, **{n + ".exe": install / (n + ".exe") for n in TARGETS if n != "lite"}}


def unpack_and_run(kits, work):
    root = work / "离线 安装" / "开发包"
    only = work / "离线 安装" / "运行样例"
    for archive, destination in ((KIT, root), (SAMPLES, only)):
        with zipfile.ZipFile(kits / archive) as z:
            entries = inventory(z)
            z.extractall(destination)
        extracted = {f.relative_to(destination).as_posix() for f in destination.rglob("*") if f.is_file()}
        require(extracted == entries, "lost members")
        docs.links(extracted, lambda name: member(destination, name).read_bytes())
    logs = work / "unpacked-commands"
    env = environment(logs)
    test = logs / "simple.lite"
    test.write_bytes(INPUT)
    for name in (*PROGRAMS, *TARGETS):
        exe = (root if name == "lite" else only) / (name + ".exe")
        if name in PROGRAMS:
            code, text = EXITS[name]
            require(run(logs / name, exe, [], logs, env, code=code) == text, name)
        elif name in ("lite", "native"):
            require(run(logs / name, exe, ["--version"], logs, env) == f"{name} {VERSION}\n".encode(), name)
        else:
            args = [test.name] if name in ("resolver", "checker") else []
            output = run(logs / name, exe, args, logs, env, data=b"" if args else INPUT)
            events = [json.loads(line, object_pairs_hook=unique) for line in output.splitlines()]
            last = events[-1]
            if name == "lexer":
                require(last == {"kind": "Eof", "start": len(INPUT), "end": len(INPUT)}, "wrong lexer result")
                require(any(e["kind"] == "Digits" and e["start"] == 21 for e in events), "missing literal")
            else:
                require(last["status"] == "ok" and not last["errors"] and not last["truncated"], name)
                if name == "parser":
                    require(last["version"] == 3 and any(e.get("text") == "Main" for e in events), name)
                elif name == "resolver":
                    require(any(e.get("role") == "read" and e["start"] == 32 and e["definition"]["start"] == 17
                                for e in events), name)
                else:
                    require(any(e["event"] == "Expression" and e["start"] == 32 and e["type"] == "int"
                                for e in events), name)
    for name, app in build_programs(root, work / "rebuilt", root).items():
        compare(only / name, app)
    return root, only


def pack(chain, work, *, audited=True):
    work.mkdir(parents=True)
    source = confirm(chain, audited)
    data = {"version": VERSION, "source": source, "chain": chain, "audit": audited, "copies": {}}
    files = docs.source_files()
    for number in ("C2", "C3"):
        install = chain / number / "install"
        out = work / number
        small = build_programs(install, out / "examples", ROOT)
        kit = kit_files(install, chain / "input.json", files)
        samples = sample_programs(install, small)
        records = {}
        for archive, members in ((KIT, kit), (SAMPLES, samples)):
            deterministic_zip(out / archive, members, checksums=True)
            records[archive] = dict(**describe_file(out / archive), **verify_zip(out / archive, members))
            if number == "C3":
                compare(work / "C2" / archive, out / archive)
        data["copies"][number] = records
        save(work / "archives.json", data)
    kit, samples = unpack_and_run(work / "C2", work)
    data.update(developer=kit, samples=samples, status="passed")
    save(work / "archives.json", data)
    return data


if __name__ == "__main__":
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("chain", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--development", action="store_true", help="local rehearsal without promotion")
    args = parser.parse_args()
    print(pack(args.chain.resolve(strict=True), args.out.resolve(), audited=not args.development)["developer"])
