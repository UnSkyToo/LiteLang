"""Inject a single fault in the first tree after validation, while the
second build runs. Only copies created by this test are modified.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3] / "target/v07/R"
CASES = {
    "different": (1, "different original bytes"),
    "missing": (2, "missing"),
    "cache": (2, "unexpected files or cache"),
    "manifest": (2, "damaged build manifest"),
    "lock": (2, "stage lock changed"),
    "inputs": (2, "wrong input"),
    "map": (2, "digest mismatch"),
}


def inject(folder, case):
    path, = folder.glob("verify-*/a/project/.lite/build/*/current.json")
    row = json.loads(path.read_bytes())["outputs"][0]
    project = path.parents[3]
    obj = Path(row["artifacts"]["object"])
    assert obj.resolve().is_relative_to(project.resolve()) and obj.name == "program.obj"
    if case == "different":
        data = obj.read_bytes()
        obj.write_bytes(data[:12] + bytes([data[12] ^ 1]) + data[13:])
    elif case == "missing":
        obj.rename(folder / "removed.obj")
    elif case == "cache":
        (project / ".lite/cache").mkdir()
    elif case == "manifest":
        path.write_bytes(b"{}\n")
    elif case == "lock":
        with (project / "lite.toolchain.lock").open("ab") as out:
            out.write(b"unused=0\n")
    elif case == "inputs":
        (project / "src/a/main.lite").write_bytes(b"int Main() { return 43; }\n")
    elif case == "map":
        with obj.with_name("program.map").open("ab") as out:
            out.write(b"damaged")
    else:
        raise ValueError(case)


def trial(root, env, case, expected, reason):
    folder = root / case
    folder.mkdir()
    cmd = [str(root / "lite.exe"), "verify", "--repro", "--all-targets", "--locked",
           "--project", "sample/lite.toml", "--json"]
    (folder / "request.json").write_text(json.dumps(
        dict(case=case, expected=expected, reason=reason, argv=cmd, cwd=str(root))))
    with subprocess.Popen(cmd, cwd=root, env=env | {"LITE_VERIFY_ROOT": str(folder)},
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        until = time.monotonic() + 120
        while not list(folder.glob("verify-*/路径 b/project/build-log/request.json")):
            if proc.poll() is not None or time.monotonic() > until:
                proc.kill()
                raise AssertionError((case, "second round never started", proc.communicate()))
            time.sleep(.01)
        inject(folder, case)
        out, err = proc.communicate(timeout=120)
    (folder / "stdout").write_bytes(out)
    (folder / "stderr").write_bytes(err)
    (folder / "exit").write_text(str(proc.returncode))
    result = json.loads(out)
    print(case, proc.returncode, result.get("reason"), flush=True)
    assert not err and proc.returncode == expected and reason in result["reason"]
    assert not result["complete"] and not result["ok"] and not result["verified_targets"]
    if case == "different":
        diff = result["first_difference"]
        assert result["status"] == "diverged" and diff["target"] == "a"
        assert diff["layer"] == "object" and diff["offset"] == 12
        assert diff["left"] ^ diff["right"] == 1


def main(args):
    config = json.loads(args.config.read_text(encoding="utf8"))
    src = ROOT / "local" / args.kit
    root = ROOT / "faults" / args.run
    root.mkdir(parents=True)
    (root / "temp").mkdir()
    for name in ("lite.exe", "native.exe"):
        shutil.copyfile(src / name, root / name)
    test = json.loads((src / "repro/stdout").read_bytes())
    project = Path(test["evidence"]) / "a/project"
    shutil.copytree(project / "src", root / "sample/src")
    for name in ("lite.toml", "lite.toolchain.lock"):
        shutil.copyfile(project / name, root / "sample" / name)
    env = dict(SystemRoot=os.environ["SystemRoot"], PATH=str(Path(os.environ["SystemRoot"]) / "System32"),
               TEMP=str(root / "temp"), TMP=str(root / "temp"), LIB=config["lib"],
               LITE_TOOLCHAIN=config["toolchain"])
    for case, (expected, reason) in CASES.items():
        trial(root, env, case, expected, reason)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("run")
    parser.add_argument("--kit", required=True, help="successful tools/v07/r/local.py run identifier")
    parser.add_argument("--config", type=Path, required=True)
    main(parser.parse_args())
