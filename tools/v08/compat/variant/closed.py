"""A60 custodian interface. Do not run inside a developer or AI evaluation tree."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import time
import secrets

EXECUTOR = "61c37353a1f1841b5f8f33499ca0278c2179f20f7597e57c3c1d46fa95afb107"
SEALED = "8f21d0a7af409136e3b4a49cebb30cb580ee684b7d0d1c7f2c6e7e86d8a3083d"
PROVIDER = Path(__file__).resolve().with_name("provider.py")


def check(value, label):
    if not value:
        raise ValueError(label)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def pinned(path, key):
    check(path.is_file() and sha(path) == key, "unapproved input")
    return path


def unique(items):
    check(len(items) == len(dict(items)), "duplicate field")
    return dict(items)


def read(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def save(path, obj):
    with path.open("x", encoding="utf-8", newline="\n") as stream:
        json.dump(obj, stream, sort_keys=True)
        stream.write("\n")


def inside(root, name):
    check(not Path(name).is_absolute() and ".." not in Path(name).parts, "invalid member")
    path = (root / name).resolve()
    check(path.is_relative_to(root.resolve()), "foreign path")
    return path


def verify_plan(args):
    plan = read(pinned(args.plan, args.approved))
    for key in ("source", "criteria", "lock", "provider", "kit_manifest"):
        check(Path(plan[key]["path"]).is_absolute(), "absolute path required")
        pinned(Path(plan[key]["path"]), plan[key]["sha256"])
    check(plan["mode"] in ("prepare", "verify"), "mode")
    check(plan["executor"] == EXECUTOR and plan["sealed"] == SEALED,
          "wrong custody identity")
    # The isolated provider authenticates the sealed executor and its inputs.
    # The orchestrator never opens the hidden case, source edit, or judge.
    check(Path(plan["provider"]["path"]).resolve() == PROVIDER, "unexpected provider")
    for field in ("executor", "sealed"):
        check(Path(plan["custody"][field]).is_absolute(), "absolute custody paths required")
    kit = Path(plan["kit"])
    check(kit.is_absolute(), "absolute kit required")
    kit_files = read(Path(plan["kit_manifest"]["path"]))
    check({"bin/opt.exe", "bin/llc.exe", "bin/lld-link.exe"} <= set(kit_files), "missing kit")
    for name, key in kit_files.items():
        pinned(inside(kit, name), key)
    return plan


def call(plan, directory, label, mode, *argv):
    provider = pinned(Path(plan["provider"]["path"]), plan["provider"]["sha256"])
    nonce = secrets.token_hex(16)
    request = dict(nonce=nonce, label=label, mode=mode, source=plan["source"]["sha256"],
                   sealed=plan["sealed"], executor=plan["executor"], criteria=plan["criteria"]["sha256"],
                   kit=plan["kit_manifest"]["sha256"], lock=plan["lock"]["sha256"],
                   binary=argv[1] if mode != "prepare" else None)
    request["custody"] = plan["custody"]
    request["paths"] = {k: plan[k]["path"] for k in ("source", "criteria", "lock", "kit_manifest")}
    request["paths"]["kit"] = plan["kit"]
    request["subject"] = plan["source"]["sha256"] if mode == "prepare" else plan["runs"][label.split("-")[0]]["subject"]
    req = directory / (label + ".request.json")
    save(req, request)
    with (directory / (label + ".out")).open("xb") as out, (directory / (label + ".err")).open("xb") as err:
        result = subprocess.run([sys.executable, "-I", "-B", provider, req, mode, *argv],
                                cwd=directory, stdin=subprocess.DEVNULL,
                                stdout=out, stderr=err, timeout=600)
    save(directory / (label + ".json"), dict(exit=result.returncode, mode=mode,
                                             stdout=sha(directory / (label + ".out")),
                                             stderr=sha(directory / (label + ".err"))))
    check(result.returncode == 0 and not (directory / (label + ".err")).stat().st_size,
          "private execution failed")
    reply = read(directory / (label + ".out"))
    check(reply["request"] == request and reply["cleanup"] is True and
          reply["status"] == ("prepared" if mode == "prepare" else "passed"),
          "wrong private receipt")
    proof = read(pinned(inside(directory, reply["evidence"]), reply["sha256"]))
    check(proof["request"] == request and proof["files"], "wrong evidence")
    for name, key in proof["files"].items():
        pinned(inside(directory, name), key)
    return proof


def receipts(plan):
    values = {}
    source = plan["source"]["sha256"]
    baseline = read(Path(plan["source"]["path"]))["files"]
    seen = []
    for stage in ("base", "changed", "restored"):
        entry = plan["runs"][stage]
        receipt = read(pinned(Path(entry["path"]), entry["sha256"]))
        check(receipt["audit"] is True and receipt["status"] == "complete" and
              receipt["source"] == entry["subject"] and receipt["lock"] == plan["lock"]["sha256"],
              "unverified rebuild")
        check((stage == "changed") == (receipt["source"] != source), "wrong source generation")
        manifest = read(pinned(Path(entry["manifest"]), entry["subject"]))
        check(set(manifest["files"]) == set(baseline), "missing source")
        changed = [n for n in baseline if baseline[n] != manifest["files"][n]]
        if stage == "changed":
            check(len(changed) == 1 and changed[0].startswith("selfhost/src/") and
                  changed[0].endswith(".lite"), "not a single compiler mutation")
            check({k: v for k, v in manifest.items() if k != "files"} ==
                  {k: v for k, v in read(Path(plan["source"]["path"])).items() if k != "files"},
                  "unrelated manifest changes")
            prepared = plan["prepared"]
            proof_path = pinned(Path(prepared["path"]), prepared["sha256"])
            proof = read(proof_path)
            req = proof["request"]
            check(req["mode"] == "prepare" and req["source"] == source and
                  req["criteria"] == plan["criteria"]["sha256"] and req["kit"] == plan["kit_manifest"]["sha256"]
                  and req["lock"] == plan["lock"]["sha256"] and req["executor"] == plan["executor"]
                  and req["sealed"] == plan["sealed"], "unrelated preparation")
            check(proof["files"] and proof_path.parent.name == req["nonce"], "missing preparation evidence")
            for path, key in proof["files"].items():
                pinned(inside(proof_path.parent.parent, path), key)
            check(proof["change"] == {changed[0]: manifest["files"][changed[0]]}, "wrong variant")
        else:
            check(not changed, "source mismatch")
        values[stage] = {}
        for tool in ("lite", "native"):
            item = receipt["targets"][tool]["exe"]
            name = tool + ".exe"
            path = pinned(inside(Path(entry["install"]), name), item["sha256"])
            check(receipt["install"][name] == item["sha256"], "installation mismatch")
            check(not any(path.samefile(previous) for previous in seen), "reused executable")
            seen.append(path)
            values[stage][tool] = (path, item["sha256"])
            if stage != "base":
                check((stage == "changed") == (item["sha256"] != values["base"][tool][1]),
                      "mutation absent or not restored")
    return values


def main():
    p = argparse.ArgumentParser()
    p.add_argument("plan", type=Path)
    p.add_argument("approved")
    p.add_argument("work", type=Path)
    args = p.parse_args()
    plan = verify_plan(args)
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    check(not any(work.iterdir()), "directory not empty")
    save(work / "started.json", dict(plan=args.approved, started=time.time_ns()))
    if plan["mode"] == "prepare":
        root = Path(plan["copy"]).resolve()
        sources = read(Path(plan["source"]["path"]))["files"]
        for name, key in sources.items():
            pinned(inside(root, name), key)
        proof = call(plan, work, "prepare", "prepare", root)
        check(len(proof["change"]) == 1, "missing prepared change")
        for name, key in sources.items():
            pinned(inside(root, name), key)
        state = "prepared"
    else:
        runs = receipts(plan)
        for stage in ("base", "changed", "restored"):
            for tool in ("lite", "native"):
                path, key = runs[stage][tool]
                call(plan, work, stage + "-" + tool, "changed" if stage == "changed" else "base",
                     pinned(path, key), key, plan["kit"])
                pinned(path, key)
        check(receipts(plan) == runs, "replaced rebuild")
        state = "verified"
    check(verify_plan(args) == plan, "changed inputs")
    save(work / "terminal.json", dict(plan=args.approved, state=state))
    print(state)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        print("blocked: inspect private evidence", file=sys.stderr)
        sys.exit(1)
