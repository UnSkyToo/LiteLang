"""External M0 review. Read the tagged tree and the three pinned, local v0.7 archives."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[2]
TAG = "452eb4f75b2e6aacfdf7f0b805b1c2447aca71ab"
COMMIT = "00e5a138718296ca4dba928ac07ec7066417748a"
TREE = "7e4a9d456e919af747e480b1be25342d1c92d633"
L0 = "2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6"
TARGETS = ("checker", "lexer", "lite", "native", "parser", "resolver")
PINS = {
    "reports": ("lite-evidence", "2a57e9b6e54d91de0332e7c0aee0065c04560dfb6a2f9b6f66bbbfdf0b7319aa"),
    "C0": ("lite", "c50b19c3844293471aba67fbb52465d7f761bd7d7ca325560ed539de56abc435"),
    "samples": ("lite-samples", "37089588aeae952ec2ca3f0d893b7c138c861fc2f84d2505dbe42bdca2a6e8a7"),
}


def require(condition, failure):
    if not condition:
        raise ValueError(failure)


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def describe(raw):
    return {"bytes": len(raw), "sha256": digest(raw)}


def git(*args, data=None):
    return subprocess.run(["git", "--no-replace-objects", *args], cwd=ROOT, input=data,
                          stdout=subprocess.PIPE, check=True).stdout


def baseline():
    refs = git("rev-parse", "refs/tags/v0.7.0", "refs/tags/v0.7.0^{commit}", COMMIT + "^{tree}")
    require(refs.decode().splitlines() == [TAG, COMMIT, TREE], "unexpected v0.7.0 tag, commit or tree")
    # Read blobs directly, independent of concurrent edits, filters, index and checkout line endings.
    objects = []
    for entry in git("ls-tree", "-rz", TREE).split(b"\0")[:-1]:
        fields, name = entry.split(b"\t", 1)
        mode, kind, oid = fields.split()
        require(kind == b"blob" and mode in (b"100644", b"100755"), f"unexpected tree entry {name}")
        objects.append((name.decode("utf8"), oid))
    result = {}
    blobs = io.BytesIO(git("cat-file", "--batch", data=b"".join(oid + b"\n" for _, oid in objects)))
    for name, oid in objects:
        ref, kind, length = blobs.readline().split()
        raw = blobs.read(int(length))
        require(ref == oid and kind == b"blob" and len(raw) == int(length)
                and blobs.read(1) == b"\n", f"incomplete git blob {name}")
        result[name] = describe(raw)
    require(len(result) == len(objects) and not blobs.read(1), "incomplete B0 inventory")
    return result


def archive(path, pin):
    # Verify before interpreting any member, and always use the very same bytes.
    content = path.read_bytes()
    require(digest(content) == pin, f"unapproved archive {path.name}")
    files = {}
    with zipfile.ZipFile(io.BytesIO(content)) as z:
        for entry in z.infolist():
            name = entry.filename
            require(not any(c in name for c in ":\\") and all(
                piece not in ("", ".", "..") for piece in name.split("/")), f"bad ZIP path {name}")
            files[name] = describe(z.read(entry))
        require(len({name.casefold() for name in files}) == len(z.infolist()), "duplicate ZIP member")
        manifest = files.pop("SHA256SUMS")
        sums = "".join(f"{files[name]['sha256']}  {name}\n" for name in sorted(files))
        require(manifest == describe(sums.encode()), f"checksum list mismatch in {path.name}")
        files["SHA256SUMS"] = manifest
    return content, files


def verify(packages, restore=None):
    files = baseline()
    inventories, archives, data = {}, {}, {}
    for folder, (stem, pin) in PINS.items():
        name = stem + "-0.7.0-windows-x64.zip"
        content, members = archive(packages / name, pin)
        data[folder], inventories[folder] = content, members
        archives[name] = describe(content)
    with zipfile.ZipFile(io.BytesIO(data["reports"])) as reports:
        delivery = json.loads(reports.read("delivery.json"))
        products = json.loads(reports.read("products.json"))
        release = delivery["release"]
        for name in ("baseline", "evidence"):
            require(delivery[name] == inventories["reports"][f"{name}.json"], f"bad {name} receipt")
        source_id = digest(json.dumps({k: v["sha256"] for k, v in files.items()}, sort_keys=True).encode())
        require(source_id == release["sources_sha256"], "B0 tree does not match published sources")
        for folder in ("C0", "samples"):
            name = PINS[folder][0] + "-0.7.0-windows-x64.zip"
            require(release["archives"][name] == archives[name], f"receipt mismatch for {name}")
    kit = inventories["C0"]
    with zipfile.ZipFile(io.BytesIO(data["C0"])) as c0:
        manifest = json.loads(c0.read("bootstrap/source.json"))
        require(release["source"] == kit["bootstrap/source.json"]["sha256"]
                and manifest["version"] == release["version"] == "0.7.0", "wrong source receipt")
        require(manifest["targets"] == list(TARGETS), "wrong target inventory")
        for name, sha in manifest["files"].items():
            require(kit[name]["sha256"] == sha == files[name]["sha256"], f"source mismatch {name}")
        for stage in ("C2", "C3"):
            row = products[stage]
            require(row["source"] == release["source"] and sorted(row["targets"]) == list(TARGETS),
                    f"wrong historical source or missing target {stage}")
            for name in TARGETS:
                require(row["targets"][name]["exe"] == kit[name + ".exe"], f"wrong {stage} {name}")
        lock = (ROOT / "bootstrap/L0-v08.txt").read_bytes()
        require(digest(lock) == L0, "unapproved bootstrap lock")
        fields = dict(line.split("=", 1) for line in lock.decode().splitlines())
        items = {"lite": "lite.exe", "native": "native.exe", "jobs": "toolchain/bin/lite-jobs.exe",
                 "link": "toolchain/bin/lld-link.exe", "opt": "toolchain/bin/opt.exe",
                 "llc": "toolchain/bin/llc.exe"}
        items.update({name: f"toolchain/lib/lite_{name}.lib" for name in ("rt", "gc", "rt_test", "gc_test")})
        for key, name in items.items():
            require(fields[key] == kit[name]["sha256"], f"lock mismatch for {name}")
        standard = bytearray()
        for name in manifest["standard"]:
            raw = c0.read(f"std/{name}.lite")
            require(fields[f"std.{name}.lite"] == f"{len(raw)}:{digest(raw)}", f"lock mismatch std.{name}")
            standard.extend(raw)
        require(digest(standard) == fields["std"], "wrong standard library order")
    result = {"schema": "lite.baseline/1", "tag": TAG, "commit": COMMIT, "tree": TREE,
              "archives": archives, "source": release["source"], "lock": L0, "targets": list(TARGETS),
              "members": {k: len(v) for k, v in inventories.items()}, "files": len(files),
              "sources_sha256": source_id, "tree_files_sha256": digest(json.dumps(files, sort_keys=True).encode()),
              "executables": {k: kit[k + ".exe"]["sha256"] for k in TARGETS},
              "platform": manifest["platform"], "raw_history_audited": False}
    if restore:
        root = (ROOT / "target/v08").resolve()
        out = restore.resolve()
        require(root == ROOT / "target/v08" and root in out.parents, "restore to a new target/v08 directory")
        out.mkdir(parents=True, exist_ok=False)
        for folder, content in data.items():
            with zipfile.ZipFile(io.BytesIO(content)) as z:
                for name, expected in inventories[folder].items():
                    dest = out / folder / name
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    with dest.open("xb") as f:
                        f.write(z.read(name))
                    require(describe(dest.read_bytes()) == expected, f"restore failed {folder}/{name}")
        (out / "B0.json").write_bytes(json.dumps(files, sort_keys=True).encode())
        (out / "receipt.json").write_bytes((json.dumps(result, indent=2) + "\n").encode())
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--packages", type=Path, default=ROOT / "dist")
    parser.add_argument("--restore", type=Path, help="new directory under target/v08")
    args = parser.parse_args()
    try:
        print(json.dumps(verify(args.packages, args.restore), indent=2))
    except (OSError, ValueError, KeyError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        print(f"M0 verification failed: {error}", file=sys.stderr)
        sys.exit(2)
