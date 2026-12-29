"""Construct a closed set of inputs and audit actual process and file use."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess


LOCK = "lite.toolchain.lock"
STD = ("ascii", "binary", "env", "fs", "identity", "io", "path", "process")
FIXED = dict(format="1", platform="windows-x64", abi="lite-win64-6", cpu="x86-64",
             profiles="legacy:none:2,fast-build:none:0,speed:O2:2,size:Oz:2", linker="msvc")
REQUIRED = {"seed", "native", "std", "opt", "llc", "link", "rt"}
LIBS = {"libcmt", "libvcruntime", "libucrt", "oldnames", "kernel32", "bcrypt", "ntdll", "uuid"}
LIBS = {"lib." + name + ".lib" for name in LIBS}
WRITE = 0x50010006  # GENERIC_WRITE | GENERIC_ALL | DELETE | WRITE_DATA | APPEND_DATA
READ = 0x90000001  # GENERIC_READ | GENERIC_ALL | READ_DATA


class Violation(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise Violation(message)


def save(path, value):
    with path.open("x", encoding="ascii", newline="\n") as output:
        json.dump(value, output, indent=2, default=str)
        output.write("\n")


def hashfile(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def lock_fields(data):
    values = {}
    require(data.endswith(b"\n") and b"\r" not in data, "lock needs LF records")
    for row in data[:-1].decode("ascii").split("\n"):
        key, sep, value = row.partition("=")
        require(sep and key not in values, f"bad lock record {key}")
        if key in FIXED:
            require(value == FIXED[key], f"unexpected locked {key}")
        else:
            require(key in REQUIRED | LIBS | {"gc", "rt_test", "gc_test"} or
                    re.fullmatch(r"dep\.(opt|llc|link)\.[a-z0-9_-][a-z0-9_.-]*\.(dll|exe)", key),
                    f"unknown locked key {key}")
            require(re.fullmatch(r"[0-9a-f]{64}", value), f"bad locked digest {key}")
        values[key] = value
    missing = REQUIRED.union(FIXED, LIBS) - values.keys()
    require(not missing, f"missing locked keys {sorted(missing)}")
    return values


def sources(root):
    """Whitelist only ordinary source files. Do not traverse directory junctions."""
    inputs = {}
    for base, dirs, files in os.walk(root, onerror=fail_walk):
        for name in dirs + files:
            path = Path(base) / name
            if path.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
                raise Violation(f"reparse point in input: {path}")
            if name in files and name.endswith(".lite"):
                inputs[path.relative_to(root)] = path.read_bytes()
    return inputs


def fail_walk(error):
    raise error


def project_inputs(manifest):
    import tomllib
    root = manifest.parent
    data = manifest.read_bytes()
    parsed = tomllib.loads(data.decode("utf-8-sig"))
    require(parsed["project"]["source"] == "src" and
            parsed["targets"]["lexer"] == "cmd.lexer" and
            parsed["targets"]["native"] == "cmd.native", "expected selfhost lexer/native targets")
    tree = root / "src"
    require(tree.resolve(strict=True) == tree, "redirected src directory")
    files = {Path("lite.toml"): data, Path(LOCK): (root / LOCK).read_bytes()}
    files.update({Path("src") / name: raw for name, raw in sources(tree).items()})
    return files


def prepare(work, files):
    work.mkdir()
    for name, raw in files.items():
        path = work / name
        require(path.is_relative_to(work) and ".." not in path.parts, f"invalid input: {name}")
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as dest:
            dest.write(raw)


def clean_env(temp):
    return {"SystemRoot": os.environ["SystemRoot"], "TEMP": str(temp), "TMP": str(temp)}


class Tools:
    """One copy per run of locked generic tools, prebuilt runtime and SDK libs."""

    def __init__(self, root, lock, seed):
        self.root = root
        self.files = {}
        self.lock = lock
        self.tools = {}
        self.origins = {}
        chain = os.environ.get("LITE_TOOLCHAIN")
        if not chain:
            chain = seed.parent / "toolchain"
            if not chain.is_dir():
                chain = seed.parent.parent / "toolchain"
        chain = Path(chain).resolve(strict=True)
        # Discovery belongs to preparation. Never forward the seed or its JSON
        # to a build. Digest every installed file against the supplied lock.
        cmd = [str(seed), "toolchain", "show", "--json", "--max-bytes", "65536"]
        found = subprocess.run(cmd, cwd=root.parent, capture_output=True, timeout=90)
        save(root.parent / "discovery.json", dict(argv=cmd, exit=found.returncode,
             stdout=found.stdout.decode(), stderr=found.stderr.decode(errors="replace")))
        if found.returncode:
            raise OSError("cannot locate locked tools, see discovery.json")
        discovered = json.loads(found.stdout)["files"]
        require({k for k in discovered if k.startswith("dep.")} ==
                {k for k in lock if k.startswith("dep.")}, "undeclared or missing tool dependency")
        link = Path(discovered["link"]["path"])
        for key in ("opt", "llc"):
            src = Path(discovered[key]["path"])
            self.tools[key] = self.install(src, Path("bin", key + ".exe"), key)
        self.tools["link"] = self.install(link, Path("msvc/link.exe"), "link")
        self.runtime = self.install(chain / "lib/lite_rt.lib", Path("lib/lite_rt.lib"), "rt")
        for name in ("bin/llvm.txt", "lib/runtime.txt"):
            self.install(chain / name, Path(name))
        for key in sorted(lock):
            if key.startswith("lib."):
                name = key[4:]
                lib = Path(discovered[key]["path"])
                self.install(lib, Path("sdk", name), key)
            elif key.startswith("dep."):
                _, tool, name = key.split(".", 2)
                src = self.origins[tool].parent / name
                self.install(src, self.tools[tool].relative_to(root).parent / name, key)
        save(root.parent / "tool-sources.json", self.origins)
        save(root.parent / "tool-hashes.json", {str(p): v for p, v in self.files.items()})

    def install(self, source, name, key=None):
        source = source.resolve(strict=True)
        dest = self.root / name
        self.origins[key or str(name)] = source
        expected = self.lock[key] if key else hashfile(source)
        if dest not in self.files:
            dest.parent.mkdir(parents=True, exist_ok=True)
            with source.open("rb") as stream, dest.open("xb") as out:
                shutil.copyfileobj(stream, out)
            self.files[dest] = hashfile(dest)
        require(self.files[dest] == expected, f"dependency mismatch: {source}")
        return dest

    def environment(self, temp):
        return dict(clean_env(temp), LITE_TOOLCHAIN=str(self.root), LIB=str(self.root / "sdk"),
                    LITE_LINK=str(self.tools["link"]),
                    PATH=os.pathsep.join(map(str, (self.root / "bin", self.root / "msvc"))))

    def recheck(self):
        require({p: hashfile(p) for p in self.root.rglob("*") if p.is_file()} == self.files,
                "tool inputs changed during the run")


class Boundary:
    """Inspect open handles before the calling thread resumes. Reject unknown inputs."""

    def __init__(self, driver, work, tools, previous=()):
        self.driver = driver
        self.tools = tools
        self.work = work
        self.previous = set(previous)
        self.images = {}
        self.hosted = {}
        self.system = Path(os.environ["SystemRoot"]).resolve()
        self.console = self.system / "System32/conhost.exe"
        self.allowed = {driver, self.console, *tools.tools.values()}
        self.parents = set(work.parents) | set(tools.root.parents) | set(driver.parents)

    def __call__(self, row):
        kind = row["kind"]
        if kind not in ("image", "open", "start"):
            return
        require(row["path"], f"unresolved {kind}")
        path = Path(row["path"])
        pid = row["pid"]
        if kind == "start":
            if path == self.console:
                # Windows attaches a headless system console for CREATE_NO_WINDOW.
                require(self.images.get(row["parent"]) in self.tools.tools.values() and
                        len(row["argv"]) == 2 and re.fullmatch(r"0x[0-9a-fA-F]+", row["argv"][1]),
                        "unexpected console process")
                self.hosted[pid] = self.images[row["parent"]]
            self.images[pid] = path
            require(path in self.allowed, f"unexpected process: {path}")
            return
        access = row.get("access", 0)
        if self.images[pid] == self.console:
            if path == self.hosted[pid] and not access & WRITE:
                return
            packs = Path(os.environ["ProgramFiles"]) / "WindowsApps"
            if (path.is_relative_to(packs) and path.name.lower() == "conhost.exe.mui"
                    and path.relative_to(packs).parts[0].startswith("Microsoft.LanguageExperiencePack")
                    and not access & WRITE):
                return
            require(path.is_relative_to(self.system) or path.is_dir(), f"console input: {path}")
            if (path == self.console or path == self.system) and not access & WRITE:
                return
        if path.is_relative_to(self.work):
            require(kind != "image", f"unexpected project image {path}")
            require("cache" not in (part.lower() for part in path.relative_to(self.work).parts),
                    f"cache access: {path}")
            if path in self.previous:
                require(path.name == "current.json" or not access & READ,
                        f"read previous generation: {path}")
            if self.images[pid] != self.driver:
                require(path.suffix.lower() not in (".toml", ".lite", ".lock", ".json"),
                        f"compiler input forwarded to tool: {path}")
            return
        require(not access & WRITE, f"write outside build: {path}")
        if path == self.driver or path in self.tools.files:
            return
        if path in self.parents or (path.is_relative_to(self.tools.root) and path.is_dir()):
            require(path.is_dir() and kind == "open", f"invalid ancestor: {path}")
            return
        if path.is_relative_to(self.system) and path.suffix.lower() in {
            ".dll", ".nls", ".sdb", ".mui", ".drv", ".manifest", ".tlb",
        }:
            return
        raise Violation(f"unapproved {kind}: {path}")


def audit(events, driver, tools, required, profile, rejected, mir=False):
    console = Path(os.environ["SystemRoot"]) / "System32/conhost.exe"
    hosts = [r for r in events if r["kind"] == "start" and Path(r["path"]) == console]
    starts = [r for r in events if r["kind"] == "start" and Path(r["path"]) != console]
    expected = [driver] if rejected or mir else [driver, *tools.tools.values()]
    require([Path(r["path"]) for r in starts] == expected, "missing, additional or reordered process")
    for row in starts[1:]:
        require(row["parent"] == starts[0]["pid"], "indirect tool invocation")
    exits = [r for r in events if r["kind"] == "exit"]
    require(sorted(r["pid"] for r in exits) == sorted(r["pid"] for r in starts + hosts) and
            all(r["code"] == (int(rejected) if r["pid"] == starts[0]["pid"] else 0)
                for r in exits), "unexpected process exit")
    opens = [r for r in events if r["kind"] == "open"]

    def paths(index, flags):
        return {Path(r["path"]) for r in opens if r["pid"] == starts[index]["pid"]
                and r["access"] & flags}

    missing = set(required) - paths(0, READ)
    require(not missing, f"missing actual compiler reads: {missing}")
    if rejected or mir:
        return
    opt, llc, link = [s["argv"][1:] for s in starts[1:]]
    pipeline = {"dev": "verify,verify", "release": "verify,default<O2>,verify",
                "size": "verify,default<Oz>,verify"}[profile]
    require([v for v in opt if v.startswith("-passes=")] == ["-passes=" + pipeline],
            f"unverified/wrong LLVM pipeline: {opt}")
    require([v for v in llc if v.startswith("-O")] == ["-O=0" if profile == "dev" else "-O=2"]
            and "-filetype=obj" in llc and "-mcpu=x86-64" in llc, f"wrong llc options: {llc}")
    require("/brepro" in [v.lower() for v in link] and tools.runtime in paths(3, READ),
            "missing reproducible link or precompiled runtime")
    for index, suffix in enumerate((".ll", ".ll", ".obj")):
        written = set()
        for row in opens:
            if row["pid"] == starts[index]["pid"] and row["access"] & WRITE and row["file_id"]:
                written.add(row["file_id"])
            if (row["pid"] == starts[index + 1]["pid"] and row["access"] & READ
                    and Path(row["path"]).suffix == suffix and row["file_id"] in written):
                break
        else:
            raise Violation(f"missing stage {index} {suffix} handoff")
    require({".exe", ".map"} <= {p.suffix for p in paths(3, WRITE)}, "missing linker outputs")
