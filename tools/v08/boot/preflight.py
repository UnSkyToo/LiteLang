"""Check a previously audited development SDK with a separate public attachment snapshot."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import INSTALL, KIT, LITE, NATIVE, TABLE, check_actions, products, verified
from pack import (check_docs, check_image, deterministic_zip, digest, knowledge, member,
                  read_json, require, save, stage_image, unpack, verify_zip)

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def review(pilot, subject, c1, c2):
    original = verified(pilot / "input.json", subject)
    for name, sha in original["files"].items():
        require(digest(member(pilot / "input", name)) == sha, f"changed pilot input {name}")
    parent = KIT
    builders = {"lite": LITE, "native": NATIVE}
    for stage, pin in (("C1", c1), ("C2", c2)):
        folder = pilot / stage
        record = verified(folder / "record.json", pin)
        require(record["source"] == subject and record["audit"] and record["status"] == "complete" and
                record["stage"] == stage and record["parent"] == parent and record["builders"] == builders,
                f"invalid pilot stage {stage}")
        require(set(record["install"]) == INSTALL, "incomplete installation")
        for name, sha in record["install"].items():
            require(digest(member(folder / "install", name)) == sha, f"wrong {stage}/{name}")
        check_actions(folder, record)
        products(folder, record)
        parent = pin
        builders = {k: record["install"][k + ".exe"] for k in builders}
    return original


def project(pilot, work, original, report):
    # Keep the compiler, SDK, standard library and runtime sources exactly as built.
    # Use current packaging scripts and public material without altering the pilot.
    public = subprocess.check_output(["pwsh", "-NoProfile", "-File", str(HERE / "public.ps1")],
                                     cwd=ROOT).decode("ascii").splitlines()
    source = work / "S"
    for name in sorted(set(original["files"]) | set(public)):
        base = pilot / "input" if name.startswith(("selfhost/src/", "std/", "sdk/", "runtime/")) or (
            name in ("selfhost/lite.toml", "bootstrap/embed.lite", "bootstrap/modules.txt")) else ROOT
        path = member(base, name)
        dest = source / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, dest)
        require(digest(dest) == digest(path), f"copy error {name}")
    command = ("$ErrorActionPreference='Stop'; $public = & ./tools/v08/boot/public.ps1; "
               "& ./bootstrap/inputs.ps1 -Source $env:BOOT_SOURCE -Runtime $env:BOOT_RUNTIME "
               "-Public $public -Destination $env:BOOT_MANIFEST")
    env = dict(os.environ, BOOT_SOURCE=str(source), BOOT_RUNTIME=str(pilot / "C2/install/toolchain/lib"),
               BOOT_MANIFEST=str(work / "projection.json"))
    subprocess.run(["pwsh", "-NoProfile", "-Command", command], cwd=ROOT, env=env, check=True)
    spec = read_json(work / "projection.json")
    changed = {k for k, v in original["files"].items() if spec["files"].get(k) != v}
    require(all(k.startswith("bootstrap/") and k.endswith(".ps1") for k in changed),
            f"non-packaging input changed {changed}")
    require(spec["runtime"] == original["runtime"] and spec["generated"] == original["generated"],
            "runtime or table changed")
    report.update(changed_scripts=sorted(changed), attachments=sorted(set(spec["files"]) - set(original["files"])))
    spec["preflight"] = report["pilot"]
    save(work / "input.json", spec)
    return spec


def exercise(pilot, work, report):
    source = work / "S"
    spec = project(pilot, work, review(pilot, **report["pilot"]), report)
    files, report["knowledge"] = stage_image(source, work / "input.json", pilot / "C2", work, spec)
    report["links"] = check_docs(files)
    archive = work / "preflight-only.zip"
    deterministic_zip(archive, files, checksums=True)
    report["archive"] = dict(verify_zip(archive, files), sha256=digest(archive))
    dev = work / "离线 解包"
    extracted = unpack(archive, dev, files)
    check_image(extracted, spec)
    require(check_docs(extracted) == report["links"], "unpacked link count")
    require(knowledge(dev, work / "readback", False, files) == report["knowledge"], "index readback")
    report["projection"] = digest(work / "input.json")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("pilot", type=Path)
    cli.add_argument("subject")
    cli.add_argument("c1")
    cli.add_argument("c2")
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    report = {"scope": "development packaging only", "pilot": dict(subject=args.subject, c1=args.c1, c2=args.c2)}
    try:
        exercise(args.pilot.resolve(strict=True), out, report)
    except Exception as error:
        report["first_difference"] = str(error)
        raise
    finally:
        save(out / "report.json", report)
