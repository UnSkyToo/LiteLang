"""Read the program module's original MSF/DBI/C13 records, with no symbol server."""
from pathlib import Path
import re

from v06_measure.common import Failure, require
from v06_measure.images import companions, msf_directory, number, sections


class WrongPair(Failure):
    pass


def streams(raw):
    size, directory, count, _ = msf_directory(raw)
    cursor = (count + 1) * 4
    entries = []
    for i in range(count):
        length = number(directory, 4 * (i + 1))
        if length == 0xffffffff:
            length = 0
        require(length <= len(raw), "oversized PDB stream")
        pages = []
        for _ in range(0, length, size):
            offset = number(directory, cursor) * size
            require(offset + size <= len(raw), "invalid stream page")
            pages.append(offset)
            cursor += 4
        entries.append((length, pages))

    def read(index):
        length, pages = entries[index]
        return b"".join(raw[off:off + size] for off in pages)[:length]
    return read


def names(info, stream):
    # Named stream hash table. Pairs follow the present and deleted bit sets.
    strings = info[32:32 + number(info, 28)]
    pos = 32 + len(strings)
    entries = number(info, pos)
    pos += 8
    for _ in range(2):
        pos += 4 + number(info, pos) * 4
    indices = []
    for _ in range(entries):
        off = number(info, pos)
        if strings[off:strings.index(0, off)] == b"/names":
            indices.append(number(info, pos + 4))
        pos += 8
    require(len(indices) == 1, "missing or ambiguous /names")
    data = stream(indices[0])
    require(number(data, 0) == 0xeffeeffe and number(data, 8) <= len(data) - 12, "bad string table")
    return data[12:12 + number(data, 8)]


def records(raw):
    stream = streams(raw)
    table = names(stream(1), stream)
    dbi = stream(3)
    # The first DBI module is the compiled program, before CRT libraries.
    require(number(dbi, 24) >= 64 and number(dbi, 64 + 48, 2) == 3, "unexpected DBI module")
    mod = stream(number(dbi, 64 + 34, 2))
    start = number(dbi, 64 + 36) + number(dbi, 64 + 40)
    end = start + number(dbi, 64 + 44)
    require(number(mod, 0) == 4 and start < end <= len(mod), "invalid module bounds")
    chunks = {}
    while start < end:
        kind = number(mod, start)
        length = number(mod, start + 4)
        start += 8
        require(start + length <= end, "short C13 subsection")
        chunks.setdefault(kind, []).append(mod[start:start + length])
        start += (length + 3) & ~3
    require(len(chunks[0xf4]) == 1, "ambiguous checksums")
    checksums = chunks[0xf4][0]
    files = {}
    for i in range(0, len(checksums), 40):
        offset = number(checksums, i)
        require(i + 40 <= len(checksums) and checksums[i + 4:i + 6] == b"\x20\x03",
                "expected SHA-256")
        name = Path(table[offset:table.index(0, offset)].decode()).name
        files[i] = (name, checksums[i + 6:i + 38].hex())
    return files, chunks


def locations(chunks, files, segment, start, length):
    for data in chunks[0xf2]:
        base, size = number(data, 0), number(data, 8)
        require(number(data, 4, 2) == segment and start <= base < base + size <= start + length,
                "C13 address outside program")
        columns = number(data, 6, 2) & 1
        pos = 12
        while pos < len(data):
            name = files[number(data, pos)][0]
            count = number(data, pos + 4)
            block = number(data, pos + 8)
            require(block == 12 + count * (8 + 4 * columns) and pos + block <= len(data),
                    "invalid line records")
            for i in range(count):
                line = pos + 12 + i * 8
                delta = number(data, line)
                require(delta < size, "line outside function")
                column = number(data, pos + 12 + count * 8 + i * 4, 2) if columns else None
                yield base + delta, name, number(data, line + 4) & 0xffffff, column
            pos += block


def check(paths, sources, entry, mode, linker):
    evidence = companions(paths)
    pe = evidence["pe"]
    mapping = evidence["map"]
    require(pe["pdb_name"] == paths["pdb"].name, "PDB name mismatch")
    if not evidence["pdb_matches"]:
        raise WrongPair("PDB identity")
    text = paths["map"].read_bytes()
    repro = linker == "lld" and b"Timestamp is 00000000 (Repro mode)" in text
    require(mapping["matches"] or (repro and mapping["timestamp"] == 0 and
            any(d["kind"] == 16 for d in pe["debug"]) and mapping["entry"] == pe["entry"]
            and mapping["image_base"] == pe["image_base"]), "map/image mismatch")
    files, chunks = records(paths["pdb"].read_bytes())
    if len(files) != len(sources) or dict(files.values()) != sources:
        raise WrongPair("source checksum")
    matches = re.findall(rb"^\s*([\da-f]+):([\da-f]+)\s+([\da-f]+)H\s+\.text\s+CODE\s*$",
                         text, re.M | re.I)
    require(len(matches) == 1, "invalid map .text")
    segment, start, size = (int(value, 16) for value in matches[0])
    obj = [s["raw"] for s in sections(paths["object"].read_bytes()) if s["name"] == ".text"]
    require(len(obj) == 1 and size == (((obj[0] + 15) & ~15) if linker == "msvc" else obj[0]),
            "object/map mismatch")
    section = pe["sections"][segment - 1]
    require(segment and section["name"] == ".text" and start + size <= section["raw"],
            "map section outside PE")
    rva = section["rva"]
    records_at = list(locations(chunks, files, segment, start, obj[0]))
    # Select wmain from the link map, independently of the PDB line table.
    main = re.findall(rb"^\s*([\da-f]+):([\da-f]+)\s+wmain\s+([\da-f]+)\s+", text, re.M | re.I)
    require(len(main) == 1, "missing wmain")
    seg, off, va = (int(v, 16) for v in main[0])
    require(seg == segment and pe["image_base"] + rva + off == va and
            any(row[:3] == (off, entry, 35) for row in records_at), "wmain source/address")
    if mode == "fast-build":
        require(any(row[1:] == (entry, 9, 22) for row in records_at), "fault coordinates")
        for name in ("left.lite", "right.lite"):
            require(any(row[1:3] == (name, 2) for row in records_at), "missing module line")
    else:
        # Optimized functions can be fully inlined. Verify the separate inlinee table.
        inline = set()
        for data in chunks[0xf6]:
            require(number(data, 0) == 0 and len(data) % 12 == 4, "invalid inlinees")
            for pos in range(4, len(data), 12):
                inline.add((files[number(data, pos + 4)][0], number(data, pos + 8)))
        require({("left.lite", 1), ("right.lite", 1)} <= inline, "missing inlinees")
        evidence["inlinees"] = sorted(inline)
    evidence.update(lines=[dict(rva=rva + at, file=name, line=line, column=column)
                           for at, name, line, column in records_at],
                    wmain_rva=rva + off, checksums=dict(files.values()))
    return evidence
