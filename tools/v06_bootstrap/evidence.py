"""Independent observations for publication, COFF, no-GC and the selected target."""
import json
from pathlib import Path
import re
import struct

from .isolation import require, hashfile

LEXER = {"Main", "ScanCode", "NextStringPart", "WriteJsonValue", "EmitTokenAndParts"}


def graph_facts(graph):
    require(graph["version"] == 2 and graph["command"] == "emit_mir"
            and graph["target"] == "lexer" and graph["snapshot"] and graph["layouts"],
            "missing full lexer MIR")
    ids = [item["identity"]["instance"] for item in graph["instances"]]
    names = [item["identity"]["function"] for item in graph["instances"]]
    require(ids == list(range(len(ids))) and LEXER <= set(names), "missing MIR instances")
    bodies = graph["bodies"]
    expected = {i for i, item in enumerate(graph["instances"]) if not item["abi"]["external"]}
    require({b["instance"] for b in bodies} == expected and len(bodies) == len(expected),
            "incomplete or repeated MIR bodies")
    for body in bodies:
        blocks = body["blocks"]
        require(body["stage"] == "concrete" and 0 <= body["entry"] < len(blocks),
                "unverified MIR stage or entry")
        for index, block in enumerate(blocks):
            require(block["block"] == index and block["term"] and
                    0 <= block["first"] <= block["end"] <= len(body["code"]), "bad MIR block")
    return dict(names=names, bodies=len(bodies), blocks=sum(len(b["blocks"]) for b in bodies),
                locals=sum(len(b["locals"]) for b in bodies),
                instructions=sum(len(b["code"]) for b in bodies))


def instance_facts(document, lexer):
    require(document["version"] == 2 and document["backend"] == "selfhost" and
            document["abi"] == "lite-win64-6" and document["mir"]["verified"] is True,
            "missing MIR verification")
    items = document["instances"]
    require(items and [r["id"] for r in items] == list(range(len(items))), "invalid instance IDs")
    names = [r["name"] for r in items]
    edges = set()
    for row in document["edges"]:
        a, b = row["from"], row["to"]
        require(0 <= a < len(items) and 0 <= b < len(items), "invalid instance edge")
        edges.add((names[a], names[b]))
    if lexer:
        require(document["target"] == "lexer" and LEXER <= set(names)
                and {("ScanCode", "EmitTokenAndParts"), ("EmitTokenAndParts", "ScanCode")} <= edges,
                "missing lexer instances or recursive edges")
    return dict(names=names, **{key: document["mir"][key]
                                for key in ("bodies", "blocks", "locals", "instructions")})


def decode(data):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "duplicate JSON field")
        return result
    return json.loads(data.decode("utf8"), object_pairs_hook=unique)


def symbols(data):
    machine, sections, _, pos, count, optional, _ = struct.unpack_from("<HHIIIHH", data)
    strings = pos + 18 * count
    require(machine == 0x8664 and sections and optional == 0 and pos >= 20 + sections * 40
            and count and strings + 4 <= len(data), "invalid x64 COFF")
    length, = struct.unpack_from("<I", data, strings)
    require(4 <= length <= len(data) - strings, "bad string table")
    names = []
    main = False
    while pos < strings:
        field, _, sec, _, storage, aux = struct.unpack_from("<8sIhHBB", data, pos)
        if field[:4] == bytes(4):
            offset = int.from_bytes(field[4:], "little")
            require(4 <= offset < length, "bad COFF symbol name offset")
            name = data[strings + offset:data.index(b"\0", strings + offset, strings + length)]
        else:
            name = field.rstrip(b"\0")
        require(not name.startswith(b"lite_gc_"), f"unexpected tracing symbol {name}")
        if storage == 2:
            names.append(name.decode("utf8"))
            main |= name in (b"main", b"wmain") and 0 < sec <= sections
        pos += 18 * (1 + aux)
    require(pos == strings and main, "missing COFF main definition or truncated symbols")
    return names


def pe(data):
    start, = struct.unpack_from("<I", data, 60)
    require(data[:2] == b"MZ" and start >= 64 and data[start:start+6] == b"PE\0\0\x64\x86"
            and data[start+24:start+26] == b"\x0b\x02" and data[start+92:start+94] == b"\3\0",
            "not an x64 console PE32+ executable")


def result_path(work, value):
    path = Path(value.removeprefix("\\\\?\\"))
    require(path.is_absolute() and path.resolve(strict=True) == path and path.is_file()
            and path.is_relative_to(work / ".lite") and path.stat().st_nlink == 1
            and path.stat().st_size, f"unexpected published path: {path}")
    return path


def publication(work, report, lexer, mir=False):
    native = report["backend"] == "selfhost"
    require(report["ok"] is True and report["generation"] and not report["diagnostics"],
            "missing generation, failed build or unexpected diagnostics")
    if native:
        require(report["publication"] == "published" and report["cache"] == "disabled",
                "unpublished generation or enabled cache")
        require(report["config"]["no_gc"] is True and report["config"]["gc"] is False and
                report["config"]["locked"] is True and report["config"]["reproducible"] is True,
                "configuration differs from request")
    else:
        require(report["cache"]["enabled"] is False, "seed cache enabled")
    manifest = result_path(work, report["manifest"])
    pointer = decode(manifest.read_bytes())
    require(pointer["generation"] == report["generation"], "manifest points to wrong generation")
    keys = ["mir"] if mir else ["exe", "ir", "object", "map", "instances"]
    paths = {k: result_path(work, report["artifacts"][k]) for k in keys}
    output = result_path(work, report["output"])
    require(paths[keys[0]] == output and len(set(paths.values())) == len(paths),
            "inconsistent output and artifacts")
    if native:
        require(all(pointer[key] == report[key] for key in ("output", "artifacts", "sha256", "snapshot")),
                "wrong current generation")
    else:
        require(any(row["output"] == report["output"] and row["artifacts"] == report["artifacts"]
                    for row in pointer["outputs"]), "seed manifest lacks requested output")
    hashes = {k: hashfile(p) for k, p in paths.items()}
    if native:
        for k, value in hashes.items():
            require(report["sha256"][k] == value, f"published digest mismatch: {k}")
    evidence = dict(generation=report["generation"], manifest=hashfile(manifest), artifacts=hashes)
    if mir:
        graph = decode(output.read_bytes())
        evidence["mir"] = graph_facts(graph)
        return output, evidence
    pe(output.read_bytes())
    evidence["symbols"] = symbols(paths["object"].read_bytes())
    mapped = paths["map"].read_bytes()
    require(re.search(rb"\sw?main\s", mapped) and b"lite_gc_" not in mapped and
            b"lite_gc." not in mapped.lower(), "map lacks main or contains tracing runtime")
    ir = paths["ir"].read_bytes()
    require(b'x86_64-pc-windows-msvc' in ir and re.search(rb"@w?main\(", ir), "missing x64 IR or main")
    instances = decode(paths["instances"].read_bytes())
    require(bool(instances), "missing instances")
    if native:
        evidence["mir"] = instance_facts(instances, lexer)
    if lexer:
        raw = json.dumps(instances)
        for name in ("Main", "ScanCode", "NextStringPart", "WriteJsonValue"):
            require(name in raw, f"missing lexer instance: {name}")
        require(not re.search(r'"requires_gc": true', raw), "GC instance in no-GC lexer")
        require(b"lite_rt" in mapped.lower(), "runtime not in lexer map")
    return output, evidence


def inventory(work):
    return {p: hashfile(p) for p in work.rglob("*") if p.is_file()
            and (p.is_relative_to(work / ".lite") or p.suffix.lower() not in {".lite", ".toml", ".lock"})}


def rejected_build(work, before, report, invalid_at=None):
    require(report["ok"] is False and report["status"] == "source_error"
            and not report.get("output") and not report.get("artifacts")
            and report.get("publication") == "not_published" and report["diagnostics"],
            "expected source rejection without publication")
    require(before == inventory(work), "failed build changed published files")
    if invalid_at is not None:
        require(any(d["code"] == "E0103" and Path(d["primary"]["file"]).name == "scan.lite"
                    and d["primary"]["start"] == invalid_at
                    and d["primary"]["end"] == invalid_at + len("unknownLetter")
                    for d in report["diagnostics"]), "wrong diagnostic for invalid edit")
