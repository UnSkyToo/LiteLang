"""Check actual CodeView line addresses without a debugger or extra LLVM tools."""
import argparse
import hashlib
import os
from pathlib import Path
import struct
import sys
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify import ROOT, Trial, save
sys.path.insert(0, str(ROOT / "tools"))
from v06_measure.images import companions, msf_directory, number


def streams(data):
    size, toc, count, _ = msf_directory(data)
    cursor = 4 * (count + 1)
    result = []
    for i in range(count):
        length = number(toc, (i + 1) * 4)
        buf = bytearray()
        if length != 0xffffffff:
            for _ in range(0, length, size):
                at = number(toc, cursor) * size
                cursor += 4
                assert at + size <= len(data)
                buf.extend(data[at:at + size])
        result.append(bytes(buf[:length]))
    return result


def mappings(paths, source):
    info = companions(paths)
    pe, link = info["pe"], info["map"]
    assert info["pdb_matches"] and pe["pdb_name"] == paths["pdb"].name
    assert pe["image_base"] == link["image_base"] and pe["entry"] == link["entry"]
    blobs = streams(paths["pdb"].read_bytes())
    # DBI module records follow its fixed 64-byte header. The first input
    # to both linkers is the generated object, preceding the runtime.
    dbi = blobs[3]
    assert number(dbi, 24) >= 64 and b"program.obj" in dbi[128:128 + number(dbi, 24)]
    stream, symbols, c11, c13 = struct.unpack_from("<HIII", dbi, 64 + 34)
    data = blobs[stream][symbols + c11:symbols + c11 + c13]
    assert len(data) == c13
    cursor = 0
    checksums = {}
    lines = []
    while cursor < len(data):
        kind, length = struct.unpack_from("<II", data, cursor)
        chunk = data[cursor + 8:cursor + 8 + length]
        assert len(chunk) == length
        cursor += 8 + ((length + 3) & ~3)
        if kind == 0xf4:
            at = 0
            while at < length:
                _, n, algo = struct.unpack_from("<IBB", chunk, at)
                assert n == 32 and algo == 3
                checksums[at] = chunk[at + 6:at + 6 + n]
                at += (6 + n + 3) & ~3
        if kind == 0xf2:
            code, segment, flags, code_size = struct.unpack_from("<IHHI", chunk)
            section = pe["sections"][segment - 1]
            assert section["name"] == ".text" and code + code_size <= section["raw"]
            at = 12
            while at < length:
                file, count, n = struct.unpack_from("<III", chunk, at)
                assert n == 12 + count * (12 if flags & 1 else 8)
                for j in range(count):
                    delta, line = struct.unpack_from("<II", chunk, at + 12 + 8 * j)
                    assert delta < code_size
                    lines.append((section["rva"] + code + delta, file, line & 0xffffff))
                at += n
    expected = hashlib.sha256(source).digest()
    assert lines and all(checksums[file] == expected for _, file, _ in lines)
    assert any(27 <= line <= 33 for _, _, line in lines)
    return dict(identity=info["pdb"], sha256=expected.hex(), locations=lines)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("--lib", default=os.environ.get("LIB"), required=not os.environ.get("LIB"))
    parser.add_argument("--run", default=str(time.time_ns()))
    opt = parser.parse_args()
    if not opt.run.isalnum():
        parser.error("invalid run")
    trial = Trial(opt.lite, opt.toolchain, "symbols" + opt.run, opt.lib)
    root = trial.root / "行号"
    root.mkdir()
    source = (ROOT / "examples/batch.lite").read_bytes()
    (root / "main.lite").write_bytes(source)
    outputs = []
    for linker in ("lld", "msvc"):
        cmd = ["main.lite", "--profile", "dev", "--debug", "lines", "--linker", linker,
               "--no-cache", "--no-gc", "--reproducible"]
        row = trial.build(linker, root, cmd)
        trial.execute(linker + "-run", root, row, 42)
        paths = {key: Path(path) for key, path in row["artifacts"].items()}
        outputs.append(paths)
        save(trial.root / (linker + ".json"), mappings(paths, source))
    wrong = outputs[0] | {"pdb": outputs[1]["pdb"]}
    assert not companions(wrong)["pdb_matches"]
    try:
        mappings(outputs[0], source.replace(b"limit", b"lower"))
    except AssertionError:
        pass
    else:
        raise AssertionError("equal-size wrong source accepted")
    print("passed", trial.root)


if __name__ == "__main__":
    main()
