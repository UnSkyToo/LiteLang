"""Read-only Windows x64 artifact checks. All offsets refer to original files."""
import re
import uuid

from .common import require


def number(data, at, size=4):
    require(0 <= at <= len(data) - size, f"truncated field at {at}")
    return int.from_bytes(data[at:at + size], "little")


def sections(data, coff=0):
    require(number(data, coff, 2) == 0x8664, "expected AMD64 COFF")
    start = coff + 20 + number(data, coff + 16, 2)
    result = []
    for i in range(number(data, coff + 2, 2)):
        at = start + i * 40
        name = data[at:at + 8].rstrip(b"\0").decode("ascii")
        size, offset = number(data, at + 16), number(data, at + 20)
        require(at + 40 <= len(data) and (not offset or offset + size <= len(data)),
                f"truncated {name} section")
        result.append(dict(name=name, rva=number(data, at + 12), offset=offset, raw=size))
    require(any(s["name"] == ".text" and s["raw"] for s in result), "missing .text")
    return result


def signature(guid, age):
    require(len(guid) == 16 and any(guid) and age, "invalid PDB identity")
    return dict(guid=str(uuid.UUID(bytes_le=bytes(guid))), age=age)


def pe_info(data):
    pe = number(data, 0x3c)
    require(data[:2] == b"MZ" and data[pe:pe + 4] == b"PE\0\0", "invalid PE")
    table = sections(data, pe + 4)
    opt = pe + 24
    require(number(data, opt, 2) == 0x20b, "expected PE32+")

    def offset(rva):
        for s in table:
            if s["rva"] <= rva < s["rva"] + s["raw"] and s["offset"]:
                return rva - s["rva"] + s["offset"]
        raise ValueError(f"unmapped RVA {rva:#x}")

    def directory(index):
        if number(data, opt + 108) <= index:
            return 0, 0
        pos = opt + 112 + index * 8
        return number(data, pos), number(data, pos + 4)

    info = dict(sections=table, timestamp=number(data, pe + 8),
                timestamp_offset=pe + 8, entry=number(data, opt + 16),
                image_base=number(data, opt + 24, 8), imports=[], debug=[])
    rva, size = directory(1)
    if rva:
        start = offset(rva)
        for at in range(start, start + size, 20):
            name = number(data, at + 12)
            if not name:
                break
            pos = offset(name)
            info["imports"].append(data[pos:data.index(b"\0", pos)].decode("ascii"))
    rva, size = directory(6)
    if rva:
        start = offset(rva)
        require(size % 28 == 0, "invalid debug directory")
        for at in range(start, start + size, 28):
            kind = number(data, at + 12)
            info["debug"].append(dict(kind=kind, timestamp_offset=at + 4))
            if kind == 2:
                pos, length = number(data, at + 24), number(data, at + 16)
                require(data[pos:pos + 4] == b"RSDS" and "pdb" not in info and
                        length >= 25 and pos + length <= len(data), "invalid CodeView record")
                info.update(pdb=signature(data[pos + 4:pos + 20], number(data, pos + 20)),
                            rsds_offset=pos, rsds_size=length,
                            pdb_name=data[pos + 24:pos + length].rstrip(b"\0").decode("utf-8"))
    return info


def msf_directory(data):
    # MSF 7.0: read the stream directory, then stream 1 (PDB Info).
    require(data.startswith(b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0"), "not MSF 7")
    size = number(data, 32)
    require(size in (512, 1024, 2048, 4096, 8192, 16384, 32768)
            and number(data, 40) * size == len(data), "invalid MSF dimensions")

    def pages(n):
        return (n + size - 1) // size

    length = number(data, 44)
    index = number(data, 52) * size
    require(length <= len(data) and pages(length) * 4 <= size, "invalid MSF directory")
    directory = bytearray()
    blocks = []
    for i in range(pages(length)):
        start = number(data, index + 4 * i) * size
        require(start + size <= len(data), "invalid MSF block")
        blocks.append(start // size)
        directory.extend(data[start:start + size])
    directory = directory[:length]
    count = number(directory, 0)
    require(2 <= count <= (length - 4) // 4 and 28 <= number(directory, 8) <= len(data),
            "missing PDB info")
    return size, directory, count, [index // size, *blocks]


def pdb_info(data):
    size, directory, count, _ = msf_directory(data)
    first = number(directory, 4)
    skips = 0 if first == 0xffffffff else (first + size - 1) // size
    pos = number(directory, 4 * (1 + count + skips)) * size
    return signature(data[pos + 12:pos + 28], number(data, pos + 8))


def pdb_field(data, at):
    size, directory, count, blocks = msf_directory(data)
    block, offset = divmod(at, size)
    if block == 0 or block % size in (1, 2) or block in blocks:
        return f"MSF metadata block {block} + {offset}"
    index = (count + 1) * 4
    for stream in range(count):
        length = number(directory, (stream + 1) * 4)
        if length == 0xffffffff:
            continue
        for start in range(0, length, size):
            if number(directory, index) == block:
                if start + offset >= length:
                    return f"MSF stream {stream} trailing padding"
                return f"MSF stream {stream} + {start + offset}"
            index += 4
    return f"MSF block {block} + {offset} outside referenced streams"


def map_info(raw, pe):
    # MSVC /MAP addresses are section:offset, with 1-based section numbers.
    def fields(pattern):
        found = re.findall(pattern, raw, re.I)
        require(len(found) == 1, f"missing or ambiguous map field {pattern!r}")
        return found[0]

    group = rb"([0-9a-f]+)"
    stamp = int(fields(rb"Timestamp is\s+" + group), 16)
    base = int(fields(rb"Preferred load address is\s+" + group), 16)
    segment, off = fields(rb"entry point at\s+" + group + b":" + group)
    index = int(segment, 16)
    require(1 <= index <= len(pe["sections"]), "map entry section outside PE")
    entry = pe["sections"][index - 1]["rva"] + int(off, 16)
    return dict(timestamp=stamp, image_base=base, entry=entry,
                matches=(stamp, base, entry) == (pe["timestamp"], pe["image_base"], pe["entry"]))


def companions(paths):
    pe = pe_info(paths["exe"].read_bytes())
    pdb = pdb_info(paths["pdb"].read_bytes())
    mapping = map_info(paths["map"].read_bytes(), pe)
    return dict(pe=pe, pdb=pdb, pdb_matches=pe.get("pdb") == pdb, map=mapping)
