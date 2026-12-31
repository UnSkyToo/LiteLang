"""Read COFF, PE, map and MSF independently of the compiler's manifest."""
import re
import struct

from symbols import check, streams
from v06_measure.common import describe, require
from v06_measure.images import map_info, msf_directory, number, pe_info, sections


def archive(files):
    data = files["lib"].read_bytes()
    require(data.startswith(b"!<arch>\n"), "not a COFF archive")
    pos, entries = 8, {}
    while pos < len(data):
        header = data[pos:pos+60]
        require(len(header) == 60 and header[-2:] == b"\x60\n", "invalid archive header")
        name = header[:16].decode("ascii").rstrip()
        size = int(header[48:58])
        pos += 60
        require(0 <= size <= len(data) - pos, "invalid archive member size")
        if name not in ("/", "//"):
            require(name.endswith(".obj/") and name[:-1] not in entries, "unexpected archive member")
            require(size >= 20 and number(data, pos, 2) == 0x8664, "runtime machine")
            entries[name[:-1]] = dict(offset=pos, **describe(data[pos:pos+size]))
        pos += size + size % 2
    require(pos == len(data) and entries, "archive boundary")
    return entries


def foreign_dbi(raw):
    # Change the machine only; the PDB Info GUID and age must still match.
    size, directory, count, _ = msf_directory(raw)
    require(count > 3 and number(directory, 16) >= 60, "short DBI stream")
    pos = 4 * (count + 1)
    for i in range(3):
        length = number(directory, 4 + i * 4)
        if length != 0xffffffff:
            pos += 4 * ((length + size - 1) // size)
    at = number(directory, pos) * size + 58
    require(number(raw, at, 2) == 0x8664, "DBI control machine")
    return raw[:at] + b"\x64\xaa" + raw[at+2:]


def entry_symbol(obj, section):
    table, count = struct.unpack_from("<II", obj, 8)
    require(table and table + 18 * count <= len(obj), "COFF symbol bounds")
    found = []
    i = 0
    while i < count:
        name, offset, index, _, storage, aux = struct.unpack_from("<8sIhHBB", obj, table + 18 * i)
        name = name.rstrip(b"\0")
        if index == section and storage == 2 and name in (b"main", b"wmain"):
            found.append((name, offset))
        i += 1 + aux
    require(i == count and len(found) == 1, "COFF program entry")
    return found[0]


def compare_code(obj, index, text, linked):
    # LLVM emits a single input .text contribution. Only linker relocation
    # sites may change. Do not rewrite either artifact for reproducibility.
    header = 20 + number(obj, 16, 2) + 40 * (index - 1)
    pos, count = number(obj, header + 24), number(obj, header + 32, 2)
    if number(obj, header + 36) & 0x01000000:
        require(count == 65535 and number(obj, pos) > 65535, "COFF relocation overflow")
        count = number(obj, pos) - 1
        pos += 10
    require(pos + count * 10 <= len(obj), "COFF relocation bounds")
    raw = obj[text["offset"]:text["offset"] + text["raw"]]
    require(len(raw) == len(linked) > 0, "PE code extent")
    cursor = checked = 0
    for at in range(pos, pos + 10 * count, 10):
        offset, symbol, kind = struct.unpack_from("<IIH", obj, at)
        require(symbol < number(obj, 12) and 1 <= kind <= 9, "AMD64 text relocation")
        width = 8 if kind == 1 else 4
        require(cursor <= offset <= len(raw) - width, "COFF text relocation position")
        require(raw[cursor:offset] == linked[cursor:offset], f"linked text mismatch at {cursor}:{offset}")
        checked += offset - cursor
        cursor = offset + width
    require(raw[cursor:] == linked[cursor:], f"linked text mismatch at {cursor}:end")
    checked += len(raw) - cursor
    require(checked > 0, "no comparable program bytes")
    return dict(relocations=count, compared=checked, size=len(raw))


def mapping(files, linker, debug):
    obj = files["object"].read_bytes()
    image = files["exe"].read_bytes()
    data = files["map"].read_bytes()
    pe = pe_info(image)
    sections_obj = sections(obj)
    require(("pdb" in pe) == debug and ("pdb" in files) == debug, "unexpected RSDS policy")
    require(any(s["name"] == ".debug$S" for s in sections_obj) == debug, "unexpected COFF debug policy")
    info = map_info(data, pe)
    repro = (linker == "lld" and b"Timestamp is 00000000 (Repro mode)" in data and
             info["timestamp"] == 0 and any(d["kind"] == 16 for d in pe["debug"]))
    require(info["entry"] == pe["entry"] and info["image_base"] == pe["image_base"] and
            (info["matches"] or repro), "map PE header")
    require(not re.search(rb"(?i)[a-z]:[\\/]", data), "absolute map path")
    texts = [(i, s) for i, s in enumerate(sections_obj, 1) if s["name"] == ".text"]
    require(len(texts) == 1, "COFF program text")
    index, text = texts[0]
    name, offset = entry_symbol(obj, index)
    rows = re.findall(rb"^\s*([\da-f]+):([\da-f]+)\s+([\da-f]+)H\s+\.text\s+CODE\s*$", data, re.I | re.M)
    require(len(rows) == 1, "ambiguous map text")
    seg, start, size = (int(v, 16) for v in rows[0])
    require(1 <= seg <= len(pe["sections"]), "map text section")
    target = pe["sections"][seg - 1]
    expected = (text["raw"] + 15) & ~15 if linker == "msvc" else text["raw"]
    require(size == expected and target["name"] == ".text" and start + size <= target["raw"],
            "map text extent")
    sym = re.findall(rb"^\s*([\da-f]+):([\da-f]+)\s+" + name +
                     rb"\s+([\da-f]+)\s+(?:f\s+)?program\.obj\s*$", data, re.I | re.M)
    require(len(sym) == 1, "map program symbol")
    rva = target["rva"] + start + offset
    require(offset < text["raw"] and tuple(int(v, 16) for v in sym[0]) ==
            (seg, start + offset, pe["image_base"] + rva), "map COFF symbol address")
    base = target["offset"] + start
    code = compare_code(obj, index, text, image[base:base + text["raw"]])
    return dict(header=info, repro=repro, stamp=pe["timestamp"], name=name.decode(), rva=rva, code=code)


def line_table(files, sources, entry, mode, linker):
    dbi = streams(files["pdb"].read_bytes())(3)
    require(number(dbi, 58, 2) == 0x8664, "PDB machine")
    result = check(files, sources, entry, mode, linker)
    require(result["lines"], "empty C13 line table")
    return result
