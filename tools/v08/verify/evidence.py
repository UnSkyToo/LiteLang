"""Offline external audit. No candidate imports or commands read from evidence."""
from hashlib import sha256
import json
from pathlib import Path
import re
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FIX = ROOT / "tests/v08/oracle"
RUNS = ROOT / "target/v08/V"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(data):
    return sha256(data).hexdigest()


def encode(item):
    return (json.dumps(item, ensure_ascii=False, allow_nan=False, sort_keys=True,
                       separators=(",", ":")) + "\n").encode()


def unique(pairs):
    row = dict(pairs)
    require(len(row) == len(pairs), "duplicate key")
    return row


def decode(data):
    return json.loads(data.decode("utf-8"), object_pairs_hook=unique,
                      parse_constant=lambda n: require(False, "invalid number"))


def lines(raw):
    require(raw.endswith(b"\n") and b"\r" not in raw, "incomplete JSONL")
    for line in raw[:-1].split(b"\n"):
        yield decode(line)


def same(expected, actual, where):
    # JSON bool and integer must not compare equal.
    left, right = encode(expected), encode(actual)
    if left != right:
        offset = next((i for i, (a, b) in enumerate(zip(left, right)) if a != b),
                      min(len(left), len(right)))
        part = slice(max(0, offset - 24), offset + 96)
        raise ValueError(f"{where} at canonical byte {offset}: wanted {left[part]!r}, got {right[part]!r}")


B0 = decode((FIX / "b0.json").read_bytes())
TARGETS = sorted(B0["programs"])


def fingerprint(files):
    return digest(b"".join(name.encode() + b"\0" + sha256(files[name]).digest()
                           for name in sorted(files)))


def criteria():
    return {p.relative_to(ROOT).as_posix(): p.read_bytes()
            for folder in (HERE, FIX) for p in folder.iterdir()
            if p.suffix in (".py", ".json")}


def check_inputs(files):
    same(B0["files"], len(files), "input count")
    same(B0["inputs"], fingerprint(files), "changed historical input")


def identity(stage, programs, subject):
    same(TARGETS, sorted(programs), "program set")
    require(all(re.fullmatch("[0-9a-f]{64}", x) for x in programs.values()), "identity")
    if stage == "C0":
        same(B0["programs"], programs, "official C0")
        same(B0["commit"], subject, "C0 source")
    else:
        require(stage in ("C2", "C3"), "stage")
        require(re.fullmatch("[0-9a-f]{64}", subject), "subject")
        require(programs != B0["programs"], "C0 is not a candidate")
    return dict(stage=stage, subject=subject, programs=programs, inputs=B0["inputs"],
                criteria=fingerprint(criteria()), schema="v08.external.v1")


def read_archive(path, expected):
    with path.open("rb") as src:
        import hashlib
        same(expected, hashlib.file_digest(src, "sha256").hexdigest(), "archive identity")
        src.seek(0)
        with zipfile.ZipFile(src) as z:
            names = z.namelist()
            require(len(names) == len(set(names)), "duplicate member")
            require("index.json" in names, "missing index")
            index = decode(z.read("index.json"))
            same(sorted(index), sorted(n for n in names if n != "index.json"), "missing member")
            for name, key in index.items():
                same(key, digest(z.read(name)), "damaged member " + name)
            return index


def restore(path, expected, dest):
    # Only digest-pinned historical files can be materialized as executable helpers.
    index = read_archive(path, expected)
    with zipfile.ZipFile(path) as z:
        files = {n[6:]: z.read(n) for n in index if n.startswith("input/")}
        check_inputs(files)
        for name, data in files.items():
            p = dest / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(data)


def archive(path, files):
    index = {}
    with zipfile.ZipFile(path, "x", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        for name in sorted(files):
            value = files[name]
            raw = value.read_bytes() if isinstance(value, Path) else value
            index[name] = digest(raw)
            z.writestr(name, raw)
        z.writestr("index.json", encode(index))
    key = digest(path.read_bytes())
    read_archive(path, key)
    return key
