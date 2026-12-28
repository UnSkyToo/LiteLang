"""Compile the two LiteLang probes in isolation and compare their own output."""

import argparse
import json
from pathlib import Path
import subprocess
import shutil
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MANIFEST = ('\ufeff# 项目\r\n[targets]\r\nz="cmd.last"\r\na\t=\t"cmd.first" # first\r\n'
            '[project]\r\nname="demo"\r\nsource="lib/src"')
FILES = {
    "lite.toml": MANIFEST,
    "lib/src/base/Z.lite": "import std.io;",
    "lib/src/base/a.lite": "",
    "lib/src/base/中 文.lite": "\ufeff// source\r\npub int V() { return 42; }",
    "lib/src/left/a.lite": "import base; pub int L() { return 1; }",
    "lib/src/right/b.lite": "import base; pub int R() { return 2; }",
    "lib/src/cmd/first/main.lite": "import left as l; import right; import absent; int Main() { return 1; }",
    "lib/src/cmd/last/main.lite": "import right; int Main() { return 2; }",
    "lib/src/base/sub/bad.lite": "bad child",
    "lib/src/base/x.LITE": "bad case",
    "lib/src/std/io/evil.lite": "bad shadow",
}


def build(lite, project):
    for label in ("memory", "disk", "probe"):
        shutil.copytree(HERE / label, project / "src" / label)
    for module in ("syntax", "semantics/source", "semantics/merge", "semantics/builtin"):
        shutil.copytree(ROOT / "selfhost/src" / module, project / "src" / module)
    shutil.copyfile(HERE / "lite.toml", project / "lite.toml")
    for label in ("memory", "disk"):
        result = subprocess.run([lite, "build", "--project", "lite.toml", "--target", label,
                                 "--no-gc", "--test-runtime", "--json"], cwd=project,
                                stdout=subprocess.PIPE, timeout=180)
        report = json.loads(result.stdout)
        assert result.returncode == 0, report.get("diagnostics")
        external = {"env.args", "env.cwd", "fs.list", "fs.read"}
        assert set(report["effects"]) & external == (external if label == "disk" else set()), report["effects"]
        linked = {obj.stem for obj in (project / ".lite" / label).glob("*.obj")}
        assert "gc" not in linked and "table" in linked, linked
        assert linked & {"fs", "args"} == ({"fs", "args"} if label == "disk" else set()), linked
    return project / ".lite"


def check(output, cwd):
    def run(label, *args, status=0, here=cwd):
        result = subprocess.run([output / label / f"{label}.exe", *args], cwd=here,
                                capture_output=True, timeout=30)
        assert result.returncode == status, (args, result)
        assert b"live=0" in result.stderr, (args, result.stderr)
        return result.stdout.decode("utf-8").splitlines()

    root = cwd / "工程 甲🦀"

    def write(name, text):
        dest = root / name
        dest.parent.mkdir(exist_ok=True, parents=True)
        dest.write_bytes(text.encode("utf-8") if isinstance(text, str) else text)
        return dest

    for name, text in FILES.items():
        write(name, text)
    project = ("--project", root / "lite.toml")
    rows = run("disk", *project, "--all-targets")
    assert rows == run("memory")
    assert rows[:9] == [
        "target a", "target z",
        "base lib/src/base/Z.lite 14 2 0 a z",
        "base lib/src/base/a.lite 0 1 0 a z",
        "base lib/src/base/中 文.lite 40 7 0 a z",
        "cmd.first lib/src/cmd/first/main.lite 71 11 0 a",
        "cmd.last lib/src/cmd/last/main.lite 38 8 0 z",
        "left lib/src/left/a.lite 38 8 0 a",
        "right lib/src/right/b.lite 38 8 0 a z",
    ], rows
    assert len(rows) == 10 and rows[9].startswith("std.io std.io ") and rows[9].endswith(" 0 a z")
    run("disk", *project, status=2)
    run("disk", *project, "--all-targets", "--target", "z", status=2)
    run("disk", *project, "--target", "missing", status=2)
    write("lib/src/cmd/first/bad.lite", b"//a\r\n\xf0\x9f")
    only = run("disk", "--target", "z", *project)
    assert only[0] == "target z" and len(only) == 7 and all(row.endswith(" z") for row in only)
    assert "cmd.first lib/src/cmd/first/bad.lite invalid 5 7 7 a" in run("disk", *project, "--all-targets")
    write("lib/src/absent/recovered.lite", "import left;")
    assert run("disk", *project, "--target", "a")[1].startswith("absent lib/src/absent/recovered.lite ")
    write("lite.toml", MANIFEST.replace('z="cmd.last"\r\n', ''))
    assert run("disk", *project)[0] == "target a"
    (root / "lib/src/base/same.lite").hardlink_to(root / "lib/src/base/a.lite")
    run("disk", *project, status=2)
    for bad in ('source="../src"', 'source="lib//src"', 'source="lib/src" trailing',
                'source="lib/src"\n[targets]', 'source="lib/src"\nextra="x"'):
        write("lite.toml", MANIFEST.replace('source="lib/src"', bad))
        assert "byte " in run("disk", *project, "--all-targets", status=2)[0]
    write("lite.toml", b"#\xff!")
    assert "[1,2)" in run("disk", *project, "--target", "a", status=2)[0]
    # A file input ignores the manifest, unrelated files and the launch directory.
    entry = write("-入口.lite", "import dep; import missing; import std.fs;")
    (cwd / "dep.lite").write_bytes(b"wrong directory")
    wrong = write("Dep.lite", "wrong spelling")
    assert len(run("disk", "--", entry.name, here=root)) == 4
    wrong.rename(root / "unused.lite")
    write("dep.lite", b"\xef\xbb\xbf// \xe4\xb8\xad\r\n\xffMORE")
    assert "dep dep.lite invalid 11 12 16" in run("disk", entry)
    write("dep.lite", "import loop;")
    write("loop.lite", "import dep;")
    assert len(run("disk", entry)) == 6
    # ReadUtf8 never returns a valid prefix as the contents of a damaged file.
    broken = write("broken.lite", b"import dep;\r\n\xfftail")
    assert run("disk", broken) == ["broken broken.lite invalid 13 14 18"]
    run("disk", entry, "--target", "z", status=2)
    run("disk", status=2)
    run("disk", root / "absent.lite", status=2)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("lite", type=Path, help="path to lite.exe")
    parser.add_argument("--work", type=Path, default=ROOT / "target/v04-h")
    args = parser.parse_args()
    args.work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.work.resolve()) as tmp:
        cwd = Path(tmp)
        output = build(args.lite.resolve(), cwd / "project")
        check(output, cwd)
    print("source provider checks passed")


if __name__ == "__main__":
    main()
