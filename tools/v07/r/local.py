"""Test only. Build an isolated dispatcher with C0. Keep every attempt."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile

ROOT = Path(__file__).resolve().parents[3]
PROBE = """import driver;
import rebuild;
int Main(List<string> args) {
    if (args.Count > 0 && args[0] == "build") { return driver.BuildProject(args); }
    if (args.Count > 0 && args[0] == "toolchain") { return driver.Toolchain(args); }
    return rebuild.Run(args);
}
"""


def record(root, name, env, args, expected=0, cwd=None):
    folder = root / name
    folder.mkdir()
    cmd = list(map(str, args))
    data = dict(argv=cmd, cwd=str(cwd or root), expected=expected)
    (folder / "request.json").write_text(json.dumps(data, ensure_ascii=False), encoding="utf8")
    p = subprocess.run(cmd, cwd=cwd or root, env=env, capture_output=True, timeout=3600)
    (folder / "stdout").write_bytes(p.stdout)
    (folder / "stderr").write_bytes(p.stderr)
    (folder / "exit").write_text(str(p.returncode))
    print(name, p.returncode, flush=True)
    assert p.returncode == expected, (name, p.stderr[:2000], p.stdout[:1800])
    return p


def setup(args):
    config = json.loads(args.config.read_text(encoding="utf8"))
    root = ROOT / "target/v07/R/local" / args.run
    root.mkdir(parents=True)
    (root / "temp").mkdir()
    (root / "evidence").mkdir()
    env = dict(SystemRoot=os.environ["SystemRoot"], PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
               TEMP=str(root / "temp"), TMP=str(root / "temp"), LIB=config["lib"],
               LITE_TOOLCHAIN=config["toolchain"], LITE_VERIFY_ROOT=str(root / "evidence"))
    kit = Path(config["toolchain"]).parent
    src = root / "selfhost"
    shutil.copytree(args.base / "src", src / "src", ignore=shutil.ignore_patterns("rebuild", "dprobe"))
    shutil.copytree(ROOT / "selfhost/src/rebuild", src / "src/rebuild")
    if args.integrated:
        shutil.copyfile(args.base / "lite.toml", src / "lite.toml")
    else:
        cmd = src / "src/cmd/lite"
        cmd.mkdir(exist_ok=True)
        (cmd / "main.lite").write_text(PROBE, encoding="utf8", newline="\n")
        (src / "lite.toml").write_text('[project]\nname="compiler"\nsource="src"\n[targets]\n' +
            ''.join(f'{name}="cmd.{name}"\n' for name in ("lite", "lexer", "parser", "checker", "resolver", "native")),
            encoding="utf8", newline="\n")
    shutil.copyfile(kit / "L0.txt", src / "lite.toolchain.lock")
    c0 = kit / "native.exe"
    exe = root / "lite.exe"
    if args.check:
        record(root, "check", env, [ROOT / "target/release/lite.exe", "check", "--project", "lite.toml",
                                    "--target", "lite", "--no-gc"], cwd=src)
        return
    p = record(root, "compile", env, [c0, "build", "--project", "lite.toml", "--target", "lite",
        "--no-gc", "--locked", "--profile", "dev", "--linker", "lld", "--no-cache",
        "--reproducible", "--json", "--json-version", "2"], cwd=src)
    shutil.copyfile(json.loads(p.stdout)["output"], exe)
    native = Path(config["compiler"]).with_name("native.exe")
    assert hashlib.sha256(native.read_bytes()).hexdigest() == config["native"]
    shutil.copyfile(native, root / "native.exe")
    exercise(root, env, exe, src, args.full)


def exercise(root, env, exe, src, full):
    def verify(label, flags, status=0, project=src, override=None):
        lock = project / "lite.toolchain.lock"
        before = lock.read_bytes()
        p = record(root, label, env | (override or {}), [exe, "verify", "--project", project / "lite.toml",
                   "--locked", "--json", *flags], status)
        assert before == lock.read_bytes()
        result = json.loads(p.stdout)
        assert result["version"] == 2 and not p.stderr and p.stdout.endswith(b"\n")
        assert result["complete"] == result["ok"] == (status == 0)
        if result["report"]:
            assert json.loads(Path(result["report"]).read_bytes()) == result
        if status:
            assert not result["verified_targets"] and not result["full_bootstrap"]
            return result
        assert result["independent_audit"] is False and result["status"] == "passed"
        assert result["full_bootstrap"] == ("full" in flags)
        records = result["comparisons"]
        names = result["verified_targets"]
        assert len(records) == len(names) * 6 + 1 + (6 if "--native-target" in flags else 0)
        for item in records:
            a, b = [Path(item[side]["path"]).read_bytes() for side in ("left", "right")]
            assert a and b and item["equal"] == (a == b)
            assert item["equal"] or item["layer"] == "map"
            assert item["left"]["sha256"] == hashlib.sha256(a).hexdigest()
            assert item["right"]["sha256"] == hashlib.sha256(b).hexdigest()
        for side in ("left", "right"):
            archive, = [row for row in records if row["layer"] == "archive"]
            with tarfile.open(archive[side]["path"]) as bundle:
                assert bundle.getnames() == [n + ".exe" for n in sorted(names)]
                images = [r for r in records if r["layer"] == "exe"]
                for row in images:
                    actual = bundle.extractfile(row["target"] + ".exe").read()
                    assert actual == Path(row[side]["path"]).read_bytes()
        return result

    def lock(project):
        record(root, "lock-" + project.name, env, [exe, "toolchain", "lock", "--project",
            project / "lite.toml", "--linker", "lld", "--json"])

    (src / "lite.toolchain.lock").rename(src / "old.lock")
    lock(src)
    for name, flags in (("no-stage", ["--bootstrap"]), ("unknown-stage", ["--bootstrap", "--stage", "other"]),
                        ("version", ["--bootstrap", "--stage", "lexer", "--json-version", "1"]),
                        ("duplicate", ["--bootstrap", "--stage", "lexer", "--stage", "full"]),
                        ("no-all", ["--repro"])):
        assert verify(name, flags, 2)["step"] == "arguments"
    small = root / "sample"
    small.mkdir()
    (small / "lite.toml").write_text('[project]\nname="r"\nsource="src"\n[targets]\nb="b"\na="a"\n')
    for name, value in (("b", 43), ("a", 42)):
        module = small / "src" / name
        module.mkdir(parents=True)
        (module / "main.lite").write_text(f"int Main() {{ return {value}; }}\n")
    lock(small)
    repro = ["--repro", "--all-targets"]
    lexer = ["--bootstrap", "--stage", "lexer"]
    all_six = ["--bootstrap", "--stage", "full"]
    verify("incomplete", all_six, 2, small)
    verify("missing-native-target", repro + ["--native-target", "c"], 2, small)
    verify("inside", repro, 2, small, {"LITE_VERIFY_ROOT": str(small / "unsafe")})
    assert not (small / "unsafe").exists()
    assert verify("repro", repro + ["--native-target", "a", "--json-version", "2"],
                  project=small)["verified_targets"] == ["a", "b"]
    junk = small / "src/a/old.obj"
    junk.write_bytes(b"stale")
    assert "old.obj" in verify("object", repro, 2, small)["reason"]
    junk.rename(root / "old.obj")
    backup = small / "lite.toolchain.lock"
    good = backup.read_bytes()
    backup.write_bytes(good.replace(b"lite=", b"lite=0"))
    assert "locked" in verify("tampered", repro, 2, small)["reason"]
    backup.write_bytes(good)
    (small / "src/a/main.lite").write_text("int Main() { return missing; }\n")
    assert verify("rejected", repro, 1, small)["status"] == "source_error"
    assert verify("lexer", lexer)["verified_targets"] == ["lexer"]
    if full:
        shutil.copytree(ROOT / "std", root / "std")
        (root / "bootstrap").mkdir()
        shutil.copyfile(ROOT / "bootstrap/embed.lite", root / "bootstrap/embed.lite")
        (src / "src/semantics/builtin/sources.lite").rename(root / "original.lite")
        result = verify("full", all_six)
        assert result["verified_targets"] == ["checker", "lexer", "lite", "native", "parser", "resolver"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("run")
    parser.add_argument("--config", type=Path, required=True, help="offline test kit paths, see tools/v07/d/verify.py")
    parser.add_argument("--base", type=Path, default=ROOT / "selfhost")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--integrated", action="store_true", help="use the original complete cmd.lite and manifest")
    setup(parser.parse_args())
