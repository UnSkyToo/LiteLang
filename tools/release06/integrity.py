"""Offline candidate checks shared by release.py and check_delivery.py."""
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import stat
import zipfile

VERSION = "0.6.0"
FRONTENDS = ("lexer", "parser", "resolver", "checker")
DRIVERS = (*FRONTENDS, "native")
PROGRAMS = ("add", "player", "builder", "cycle", *DRIVERS)
KIT = f"lite-{VERSION}-windows-x64.zip"
SAMPLES = f"lite-samples-{VERSION}-windows-x64.zip"
RECORDS = f"reports-{VERSION}"
TOOLS = {"opt.exe", "llc.exe", "lld-link.exe"}
LIBS = {f"lite_{kind}{mode}.lib" for kind in ("rt", "gc") for mode in ("", "_test")}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def describe_file(path):
    with path.open("rb") as f:
        return {"bytes": os.fstat(f.fileno()).st_size, "sha256": hashlib.file_digest(f, "sha256").hexdigest()}


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate key {key}")
        result[key] = value
    return result


def read_json(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def checked_name(name):
    require(isinstance(name, str) and not set(name).intersection('\\:*?"<>|')
            and all(ord(ch) >= 32 for ch in name)
            and all(part not in ("", ".", "..") and part == part.rstrip(" .")
                    and not PureWindowsPath(part).is_reserved() for part in name.split("/")),
            f"unsafe relative name {name!r}")
    return name


def regular(path):
    # Windows junctions are reparse points even on Python 3.11 (no Path.is_junction).
    info = path.lstat()
    require(not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            and not stat.S_ISLNK(info.st_mode), f"linked path {path}")
    return info


def member(root, name):
    path = root
    for part in checked_name(name).split("/"):
        path /= part
        regular(path)
    require(path.is_file(), f"missing file {path}")
    return path


def inventory(archive):
    names = {}
    for entry in archive.infolist():
        name = checked_name(entry.orig_filename)
        require(name == entry.filename and name.casefold() not in names
                and not stat.S_ISLNK(entry.external_attr >> 16), f"duplicate or ambiguous member {name}")
        names[name.casefold()] = name
    return set(names.values())


def deterministic_zip(path, files, *, checksums=False):
    # Explicit ZipInfo keeps source mtimes, permissions, host OS and enumeration order out of ZIP bytes.
    sums = []
    with zipfile.ZipFile(path, "x", compression=zipfile.ZIP_DEFLATED) as z:
        def write(name, data):
            info = zipfile.ZipInfo(checked_name(name))
            info.create_system = 0
            info.external_attr = 0x20
            z.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED)
        for name, value in sorted(files.items()):
            data = value if isinstance(value, bytes) else value.read_bytes()
            write(name, data)
            if checksums:
                sums.append(f"{hashlib.sha256(data).hexdigest()}  {name}\n")
        if checksums:
            write("SHA256SUMS", "".join(sums).encode())
        inventory(z)


def metadata(path):
    rows = unique(line.split("=", 1) for line in path.read_text(encoding="utf8").splitlines())
    require(rows.get("target") == "x86_64-pc-windows-msvc", path)
    return rows


def toolchain(root, runtime):
    """Admit only the native tools and the four archives bound to the current C inputs."""
    regular(root)
    files = {}
    for path in root.rglob("*"):
        regular(path)
        if path.is_file():
            rel = checked_name(path.relative_to(root).as_posix())
            files[rel] = path
    llvm = metadata(files["bin/llvm.txt"])
    rt = metadata(files["lib/runtime.txt"])
    require(llvm.get("version") == "20.1.8" and rt.get("abi") == "lite-win64-6", "toolchain version/ABI")
    expected = {"bin/llvm.txt", "lib/runtime.txt"}
    for folder, required, spec in (("bin", TOOLS, llvm), ("lib", LIBS, rt)):
        for name in required:
            key = folder + "/" + name
            require(describe_file(files[key])["sha256"] == spec["sha256." + name], key)
            expected.add(key)
    sources = {p.name: p for p in runtime.iterdir() if p.suffix in (".c", ".h")}
    recorded = {k.removeprefix("sha256.") for k in rt if k.startswith("sha256.") and k.endswith((".c", ".h"))}
    require(recorded == sources.keys(), f"runtime input set changed: {recorded ^ sources.keys()}")
    for name, source in sources.items():
        require(rt["sha256." + name] == describe_file(source)["sha256"],
                f"stale runtime, run tools/setup-runtime.ps1 ({name})")
    notices = {"licenses/LLVM.txt", "licenses/LLD.txt", "licenses/THIRD-PARTY.txt"}
    for name in notices:
        require(describe_file(files[name])["sha256"] == llvm["sha256." + Path(name).name], name)
    require(files.keys() == expected | notices, f"unlisted toolchain files {files.keys() - expected - notices}")
    return {"toolchain/" + name: path for name, path in files.items()}


def check_evidence(index, baseline, repository, candidate):
    for key in ("version", "sources_sha256", "archives"):
        require(index[key] == baseline[key], f"evidence for different {key}")
    items = index["items"]
    require(isinstance(items, dict) and set(items) == {f"A{i:02d}" for i in range(1, 37)},
            "expected exactly A01-A36")
    verified = {}
    for number, item in sorted(items.items()):
        require(item["status"] == "passed", f"{number} did not pass")
        for key in ("command", "inputs", "expected", "actual"):
            require(isinstance(item[key], str) and item[key].strip(), f"{number} missing {key}")
        require(isinstance(item["records"], dict) and item["records"], f"{number} missing raw records")
        for name, expected in item["records"].items():
            if name not in verified:
                root = candidate if name.startswith(RECORDS + "/") else repository
                path = member(root, name)
                if root == repository:
                    require(not path.is_relative_to(candidate / RECORDS) and
                            path not in (candidate / KIT, candidate / SAMPLES),
                            f"record would move during publication: use {RECORDS}/... for versioned reports")
                verified[name] = describe_file(path)
            require(verified[name] == expected and expected["bytes"] > 0, f"{number} changed record {name}")
    return len(verified)


def install(stage, dist):
    """Windows rename fails on conflict. The checked reports directory is the last commit marker."""
    regular(dist)
    regular(stage)
    targets = [(stage / name, dist / name) for name in (KIT, SAMPLES, RECORDS)]
    for source, target in targets:
        info = regular(source)
        if source.name != RECORDS:
            require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, f"not an independent ZIP: {source}")
        require(not os.path.lexists(target), f"refusing to overwrite {target}")
    moved = []
    try:
        for source, target in targets:
            identity = source.stat()
            source.rename(target)
            moved.append((source, target, identity))
    except BaseException:
        for source, target, identity in reversed(moved):
            require(os.path.samestat(target.lstat(), identity), f"publication conflict at {target}")
            target.rename(source)
        raise
