"""A30. Compare original locked release artifacts in two fresh trees per backend."""
import argparse
from io import BytesIO
from pathlib import Path
import re
import sys
import tomllib
import zipfile
import zlib

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from v06_measure.common import (Failure, LOCK, NEW_FLAGS, artifacts, check_identity, compiler, describe,
                                execute, file_info, materialize, release_config, require, result, run,
                                runtime_path)
from v06_measure.images import companions, pdb_field, pe_info, sections

STRICT = ("ir", "object", "exe", "archive")
LAYERS = ("ir", "object", "exe", "map", "pdb")


def snapshot(project):
    raw = project.read_bytes()
    manifest = tomllib.loads(raw.decode("utf-8-sig"))
    source = manifest["project"]["source"]
    targets = manifest["targets"]
    require(re.fullmatch(r"[a-z][a-z0-9_]*(/[a-z][a-z0-9_]*)*", source)
            and targets and all(re.fullmatch("[a-z][a-z0-9_]*", t) for t in targets),
            "invalid source or target")
    files = {project.name: raw, LOCK: project.with_name(LOCK).read_bytes()}
    root = project.parent / source
    require(root.resolve() == root and root.is_dir(), "linked or missing source tree")
    for path in root.rglob("*"):
        require(path.resolve() == path, f"linked source path {path}")
        if path.is_file() and path.suffix.lower() == ".lite":
            files[path.relative_to(project.parent).as_posix()] = path.read_bytes()
    require(len(files) > 2 and files[LOCK], "empty sources or lock")
    return files, targets


def locked_inputs(exe, engine, raw):
    values = check_identity(raw, engine, file_info(exe)["sha256"])
    runtime = file_info(runtime_path(exe))
    require(runtime["sha256"] == values.get("rt"), "runtime identity mismatch")
    return runtime


def archive(path, members):
    # A target-set distribution for this check. No package staging or dist writes.
    with zipfile.ZipFile(path, "x") as writer:
        for target in sorted(members):
            entry = zipfile.ZipInfo(target + ".exe", (2000, 1, 1, 0, 0, 0))
            entry.create_system = 0
            entry.external_attr = 0x20
            writer.writestr(entry, members[target]["exe"].read_bytes(),
                            compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    with zipfile.ZipFile(path) as reader:
        require(reader.namelist() == [t + ".exe" for t in sorted(members)],
                "archive member mismatch")
        for name, paths in members.items():
            require(reader.read(name + ".exe") == paths["exe"].read_bytes(),
                    f"bad archive payload {name}")
    return path


def reason(kind, data, at):
    if at == len(data):
        return "end of file"
    if kind in ("ir", "map"):
        line = 1 + data.count(b"\n", 0, at)
        return f"{kind} line {line}"
    if kind == "archive":
        try:
            with zipfile.ZipFile(BytesIO(data)) as bundle:
                for item in bundle.infolist():
                    # Our writer emits ASCII names, no extra fields and no descriptors.
                    delta = at - item.header_offset
                    header = 30 + len(item.filename) + len(item.extra)
                    if 0 <= delta < header:
                        return f"ZIP local header for {item.filename} + {delta}"
                    if header <= delta < header + item.compress_size:
                        return f"ZIP compressed payload of {item.filename} + {delta-header}"
                return "ZIP central directory or end record"
        except zipfile.BadZipFile:
            return "invalid ZIP structure"
    try:
        if kind == "pdb":
            return pdb_field(data, at)
        if kind == "exe":
            pe = pe_info(data)
            for header in [pe, *pe["debug"]]:
                if 0 <= at - header["timestamp_offset"] < 4:
                    return "PE timestamp or /Brepro hash"
            if "rsds_offset" in pe and 0 <= at - pe["rsds_offset"] < pe["rsds_size"]:
                return "CodeView identity or PDB path"
            table = pe["sections"]
        else:
            if 4 <= at < 8:
                return "COFF timestamp"
            table = sections(data)
        for section in table:
            if 0 <= at - section["offset"] < section["raw"]:
                return f"{kind} section {section['name']}"
    except (Failure, ValueError):
        return f"invalid {kind} header"
    return f"{kind} header, padding or auxiliary data"


def compare(left, right, kind):
    a, b = left.read_bytes(), right.read_bytes()
    row = dict(layer=kind, required_equal=kind in STRICT, equal=a == b,
               left=dict(path=str(left), **describe(a)), right=dict(path=str(right), **describe(b)))
    if a != b:
        at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        row["first_difference"] = dict(offset=at, left=a[at] if at < len(a) else None,
                                       right=b[at] if at < len(b) else None,
                                       left_field=reason(kind, a, at), right_field=reason(kind, b, at))
    return row


def no_cache(folder, data, engine):
    if engine == "seed":
        require(data["cache"]["enabled"] is False, "seed cache enabled")
        for item in data["outputs"]:
            actions = item["phases"]
            require([p["phase"] for p in actions] == ["emit", "object", "link"]
                    and all(p.get("result") == "rebuilt" and p.get("reason") == "disabled"
                            for p in actions), "missing evidence of disabled seed cache")
    else:
        require(data["cache"] == "disabled" and
                [e["stage"] for e in data["phases"]] == ["opt", "llc", "link"]
                and all(e["exit"] == 0 for e in data["phases"]), "incomplete uncached selfhost build")
    require(not any(p.suffix == ".blob" or p.name == "cache" for p in (folder / ".lite").rglob("*")),
            "cache files found after --no-cache")


def build(report, base, project, engine, exe, files, names, side, no_gc):
    folder = base / engine / ("a" if side == 1 else "路径 b")
    order = materialize(folder, files, reverse=side == 2)
    runtime = locked_inputs(exe, engine, files[LOCK])
    args = [exe, "build", "--project", folder / project, "--json", *NEW_FLAGS,
            "--no-cache", "--reproducible"]
    if no_gc:
        args.append("--no-gc")
    if engine == "seed":
        args.extend(["--all-targets", "--jobs", str(side), "--timings"])
    else:
        args.extend(["--target", names[0]])
    row = run(report, folder, args, engine=engine, side=side, creation_order=order, runtime=runtime)
    data = result(row, engine)
    config = release_config(data, engine)
    require(config["reproducible"] is True and (not no_gc or config["no_gc"] is True),
            "incorrect reproducibility or GC mode")
    if engine == "seed":
        require(data["jobs"] == side and data["timings"]["workers"] == min(side, len(names)),
                "wrong worker count")
    previous = report.setdefault("configuration", {}).setdefault(engine, config)
    require(previous == config, "configuration changed between builds")
    outputs = data["outputs"] if engine == "seed" else [data]
    require([o.get("target") for o in outputs] == names, "missing, duplicate or reordered targets")
    no_cache(folder, data, engine)
    require(runtime == locked_inputs(exe, engine, files[LOCK]), "runtime identity changed")
    after, _ = snapshot(folder / project)
    require(after == files, "source or lock changed during build")
    paths = {o["target"]: artifacts(folder, o, LAYERS) for o in outputs}
    require(len({p for obj in paths.values() for p in obj.values()}) == len(paths) * len(LAYERS),
            "different targets alias one artifact")
    return paths, archive(folder / "programs.zip", paths)


def inspect_pair(report, engine, left, right):
    a, za = left
    b, zb = right
    rows = report["comparisons"]
    start = len(rows)
    for name in a:
        for kind in LAYERS:
            rows.append(dict(engine=engine, target=name, **compare(a[name][kind], b[name][kind], kind)))
    rows.append(dict(engine=engine, **compare(za, zb, "archive")))
    for row in rows[start:]:
        if not row["equal"] and row["required_equal"]:
            report.setdefault("first_difference", dict(engine=engine, target=row.get("target"),
                              layer=row["layer"], **row["first_difference"]))
    for index, group in enumerate((a, b)):
        for name, paths in group.items():
            entry = dict(engine=engine, target=name, side=index + 1)
            report["matches"].append(entry)
            entry.update(companions(paths))
            if not entry["pdb_matches"] or not entry["map"]["matches"]:
                raise Failure(f"{engine} {name} mismatched PDB or map, side {index+1}", code=1)
    if "first_difference" in report:
        raise Failure(f"{engine} differs in required original bytes", "diverged", 1)


def verify(args, base, report):
    project = args.project.resolve(strict=True)
    files, targets = snapshot(project)
    native = args.native_target or ("lexer" if "lexer" in targets else next(iter(targets)))
    require(native in targets, "native target absent from manifest")
    no_gc = targets.get("lexer") == "cmd.lexer"
    report.update(inputs={k: describe(v) for k, v in files.items()}, comparisons=[], matches=[],
                  required_equal=STRICT, observational=["map", "pdb"],
                  archive=dict(members="sorted target executables only", date="2000-01-01",
                               create_system=0, attributes=32, deflate=9, zlib=zlib.ZLIB_RUNTIME_VERSION),
                  runtime="prebuilt input, not rebuilt", native_target=native,
                  parallelism="seed jobs 1 and 2, selfhost single target serial")
    for engine, names in (("seed", sorted(targets)), ("selfhost", [native])):
        exe = compiler(report, engine, files[LOCK])
        pairs = [build(report, base, project.name, engine, exe, files, names, side, no_gc)
                 for side in (1, 2)]
        inspect_pair(report, engine, *pairs)
    require(snapshot(project)[0] == files, "project changed during verification")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for flag in ("--repro", "--all-targets", "--locked"):
        parser.add_argument(flag, action="store_true", required=True)
    parser.add_argument("--project", type=Path, required=True)
    parser.add_argument("--native-target")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--json-version", choices=["2"])
    options = parser.parse_args()
    options.json |= options.json_version is not None
    sys.exit(execute("repro", options, verify))
