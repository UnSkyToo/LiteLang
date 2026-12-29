"""Fixed lexer workload and a byte oracle independent of all three compilers."""
import os
from pathlib import Path
import re

from .common import Failure, ROOT, describe, file_info, require, run

SCAN = "src/syntax/scanner/scan.lite"
ENTRY = "src/cmd/lexer/main.lite"
SAMPLE = b"a -> => 42\n"
RULE = b"(first == b'=' || first == b'-')"
EDIT = b"(first == b'=' || first == b'+')"
COUNTERS = rb"lite:copy bytes=(\d+)\r?\nlite:list copies=(\d+) retains=(\d+) releases=(\d+)\r?\nlite:alloc calls=(\d+) live=(\d+)\r?\n"


def sources():
    seed = ROOT / "target/v06/seed"
    sums = {s[66:]: s[:64] for s in (seed / "SHA256SUMS").read_text("utf-8").splitlines()}
    names = ["lite.toml", ENTRY, SCAN]
    for name in ["lite.exe", "llvm/llvmlite/binding/llvmlite.dll", *("selfhost/" + n for n in names)]:
        require(file_info(seed / name)["sha256"] == sums[name], f"old package changed: {name}")
    files = {n: (seed / "selfhost" / n).read_bytes() for n in names}
    require(files[SCAN].count(RULE) == 1, "scanner rule not unique")
    return files


def edit(path):
    before = path.read_bytes()
    stat = path.stat()
    require(before.count(RULE) == 1, "cannot edit scanner")
    after = before.replace(RULE, EDIT)
    path.write_bytes(after)
    os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    require(path.stat().st_mtime_ns == stat.st_mtime_ns and path.stat().st_size == stat.st_size
            and path.read_bytes() == after, "equal-size equal-mtime edit failed")
    return dict(before=describe(before), after=describe(after), mtime_ns=stat.st_mtime_ns,
                changed_byte=before.index(RULE) + RULE.index(b"-"))


def expected(repeats, changed=False):
    pairs = [("Symbol", 2, 3), ("Symbol", 3, 4)] if changed else [("Symbol", 2, 4)]
    spans = [("Word", 0, 1), *pairs, ("Symbol", 5, 7), ("Digits", 8, 10)]
    data = bytearray()
    for i in range(repeats):
        offset = len(SAMPLE) * i
        for kind, lo, hi in spans:
            data.extend(b'{"kind":"%s","start":%d,"end":%d}\n' % (kind.encode(), offset+lo, offset+hi))
    end = len(SAMPLE) * repeats
    data.extend(b'{"kind":"Eof","start":%d,"end":%d}\n' % (end, end))
    return bytes(data)


def cases(base, report):
    inputs = {}
    for name, repeats in (("startup", 0), ("run", 2048), ("check", 1), ("edited", 1)):
        data, output = SAMPLE * repeats, expected(repeats, name == "edited")
        path = base / (name + ".in")
        path.write_bytes(data)
        (base / (name + ".expected")).write_bytes(output)
        report.setdefault("cases", {})[name] = dict(stdin=describe(data), stdout=describe(output),
                                                    exit=0, stderr="empty except probe counters")
        inputs[name] = (path, output)
    return inputs


def check(row, output, error, expected_output):
    row.update(stdout_identity=describe(output), stderr_identity=describe(error), valid=False)
    if output != expected_output:
        at = next((i for i, (x, y) in enumerate(zip(output, expected_output)) if x != y),
                  min(len(output), len(expected_output)))
        row["first_difference"] = dict(offset=at, expected=expected_output[at:at+24].hex(),
                                       actual=output[at:at+24].hex())
        raise Failure(f"wrong stdout at byte {at}", code=1)
    if row["exit"] or (not row["probe"] and error):
        raise Failure(f"unexpected exit/stderr in command {row['index']}", code=1)
    if row["probe"]:
        match = re.fullmatch(COUNTERS, error)
        if not match:
            raise Failure("missing counters or unexpected probe output", code=1)
        row["counters"] = dict(zip(("text_copy_bytes", "list_copies", "retains", "releases",
                                    "alloc_calls", "live"), map(int, match.groups())))
        if row["counters"]["live"] or not row["counters"]["alloc_calls"]:
            raise Failure("probe reports live blocks or no allocations", code=1)
    row["valid"] = True


def launch(report, engine, exe, case, phase, iteration, probe=False):
    path, answer = case
    row = run(report, exe.parent, [exe], stdin=path, phase=phase, iteration=iteration,
              engine=engine, probe=probe, timeout=60)
    check(row, Path(row["stdout"]).read_bytes(), Path(row["stderr"]).read_bytes(), answer)
    return row
