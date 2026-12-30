"""Test-side postcheck. No output from this program feeds the build chain."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[3] / "target/v07/R"
NAMES = ["checker", "lexer", "lite", "native", "parser", "resolver"]
SOURCE = b"int Main() { return 42; }\n"
ERROR = b"int Main() { return missing; }\n"


def digest(file):
    return hashlib.sha256(Path(file).read_bytes()).hexdigest()


def run(work, tag, exe, args=(), stdin=b"", expected=0):
    env = dict(SystemRoot=os.environ["SystemRoot"], PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
               TEMP=str(work), TMP=str(work))
    cmd = [str(exe), *args]
    record = work / tag
    record.mkdir()
    (record / "request.json").write_text(json.dumps(dict(argv=cmd, expected=expected)))
    (record / "stdin").write_bytes(stdin)
    p = subprocess.run(cmd, input=stdin, cwd=work, env=env, capture_output=True, timeout=20)
    (record / "stdout").write_bytes(p.stdout)
    (record / "stderr").write_bytes(p.stderr)
    (record / "exit").write_text(str(p.returncode))
    assert p.returncode == expected and not p.stderr and p.stdout.endswith(b"\n"), (tag, p)
    return p.stdout


def smoke(work, files):
    work.mkdir()
    (work / "ok.lite").write_bytes(SOURCE)
    (work / "bad.lite").write_bytes(ERROR)
    for name in ("lite", "native"):
        assert run(work, name, files[name], ["--version"]) == f"{name} 0.7.0\n".encode()
    for tag, status in (("ok", 0), ("bad", 1)):
        data = run(work, "lite-" + tag, files["lite"], ["check", tag + ".lite", "--json", "--json-version", "2"],
                   expected=status)
        assert json.loads(data)["ok"] == (status == 0)
        for target, phase in (("resolver", "names"), ("checker", "check")):
            args = [tag + ".lite"]
            full = run(work, target + tag, files[target], args, expected=status)
            count = run(work, target + tag + "-count", files[target], args + ["--count-only"], expected=status)
            row = json.loads(count)
            assert json.loads(full.splitlines()[-1]) == row and len(full.splitlines()) > 1
            assert row["event"] == "Summary" and row["version"] == 1 and row["phase"] == phase
            assert row["status"] == ("ok" if status == 0 else "error")
    tokens = run(work, "lexer", files["lexer"], stdin=b"->")
    assert [json.loads(line) for line in tokens.splitlines()] == [
        dict(kind="Symbol", start=0, end=2), dict(kind="Eof", start=2, end=2)]
    tree = run(work, "parser", files["parser"], stdin=SOURCE)
    summary = json.loads(tree.splitlines()[-1])
    assert summary["event"] == "Summary" and summary["version"] == 3 and summary["errors"] == 0
    assert summary["bytes"] == len(SOURCE) and summary["nodes"] > 0


def repro(src, out, previous, config):
    """Rebuild the entire tree with jobs 1 and 2, compare both with full."""
    project = out / "selfhost"
    shutil.copytree(previous / "a/project/src", project / "src")
    for key in ("lite.toml", "lite.toolchain.lock"):
        shutil.copyfile(src / "selfhost" / key, project / key)
    evidence = out / "evidence"
    evidence.mkdir()
    temp = out / "temp"
    temp.mkdir()
    inputs = json.loads(config.read_text(encoding="utf8"))
    env = dict(SystemRoot=os.environ["SystemRoot"], PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
               TEMP=str(temp), TMP=str(temp), LIB=inputs["lib"], LITE_TOOLCHAIN=inputs["toolchain"],
               LITE_VERIFY_ROOT=str(evidence))
    cmd = [str(src / "lite.exe"), "verify", "--repro", "--all-targets", "--locked", "--project",
           "selfhost/lite.toml", "--json"]
    (out / "request.json").write_text(json.dumps(dict(argv=cmd, expected=0)))
    p = subprocess.run(cmd, cwd=out, env=env, capture_output=True, timeout=3600)
    (out / "stdout").write_bytes(p.stdout)
    (out / "stderr").write_bytes(p.stderr)
    (out / "exit").write_text(str(p.returncode))
    assert p.returncode == 0 and not p.stderr, (p.stdout[:1024], p.stderr[:1024])
    data = json.loads(p.stdout)
    assert data["verified_targets"] == NAMES and len(data["comparisons"]) == 37
    for side, count in (("a", 1), ("路径 b", 2)):
        work = Path(data["evidence"]) / side
        current = json.loads((work / "project/build-log/stdout").read_bytes())
        base = json.loads((previous / side / "project/build-log/stdout").read_bytes())
        assert current["jobs"] == count
        for a, b in zip(current["outputs"], base["outputs"], strict=True):
            assert a["target"] == b["target"]
            for key in ("ir", "object", "exe", "instances"):
                assert Path(a["artifacts"][key]).read_bytes() == Path(b["artifacts"][key]).read_bytes()
        assert (work / "programs.tar").read_bytes() == (previous / side / "programs.tar").read_bytes()
    print("OK: six-target jobs 1/2 replay also matches both full generations")


def audit(kit, name, config):
    src = ROOT / "local" / kit
    out = ROOT / "audit" / name
    out.mkdir(parents=True)
    result = json.loads((src / "full/stdout").read_bytes())
    assert result["full_bootstrap"] and result["verified_targets"] == NAMES
    assert not result["independent_audit"] and len(result["comparisons"]) == 37
    root = Path(result["evidence"])
    assert root.resolve().is_relative_to(src.resolve())
    lock = (src / "selfhost/lite.toolchain.lock").read_bytes()
    assert not (src / "selfhost/src/semantics/builtin/sources.lite").exists()
    parent = src
    records = []
    for side in ("a", "路径 b"):
        stage = root / side
        project = stage / "project"
        generated = project / "src/semantics/builtin/sources.lite"
        assert generated.read_bytes() == (src / "original.lite").read_bytes()
        assert (project / "lite.toolchain.lock").read_bytes() == lock == (stage / "prepare/lite.toolchain.lock").read_bytes()
        for folder in (project, stage / "prepare"):
            request = json.loads((folder / "build-log/request.json").read_bytes())
            assert request["sha256"] == digest(parent / "lite.exe")
            assert Path(request["file"]).samefile(parent / "lite.exe")
            assert {"--no-cache", "--locked", "--no-gc", "--reproducible"} <= set(request["args"])
        rows = json.loads((project / "build-log/stdout").read_bytes())["outputs"]
        assert [r["target"] for r in rows] == NAMES
        files = {r["target"]: Path(r["output"]) for r in rows}
        for row in rows:
            assert row["compiler"] == digest(parent / "lite.exe")
            assert files[row["target"]].resolve().is_relative_to(project.resolve())
            assert digest(row["output"]) == row["sha256"]["exe"]
        records.append(dict(stage=side, parent=digest(parent / "lite.exe"),
                            outputs={k: digest(v) for k, v in files.items()}))
        if side == "a":
            parent = root / "handoff"
            for target in ("lite", "native"):
                assert files[target].read_bytes() == (parent / (target + ".exe")).read_bytes()
            lock = b"".join((key + b"=" + digest(files[key.decode()]).encode() + b"\n"
                             if key in (b"lite", b"native") else line)
                            for line in lock.splitlines(True) for key in [line.split(b"=", 1)[0]])
        smoke(out / side, files)
    assert records[0]["outputs"] == records[1]["outputs"]
    (out / "result.json").write_text(json.dumps(records, indent=2), encoding="utf8")
    print("OK: both six-target sets, isolated handoff, regenerated std and CLI probes", flush=True)
    if config:
        repro(src, out, root, config)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("run")
    parser.add_argument("--kit", required=True, help="local.py --integrated --full run identifier")
    parser.add_argument("--repro-config", type=Path, help="optional second six-target run with jobs 1/2")
    args = parser.parse_args()
    audit(args.kit, args.run, args.repro_config)
