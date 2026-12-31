"""Create, verify and selectively restore a local content-addressed custody copy.

This tool never launches archived commands. It only accepts named public test
or compiler evidence roots. Separate confidential evaluations are excluded.
"""
import argparse
from hashlib import file_digest, sha256
import json
from pathlib import Path
import re
import stat
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
RUNS = ROOT / "target/v08"
DEST = ROOT / ".v08-evidence/build"
ALLOWED = ("G/f/", "G/f-checks/", "G/package-pilot/", "G/preview/", "G/unpack/", "G/inventory/",
           "G/rust/", "G/variant/", "G/perf/", "G/perf-host/", "G/suite/", "G/checks/", "G/preflight/",
           "V/compat/", "NB/debug/", "B/size-review/")


def check(condition, why):
    if not condition:
        raise ValueError(why)


def plain(path):
    check(not path.is_symlink() and not (getattr(path.lstat(), "st_file_attributes", 0)
            & stat.FILE_ATTRIBUTE_REPARSE_POINT), "reparse point")


def safe(name):
    check(name.startswith(ALLOWED) and not re.search(r"[:\\\0]", name), "unlisted tree")
    check(not name.casefold().startswith("v/compat/variant/"), "separate custody")
    for part in name.split("/"):
        check(part and part not in (".", "..") and not part.endswith((" ", ".")), "invalid component")
        check(not re.fullmatch(r"(?:com[1-9]|lpt[1-9]|con|prn|aux|nul)(?:\..*)?", part, re.I),
              "device name")
    return name


def valid_name(name):
    check(re.fullmatch("[A-Za-z0-9_-]+", name), "invalid run name")
    return name


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def entries(path):
    plain(path)
    if path.is_file():
        yield path
    elif path.is_dir():
        for item in sorted(path.iterdir(), key=lambda x: x.name):
            yield from entries(item)
    else:
        raise ValueError("unsupported file type")


def capture(path, names):
    files, lengths = {}, {}
    with ZipFile(path, "x", compression=ZIP_DEFLATED, compresslevel=1) as archive:
        for key in names:
            base = RUNS / safe(key)
            check(base.resolve() == base and RUNS in base.parents, "foreign input")
            for file in entries(base):
                relative = safe(file.relative_to(RUNS).as_posix())
                check(relative not in files, "duplicate input")
                data = file.read_bytes()
                link = sha256(data).hexdigest()
                files[relative] = link
                if link not in lengths:
                    archive.writestr("objects/" + link, data)
                    lengths[link] = len(data)
    return dict(schema="lite.local-evidence/1", files=files, lengths=lengths, zip=digest(path))


def inspect(directory, approved, restore=None, prefix=None):
    raw = (directory / "manifest.json").read_bytes()
    check(sha256(raw).hexdigest() == approved, "manifest mismatch")
    manifest = json.loads(raw)
    check(manifest["schema"] == "lite.local-evidence/1", "unknown schema")
    z = directory / "data.zip"
    check(digest(z) == manifest["zip"], "archive mismatch")
    files, lengths = manifest["files"], manifest["lengths"]
    check(files and set(files.values()) == set(lengths), "missing or orphaned evidence")
    check(len({safe(n).casefold() for n in files}) == len(files), "colliding paths")
    count = 0
    with ZipFile(z) as archive:
        check(sorted(archive.namelist()) == sorted("objects/" + key for key in lengths), "members")
        for key, size in lengths.items():
            data = archive.read("objects/" + key)
            check(len(data) == size and sha256(data).hexdigest() == key, "changed object")
        if restore:
            check(restore.resolve() == restore and RUNS in restore.parents, "restore outside workspace")
            restore.mkdir(parents=True)
            for name, key in files.items():
                if not (name == prefix or name.startswith(prefix + "/")):
                    continue
                destination = restore / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                check(destination.resolve() == destination and restore in destination.parents, "redirected")
                with destination.open("xb") as f:
                    f.write(archive.read("objects/" + key))
                check(digest(destination) == key, "restore mismatch")
                count += 1
            check(count, "empty selection")
    print(json.dumps(dict(manifest=approved, zip=manifest["zip"], files=len(files), objects=len(lengths),
                          raw=sum(lengths[key] for key in files.values()), bytes=z.stat().st_size, restored=count)))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("name", type=valid_name)
    choice = cli.add_mutually_exclusive_group(required=True)
    choice.add_argument("--collect", nargs="+")
    choice.add_argument("--verify")
    cli.add_argument("--restore", type=valid_name, help="new directory in target/v08/G/recovered")
    cli.add_argument("--prefix", help="only restore one named subtree")
    opt = cli.parse_args()
    check(bool(opt.restore) == bool(opt.prefix), "restore requires a prefix")
    store = DEST / opt.name
    check(store.resolve() == store, "redirected archive location")
    if opt.collect:
        check(not opt.restore, "review the pinned archive before restoring")
        store.mkdir(parents=True)
        m = capture(store / "data.zip", opt.collect)
        index = store / "manifest.json"
        with index.open("x", encoding="utf8", newline="\n") as stream:
            json.dump(m, stream, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
            stream.write("\n")
        approved = digest(index)
    else:
        approved = opt.verify
    inspect(store, approved, RUNS / "G/recovered" / opt.restore if opt.restore else None,
            safe(opt.prefix) if opt.prefix else None)
