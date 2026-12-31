"""Independent historical audit. Run with python -I -B. Never called by lite."""
import argparse
import os
from pathlib import Path
import platform
import subprocess
import sys
import time
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from evidence import (B0, ROOT, RUNS, TARGETS, archive, check_inputs, criteria, decode,
                      digest, encode, identity, lines, require, restore, same)
from cases import check, plan
from facts import audit_scope


def load_identity(path):
    if path is None:
        return identity("C0", B0["programs"], B0["commit"])
    obj = decode(path.read_bytes())
    return identity(obj["stage"], obj["programs"], obj["subject"])


def originals(work):
    ref = "v0.7.0"
    for kind in ("commit", "tree"):
        actual = subprocess.check_output(["git", "rev-parse", ref + "^{" + kind + "}"], cwd=ROOT)
        same(B0[kind], actual.decode().strip(), kind)
    with (work / "tag.zip").open("xb") as out:
        subprocess.run(["git", "archive", "--format=zip", B0["commit"], "--", *B0["paths"]],
                       cwd=ROOT, stdout=out, check=True)
    with zipfile.ZipFile(work / "tag.zip") as z:
        files = {n: z.read(n) for n in z.namelist() if not n.endswith("/")}
    check_inputs(files)
    root = work / "tag"
    for name, data in files.items():
        p = root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
    return root, files


def snapshot(root):
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def collect(work, context, binaries):
    root, files = originals(work)
    programs = context["programs"]
    paths = {t: (binaries / (t + ".exe")).resolve(strict=True) for t in TARGETS}
    payload = {"input/" + name: data for name, data in files.items()}
    for t, path in paths.items():
        raw = path.read_bytes()
        same(programs[t], digest(raw), "wrong program " + t)
        payload["program/" + t] = raw
    payload.update({"oracle/" + n: data for n, data in criteria().items()})
    batch = list(plan(root))
    payload["expected.json"] = encode([t.plan(programs) for t in batch])
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "COMSPEC") if k in os.environ}
    env.update(TEMP=str(work), TMP=str(work))
    payload["executor.json"] = encode(dict(python=sys.version, os=platform.platform(),
                                           env=sorted(env), timeout_s=180, jobs=1))
    log = work / "events.jsonl"
    with log.open("xb", buffering=0) as stream:
        stream.write(encode(dict(event="start", **context)))
        for i, test in enumerate(batch):
            prefix = f"raw/{i}/"
            folder = root / "selfhost" if test.key.split("/")[0] in B0["work"] else root
            if test.source is not None:
                folder = work / "client" / str(i)
                folder.mkdir(parents=True)
                (folder / "main.lite").write_bytes(test.source)
            exe = paths[test.tool]
            begin = test.plan(programs)
            del begin["exit"]
            begin["binary"] = digest(exe.read_bytes())
            same(programs[test.tool], begin["binary"], "binary replaced")
            stream.write(encode(dict(event="launch", id=i, **begin)))
            out, err = work / f"{i}.out", work / f"{i}.err"
            with out.open("xb") as stdout, err.open("xb") as stderr:
                try:
                    rc = subprocess.run([exe, *test.args], cwd=folder, input=test.stdin, env=env,
                                        stdout=stdout, stderr=stderr, timeout=180).returncode
                except subprocess.TimeoutExpired:
                    rc = "timeout"
            payload[prefix + "stdout"] = out
            payload[prefix + "stderr"] = err
            clean = (test.source is None or snapshot(folder) == {"main.lite": test.source})
            stream.write(encode(dict(event="finish", id=i, exit=rc, clean=clean,
                                     binary=digest(exe.read_bytes()), stdout=digest(out.read_bytes()),
                                     stderr=digest(err.read_bytes()))))
        stream.write(encode(dict(event="end", count=len(batch), inputs_unchanged=snapshot(root) == files)))
    payload["events.jsonl"] = log.read_bytes()
    return root, payload


def judge(context, root, events, expected, read):
    trials = list(plan(root))
    programs = context["programs"]
    same([t.plan(programs) for t in trials], decode(expected), "changed plan")
    rows = list(lines(events))
    same(dict(event="start", **context), rows[0], "run identity")
    same(2 * len(trials) + 2, len(rows), "event count")
    same(dict(event="end", count=len(trials), inputs_unchanged=True), rows[-1], "terminal")
    index = {}
    for i, t in enumerate(trials):
        require(t.key not in index, "duplicate case")
        index[t.key] = i
        start, finish = rows[1 + i*2:3 + i*2]
        launch = t.plan(programs)
        del launch["exit"]
        same(dict(event="launch", id=i, **launch), start, t.key + " launch")
        stdout, stderr = read(i, "stdout"), read(i, "stderr")
        same(dict(event="finish", id=i, exit=t.exit, clean=True, binary=programs[t.tool],
                  stdout=digest(stdout), stderr=digest(t.stderr)), finish, t.key + " finish")
        require(stderr == t.stderr, t.key + " unexpected stderr")
        try:
            check(t, stdout, root, context["stage"] == "C0")
        except Exception as exc:
            raise ValueError(t.key + ": " + str(exc)) from exc
    singles = {}
    return {scope: audit_scope(scope, lambda key: read(index[key], "stdout"), root / "selfhost", singles)
            for scope in B0["work"]}


def result(context, root, read):
    try:
        scopes = judge(context, root, read("events.jsonl"), read("expected.json"),
                       lambda i, name: read(f"raw/{i}/{name}"))
    except (ValueError, TypeError, KeyError, IndexError, UnicodeError) as exc:
        return dict(status="failed", first_difference=f"{type(exc).__name__}: {exc}")
    return dict(status="passed", first_difference=None, inventory=scopes)


def replay(work, path, key, context):
    root = work / "restored"
    restore(path, key, root)
    with zipfile.ZipFile(path) as z:
        for name, data in criteria().items():
            same(digest(data), digest(z.read("oracle/" + name)), "wrong oracle " + name)
        for tool, value in context["programs"].items():
            same(value, digest(z.read("program/" + tool)), "wrong executable " + tool)
        actual = result(context, root, z.read)
        same(decode(z.read("result.json")), actual, "verdict mismatch")
        return actual


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["collect", "replay", "controls"])
    parser.add_argument("--bin", type=Path, default=ROOT / "target/v08/BOOT/recover/01/C0")
    parser.add_argument("--identity", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--sha256")
    args = parser.parse_args()
    work = RUNS / args.mode / str(time.time_ns())
    work.mkdir(parents=True)
    print(work, flush=True)
    context = load_identity(args.identity)
    (work / "context.json").write_bytes(encode(context))
    if args.mode == "collect":
        root, payload = collect(work, context, args.bin)
        def read(name):
            value = payload[name]
            return value.read_bytes() if isinstance(value, Path) else value
        verdict = result(context, root, read)
        payload["result.json"] = encode(verdict)
        path = work / "private.zip"
        key = archive(path, payload)
        (work / "sha256.txt").write_text(key + "\n", encoding="ascii")
        print("archive", key, flush=True)
    else:
        if not args.archive or not args.sha256:
            parser.error("--archive and separately approved --sha256 required")
        verdict = replay(work, args.archive, args.sha256, context)
        if args.mode == "controls":
            from controls import controls
            require(verdict["status"] == "passed", "controls need a passing reference")
            controls(work, args.archive, context, result, replay)
    (work / "result.json").write_bytes(encode(verdict))
    print(verdict["status"], verdict["first_difference"])
    return int(verdict["status"] != "passed")


if __name__ == "__main__":
    sys.exit(main())
