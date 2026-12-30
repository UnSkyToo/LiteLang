"""Fault injections into independent copies of release records and archives."""
import argparse
import json
from pathlib import Path
import shutil
import sys
import tempfile
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from archives import ROOT, KIT, SAMPLES, TARGETS, VERSION, docs, digest, save, require, verify_stage, verify_zip, kit_files
from seal import ALL, EXPERIMENTS, compare, read_json, verify_files


def test(chain, pack, destination):
    chain = chain.resolve(strict=True)
    destination.mkdir(parents=True)
    source = digest(chain / "input.json")
    rows = {}
    data = dict(version=VERSION, source=source, status="incomplete", controls=rows)
    output = destination / "result.json"

    def reject(name, check, reason):
        try:
            check()
        except (AssertionError, ValueError) as e:
            require(reason in str(e), f"{name} failed for wrong reason: {e}")
            rows[name] = str(e)
            save(output, data)
            return
        raise ValueError(f"accepted control {name}")

    files = docs.source_files()
    kit = kit_files(chain / "C2/install", chain / "input.json", files)
    verify_zip(pack / "C2" / KIT, kit)
    require(set(TARGETS) == set(read_json(chain / "C2/record.json")["targets"]), "expected positive sample")
    reject("swapped-stage", lambda: verify_stage(chain / "C3", "C2", source), "invalid receipt")
    reject("wrong-parent", lambda: verify_stage(chain / "C3", "C3", source, chain / "C1"), "wrong parent")
    reject("old-source", lambda: verify_stage(chain / "C2", "C2", "0" * 64), "unapproved source")
    reject("missing-compiler", lambda: verify_zip(pack / "C2" / KIT,
           {n: value for n, value in kit.items() if n != "lite.exe"}), "wrong members")
    for key in ("toolchain/lib/lite_rt.lib", "toolchain/licenses/LLD.txt", "docs/README.md", "builders.txt"):
        wrong = dict(kit)
        wrong[key] = b"changed"
        reject("changed-" + key, lambda: verify_zip(pack / "C2" / KIT, wrong), "wrong bytes")
    duplicate = destination / "duplicate.json"
    duplicate.write_bytes(b'{"items":{"A01":true,"A01":true}}')
    reject("duplicate", lambda: read_json(duplicate), "duplicate key")
    archive = pack / "C2" / SAMPLES
    altered = destination / "changed.zip"
    shutil.copyfile(archive, altered)
    with altered.open("r+b") as f:
        f.seek(81)
        value = f.read(1)
        f.seek(81)
        f.write(bytes([value[0] ^ 1]))
    reject("one-byte-change", lambda: compare(archive, altered), "first byte difference at 81")
    with zipfile.ZipFile(archive) as z:
        members = {n: z.read(n) for n in z.namelist() if n != "SHA256SUMS"}
    missing = destination / "missing.zip"
    with zipfile.ZipFile(missing, "x") as z:
        for name, code in members.items():
            if name != "checker.exe":
                z.writestr(name, code)
    reject("missing-sample", lambda: verify_zip(missing, members), "wrong members")
    base = dict(version=VERSION, source=source, sources_sha256=docs.fingerprint(files), stages={}, archives={})
    draft = {**base, "items": dict.fromkeys(ALL), "experiments": dict.fromkeys(EXPERIMENTS)}
    for key in ("source", "archives", "stages"):
        wrong = dict(draft)
        wrong[key] = "wrong"
        reject("mixed-" + key, lambda: verify_files(files, pack, base, wrong), "mixed candidates")
    draft["items"].pop("A20")
    reject("missing-check", lambda: verify_files(files, pack, base, draft), "wrong evidence inventory")
    require(len(rows) == 15, "missing negative control")
    data["status"] = "passed"
    save(output, data)
    print(output, len(rows))


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("chain", type=Path)
    cli.add_argument("package", type=Path)
    cli.add_argument("destination", type=Path)
    opt = cli.parse_args()
    test(opt.chain, opt.package, opt.destination)
