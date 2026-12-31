"""Custodian-side adapter. Runs only a pinned private executor in a fresh confined work tree."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from closed import EXECUTOR, SEALED, check, inside, pinned, read, save, sha


def authenticate(request, mode, args):
    check(request["executor"] == EXECUTOR and request["sealed"] == SEALED, "custody identity")
    check(re.fullmatch("[a-f0-9]{32}", request["nonce"]) and request["mode"] == mode, "bad request")
    paths = request["paths"]
    for name in ("source", "criteria", "lock", "kit_manifest"):
        pinned(Path(paths[name]), request["kit" if name == "kit_manifest" else name])
    kit = Path(paths["kit"])
    for name, key in read(Path(paths["kit_manifest"])).items():
        pinned(inside(kit, name), key)
    if mode == "prepare":
        check(request["label"] == mode and request["binary"] is None and len(args) == 1 and
              request["subject"] == request["source"], "prepare request")
        root = Path(args[0])
        check(root.is_absolute(), "copy path")
        for name, key in read(Path(paths["source"]))["files"].items():
            pinned(inside(root, name), key)
    else:
        stage, tool = request["label"].split("-")
        check(stage in ("base", "changed", "restored") and tool in ("lite", "native") and
              mode == ("changed" if stage == "changed" else "base") and
              (stage == "changed") == (request["source"] != request["subject"]), "wrong stage")
        check(len(args) == 3 and args[1] == request["binary"] and Path(args[2]) == kit and
              Path(args[0]).name == tool + ".exe", "wrong command")
        pinned(Path(args[0]), request["binary"])


def output_root(session, mode, raw):
    line = raw.decode("utf-8").rstrip("\r\n")
    prefix = "" if mode == "prepare" else f"ok {mode} "
    check(line.startswith(prefix) and "\n" not in line and "\r" not in line, "wrong status")
    root = Path(line[len(prefix):]).resolve(strict=True)
    check(root.is_dir() and root.parent == session / "variant", "foreign evidence")
    return root


def validate_overlay(folder, source):
    files = read(source)["files"]
    changes = {}
    for mode in ("base", "changed"):
        root = inside(folder, mode)
        paths = [p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()]
        check(len(paths) == 1, "expected single overlay")
        name, = paths
        check(name.startswith("selfhost/src/") and name.endswith(".lite") and name in files,
              "unexpected overlay")
        key = sha(inside(root, name))
        if mode == "base":
            check(key == files[name], "wrong original")
            original = name
        else:
            check(original == name and key != files[name], "ineffective preparation")
            changes[name] = key
    return changes


def invoke(session, request, mode, args):
    # An isolated copy gives the pinned executor a run-local output parent.
    # Never modify the archived executor, its material, or the supplied source tree.
    with tempfile.TemporaryDirectory(dir=session) as scratch:
        private = Path(scratch) / "private"
        private.mkdir()
        for field, filename in (("executor", "judge.py"), ("sealed", "sealed.json")):
            original = pinned(Path(request["custody"][field]), request[field])
            dest = private / filename
            shutil.copyfile(original, dest)
            pinned(dest, request[field])
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "ProgramFiles", "ProgramFiles(x86)",
                                         "ProgramData", "ComSpec", "PATH") if k in os.environ}
        env.update(TEMP=scratch, TMP=scratch)
        with (session / "stdout").open("xb") as out, (session / "stderr").open("xb") as err:
            result = subprocess.run([sys.executable, "-I", "-B", "-X", "utf8", private / "judge.py",
                                     mode, *args], cwd=session, env=env, stdin=subprocess.DEVNULL,
                                    stdout=out, stderr=err, timeout=540)
        save(session / "exit.json", {"exit": result.returncode})
        check(result.returncode == 0 and (session / "stderr").stat().st_size == 0, "execution failed")
        pinned(private / "judge.py", request["executor"])
        pinned(private / "sealed.json", request["sealed"])
    check(not Path(scratch).exists(), "cleanup not confirmed")
    return output_root(session, mode, (session / "stdout").read_bytes())


def serve(directory, request, mode, args):
    authenticate(request, mode, args)
    session = inside(directory, request["nonce"])
    session.mkdir()
    folder = invoke(session, request, mode, args)
    authenticate(request, mode, args)
    proof = dict(request=request, files={})
    if mode == "prepare":
        proof["change"] = validate_overlay(folder, Path(request["paths"]["source"]))
    else:
        check(any(folder.glob("*.json")) and any(folder.glob("*.out")) and any(folder.glob("*.err")),
              "missing execution records")
    for path in session.rglob("*"):
        if path.is_file():
            name = path.relative_to(directory).as_posix()
            proof["files"][name] = sha(inside(directory, name))
    target = session / "proof.json"
    save(target, proof)
    return dict(request=request, status="prepared" if mode == "prepare" else "passed",
                cleanup=True, evidence=target.relative_to(directory).as_posix(), sha256=sha(target))


def main():
    path, mode, *args = sys.argv[1:]
    request = read(Path(path))
    check(Path(path).resolve().parent == Path.cwd(), "request directory")
    response = serve(Path.cwd(), request, mode, args)
    print(json.dumps(response, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except Exception:
        print("private execution blocked", file=sys.stderr)
        sys.exit(1)
