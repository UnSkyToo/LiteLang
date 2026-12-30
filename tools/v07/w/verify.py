"""Isolated C0 workspace checks. Run with python -I tools/v07/w/verify.py."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "target/v07/W/verify"
RUN = OUT / f"{1 + max([int(x.name) for x in OUT.glob('[0-9]*')] or [0]):04d}"
RUN.mkdir(parents=True)


def build():
    stage = subprocess.run([
        "pwsh", "-NoProfile", "-Command",
        "& ./bootstrap/prepare.ps1 -Kit ./dist/lite-0.6.0-windows-x64.zip "
        f"-Destination ./{RUN.relative_to(ROOT).as_posix()}/C0 -Std ./std | ConvertTo-Json",
    ], cwd=ROOT, capture_output=True)
    (RUN / "prep.json").write_bytes(stage.stdout)
    (RUN / "prep.err").write_bytes(stage.stderr)
    stage.check_returncode()
    kit = json.loads(stage.stdout)
    for directory in ["syntax", "semantics/builtin", "semantics/merge", "semantics/source", "workspace", "json"]:
        shutil.copytree(ROOT / "selfhost/src" / directory, RUN / "src" / directory)
    (RUN / "src/probe").mkdir()
    shutil.copyfile(Path(__file__).with_name("probe.lite"), RUN / "src/probe/main.lite")
    (RUN / "lite.toml").write_bytes(b'[project]\nname = "w"\nsource = "src"\n[targets]\nprobe = "probe"\n')
    shutil.copyfile(kit["Lock"], RUN / "lite.toolchain.lock")
    cmd = [kit["Native"], "build", "--project", "lite.toml", "--target", "probe",
           "--profile", "dev", "--debug", "none", "--linker", "lld", "--no-cache",
           "--no-gc", "--locked", "--reproducible", "--json", "--json-version", "2"]
    env = dict(SystemRoot=os.environ["SystemRoot"], TEMP=str(RUN), TMP=str(RUN),
               PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
               LIB=kit["Lib"], LITE_TOOLCHAIN=kit["Toolchain"])
    (RUN / "build.json").write_text(json.dumps([cmd, env]), encoding="utf-8")
    result = subprocess.run(cmd, cwd=RUN, env=env, capture_output=True)
    (RUN / "build.out").write_bytes(result.stdout)
    (RUN / "build.err").write_bytes(result.stderr)
    (RUN / "build.exit").write_text(str(result.returncode))
    if result.returncode:
        print(result.stdout.decode()[:3000], result.stderr.decode()[:1000])
        sys.exit(result.returncode)
    return RUN / json.loads(result.stdout)["output"]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def probe(name, folder, args, *, mode="read", arg="-", options="", change=None,
          data=b"", error="", program=None):
    log = RUN / "evidence" / name
    log.mkdir(parents=True)
    cmd = [str(program or exe), mode, arg, options, *args]
    (log / "case.json").write_text(json.dumps(dict(
        cwd=str(folder), command=cmd, expected_error=error)), encoding="utf-8")
    (log / "stdin").write_bytes(data)
    with subprocess.Popen(cmd, cwd=folder, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, bufsize=0,
                          env={"SystemRoot": os.environ["SystemRoot"]}) as child:
        prefix = b""
        if change:
            while line := child.stdout.readline():
                prefix += line
                if line == b"ready\n":
                    change()
                    break
        out, err = child.communicate(data, timeout=30)
        out = prefix + out
        (log / "stdout").write_bytes(out)
        (log / "stderr").write_bytes(err)
        (log / "exit").write_text(str(child.returncode))
        assert child.returncode == (2 if error else 0), (name, child.returncode, err, out[:300])
        assert (error.encode() in err if error else not err), (name, err)
        if change:
            assert prefix.endswith(b"ready\n"), name
        return out.decode().splitlines()


def single():
    root = RUN / "single"
    root.mkdir()
    batch = (ROOT / "examples/batch.lite").read_bytes()
    path = root / "batch.lite"
    path.write_bytes(batch)
    args = [path.name]
    initial = probe("batch", root, args, mode="write")
    assert initial[1] == "work 1 1 1" and initial[3] == f"file batch.lite batch 674 0 {sha(batch)}"
    assert initial[0].split()[3] == sha(exe.read_bytes())
    three = probe("batch-original", root, args, mode="batch", arg="")
    one = ["project batch 1", "member batch.lite 0"]
    assert three == initial + one * 3
    for i in range(3):
        assert probe(f"batch-fresh-{i}", root, args, mode="project", arg="") == initial + one
    snapshots = probe("overlay", root, args, mode="candidate", arg=path.name,
                      data=batch.replace(b"limit", b"minimum"))
    assert snapshots[:4] == snapshots[-4:] == initial
    assert snapshots[5].split()[1] != initial[0].split()[1]
    assert snapshots[8].endswith(sha(batch.replace(b"limit", b"minimum")))
    assert path.read_bytes() == batch
    path.write_bytes(batch.replace(b"limit", b"minimum"))
    assert probe("fresh-candidate", root, args)[0].split()[1] == snapshots[5].split()[1]
    path.write_bytes(batch)
    same = probe("same-bytes", root, args, mode="candidate", arg=path.name, data=batch)
    assert same[5].split()[1] == initial[0].split()[1]
    probe("candidate-write", root, args, mode="reject", arg=path.name, data=batch,
          error="expected disk baseline")
    for index, bad in enumerate(["../batch.lite", "./batch.lite", "BATCH.lite", "std.io", str(path)]):
        probe(f"outside-{index}", root, args, mode="candidate", arg=bad, error="not an editable source")
    assert probe("options", root, args, options="no-gc")[0] != initial[0]
    other = RUN / "different-location.exe"
    shutil.copyfile(exe, other)
    copied = probe("same-tool-copy", root, args, program=other)
    assert copied[0].split()[1] == initial[0].split()[1] and copied[0] != initial[0]
    stat = path.stat()

    def edit():
        path.write_bytes(batch.replace(b">=", b"> "))
        os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
        assert path.stat().st_mtime_ns == stat.st_mtime_ns and path.stat().st_size == stat.st_size

    probe("same-time", root, args, mode="wait", change=edit, error="stale workspace")
    path.write_bytes(batch)
    assert probe("restored", root, args)[0] == initial[0]
    original = RUN / "original.lite"

    def substitute():
        path.rename(original)
        path.write_bytes(batch)

    probe("replace-same", root, args, mode="wait", change=substitute, error="stale workspace")
    after = probe("new-object", root, args)
    assert after[0].split()[1] != initial[0].split()[1] and after[0].split()[4] == initial[0].split()[4]
    path.write_bytes(b"")
    assert probe("empty", root, args)[3].endswith(sha(b""))
    for byte in (254, 255):
        raw = b"//" + bytes([byte])
        path.write_bytes(raw)
        damaged = probe(f"damaged-{byte}", root, args)
        assert damaged[3].endswith(sha(raw)) and damaged[4] == "invalid 2 3 3"
    probe("damaged-write", root, args, mode="write", error="UTF8 2 3")
    path.write_bytes(b"import missing;")
    assert "missing missing" in probe("missing", root, args)
    dep = root / "missing.lite"
    probe("created", root, args, mode="wait", change=lambda: dep.write_bytes(b""), error="stale workspace")
    probe("deleted", root, args, mode="wait", change=lambda: dep.rename(RUN / "removed.lite"),
          error="stale workspace")
    dep.write_bytes(b"")
    path.write_bytes(batch)
    probe("unread-import", root, args, mode="candidate", arg=path.name, data=b"import missing;",
          error="source outside snapshot")
    imported = probe("impact-import", root, args, mode="impact", arg=path.name, data=b"import missing;",
                     error="read-only impact snapshot")
    assert any(line.startswith("file missing.lite missing 0 ") for line in imported)
    assert path.read_bytes() == batch
    probe("drop-during-overlay", root, args, mode="candidate", arg=path.name,
          data=batch, change=lambda: path.rename(RUN / "away.lite"))
    probe("no-entry", root, args, error="missing entry")
    for name in ("ascii", "binary", "env", "fs", "identity", "io", "path", "process"):
        std = probe(f"std-{name}", root, [f"std.{name}"], options="api")
        assert std[1].startswith("work 0 0 ")
        assert any(line.endswith(sha((ROOT / f"std/{name}.lite").read_bytes())) for line in std)
    probe("builtin-write", root, ["std.io"], options="api", mode="write", error="read-only standard")
    probe("builtin-no-gc", root, ["std.io"], options="api-no-gc")
    probe("unknown-builtin", root, ["std.unknown"], options="api", error="expected file.lite")


def project():
    root = RUN / "project"
    shared = root / "src/common"
    shared.mkdir(parents=True)
    manifest = root / "lite.toml"
    manifest.write_bytes(b'[project]\nname="six"\nsource="src"\n[targets]\nb="b"\na="a"\n'
                         b'e="a"\nf="b"\nc="a"\nd="b"\n[build]\ngc="forbid"\n')
    for name in ("b", "a"):
        entry = root / "src" / name / "main.lite"
        entry.parent.mkdir()
        entry.write_bytes(b"import common; int Main() { return common.F(); }")
    (shared / "z.lite").write_bytes(b"import std.io; pub int F() { return 42; }")
    (shared / "a.lite").write_bytes(b"")
    args = ["--project", "lite.toml", "--all-targets"]
    first = probe("all", root, args, mode="compat")
    assert first[1:3] == ["work 5 5 5", "available 6 selected 6"]
    assert [line.split()[1] for line in first[3:]] == [
        "src/a/main.lite", "src/b/main.lite", "src/common/a.lite", "src/common/z.lite", "std.io"]
    assert [line.split()[4] for line in first[3:]] == ["3", "3", "6", "6", "6"]
    assert first == probe("write", root, args, mode="write")
    probe("project-group", root, args, mode="group", error="read-only target projection")
    (shared / "other.txt").write_bytes(b"unrelated")
    assert first == probe("unrelated", root, args)
    selected = [*args[:-1], "--target", "a"]
    partial = probe("one", root, selected)
    assert partial[1:3] == ["work 4 4 4", "available 6 selected 1"]
    assert partial[0] != first[0]
    probe("partial", root, selected, mode="write", error="incomplete target selection")
    probe("unselected", root, selected, mode="batch", arg="b", error="unselected target")
    batch = probe("batch-three", root, args, mode="batch", arg="a")
    expected = ["project a 4"] + [f"member {line.split()[1]} 1" for line in partial[3:]]
    assert batch == first + expected * 3
    fresh = [probe(f"fresh-{i}", root, args, mode="project", arg="a") for i in range(3)]
    assert all(rows == first + expected for rows in fresh)
    print("Three projections vs fresh loads", batch[1], [rows[1] for rows in fresh])
    new = b"import std.io; pub int F() { return 43; }"
    overlay = probe("project-overlay", root, args, mode="candidate", arg="src/common/z.lite", data=new)
    assert overlay[:8] == overlay[-8:] == first and overlay[15].endswith(sha(new))
    assert (shared / "z.lite").read_bytes() != new
    probe("manifest-overlay", root, args, mode="candidate", arg="lite.toml", error="not an editable")
    probe("std-overlay", root, args, mode="candidate", arg="std.io", error="not an editable")
    probe("other-target-overlay", root, selected, mode="candidate", arg="src/b/main.lite",
          error="not an editable")
    mirror = RUN / "mirror"
    for f in sorted(root.rglob("*"), reverse=True):
        if f.is_file():
            dest = mirror / f.relative_to(root)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(f, dest)
    twin = probe("reordered", mirror, args)
    assert first[0].split()[4] == twin[0].split()[4] and first[0].split()[1] != twin[0].split()[1]
    probe("manifest-change", mirror, args, mode="wait",
          change=lambda: (mirror / "lite.toml").write_bytes(manifest.read_bytes() + b"# comment"),
          error="stale workspace")
    probe("extra-member", root, args, mode="wait", change=lambda: (shared / "new.lite").write_bytes(b""),
          error="stale workspace")
    probe("entry-removed", root, args, mode="wait",
          change=lambda: (root / "src/b/main.lite").rename(RUN / "gone.lite"),
          error="missing entry module b")
    probe("independent", root, selected)
    (shared / "link.lite").hardlink_to(shared / "a.lite")
    probe("duplicate", root, selected, error="duplicate physical source")
    (RUN / "alias.lite").hardlink_to(mirror / "src/common/a.lite")
    probe("link-read", mirror, args)
    probe("link-write", mirror, args, mode="write", error="src/common/a.lite")
    junction = root / "src/b"
    junction.rename(RUN / "old-b")
    result = subprocess.run([
        "pwsh", "-NoProfile", "-Command",
        "New-Item -ItemType Junction -Path ./project/src/b -Target (Resolve-Path ./mirror/src/b).Path",
    ], cwd=RUN, capture_output=True)
    (RUN / "junction.out").write_bytes(result.stdout)
    (RUN / "junction.err").write_bytes(result.stderr)
    result.check_returncode()
    probe("reparse", root, [*args[:-1], "--target", "b"], error="refusing reparse point")


if __name__ == "__main__":
    print(RUN, flush=True)
    shutil.copyfile(__file__, RUN / "verify.py")
    exe = build()
    single()
    project()
    results = {p.name: int((p / "exit").read_text()) for p in sorted((RUN / "evidence").iterdir())}
    (RUN / "results.json").write_text(json.dumps(dict(
        passed=len(results), probe=sha(exe.read_bytes()), exits=results), indent=2), encoding="utf-8")
    print("Passed", len(results), "cases")
