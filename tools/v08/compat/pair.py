"""External A59 audit. Collect both stages from their own attested install trees."""
import argparse
from hashlib import sha256
from pathlib import Path
import subprocess
import sys
import time
import re

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "verify"))
import run as old
from evidence import (ROOT, RUNS, TARGETS, archive, criteria, decode, digest, encode, fingerprint,
                      identity, lines, read_archive, require, same)

POLICY = ROOT / "tests/v08/compat/policy.json"
RULES = decode(POLICY.read_bytes())
V = "3c5c4758ccde2836d46132a031ed11daf752cddc91fba149f06b2186b89685ae"
BASE = RUNS / "collect/1798628221563878400/private.zip"


def inputs():
    return {f.relative_to(ROOT).as_posix(): f.read_bytes()
            for f in [POLICY, *HERE.glob("*.py")]}


def save(path, value):
    with path.open("xb") as out:
        out.write(encode(value))


def verify_pair(chain, subject, records, development):
    same(V, fingerprint(criteria()), "original V")
    same(V, RULES["original"], "policy")
    source = (chain / "input.json").read_bytes()
    same(subject, digest(source), "S")
    manifest = decode(source)
    same([2, "0.8.0", TARGETS, "x86_64-pc-windows-msvc"],
         [manifest[k] for k in ("format", "version", "targets", "target")], "manifest")
    require(development or manifest["coreOnly"] is False, "core-only is a rehearsal")
    same("--profile release --optimize speed --debug none --linker lld --no-cache --no-gc "
         "--reproducible --locked --json --json-version 2", " ".join(manifest["flags"]), "flags")
    stages = {}
    for stage, receipt in zip(("C2", "C3"), records, strict=True):
        directory = chain / stage
        raw = (directory / "record.json").read_bytes()
        same(receipt, digest(raw), stage + " receipt")
        record = decode(raw)
        same([2, "0.8.0", stage, "complete", subject, True],
             [record[k] for k in ("format", "version", "stage", "status", "source", "audit")], stage)
        same(TARGETS, sorted(record["targets"]), "target set")
        programs = {t: record["targets"][t]["exe"]["sha256"] for t in TARGETS}
        ctx = identity(stage, programs, subject)
        for t, key in programs.items():
            exe = directory / "install" / (t + ".exe")
            require(exe.resolve().is_relative_to(directory.resolve()), "foreign install")
            same([key, key], [record["install"][exe.name], digest(exe.read_bytes())], exe.name)
        for lock, key in (("child.lock", "childLock"), ("temporary.lock", "lock")):
            same(record[key], digest((directory / lock).read_bytes()), stage + " " + lock)
        entries = [line.split("=", 1) for line in (directory / "child.lock").read_text().splitlines()]
        fields = dict(entries)
        require(len(entries) == len(fields), "duplicate lock field")
        for name in ("lite", "native"):
            same(programs[name], fields[name], "child " + name)
        same(manifest["std"], fields["std"], "std identity")
        std = {}
        for name in manifest["standard"]:
            require(name.isascii() and name.isidentifier(), "module name")
            path = f"std/{name}.lite"
            data = (directory / "source" / path).read_bytes()
            same(manifest["files"][path], digest(data), path)
            same(f"{len(data)}:{digest(data)}", fields[f"std.{name}.lite"], path)
            std["std." + name] = data
        require({"prepare", "embed", "build-all"} <= {a["name"] for a in record["actions"]}, "missing action")
        stages[stage] = (ctx, record, std)
    left, right = stages["C2"][1], stages["C3"][1]
    same(records[0], right["parent"], "parent")
    same(left["childLock"], right["lock"], "parent lock")
    same(stages["C2"][0]["programs"], stages["C3"][0]["programs"], "different executables")
    for name in ("lite", "native"):
        same(stages["C2"][0]["programs"][name], right["builders"][name], "wrong builder")
    require(left["reverse"] != right["reverse"] and {left["jobs"], right["jobs"]} == {1, 2},
            "independent order and jobs")
    for name in ("child.lock", "temporary.lock", *(f"install/{t}.exe" for t in TARGETS)):
        require(not (chain / "C2" / name).samefile(chain / "C3" / name), "reused stage file")
    return stages


def probes(folder, install, ctx, suffix):
    plan = [(t, ["--version"], b"", (t + " 0.8.0\n").encode()) for t in ("lite", "native")]
    for name, items in RULES["tokens"].items():
        src, expected = b"", []
        for kind, value in items:
            if src and (name in ("bit", "wide") or (name == "split" and value == "F")):
                src += b" "
            offset = len(src)
            src += value.encode()
            expected.append(dict(kind=kind, start=offset, end=len(src)))
        expected.append(dict(kind="Eof", start=len(src), end=len(src)))
        plan.append(("lexer", [], src, expected))
    plan.append(("checker", ["bad.lite"], b"", None))
    cases = []
    for i, (tool, args, src, expected) in enumerate(plan):
        cwd = folder / f"probe{i}"
        cwd.mkdir()
        if expected is None:
            (cwd / "bad.lite").write_bytes(b"int Main() { return 1_2a; }\n")
        exe = install / (tool + ".exe")
        same(ctx["programs"][tool], digest(exe.read_bytes()), "probe binary")
        proc = subprocess.run([exe, *args], cwd=cwd, input=src, capture_output=True, timeout=30)
        (cwd / "out").write_bytes(proc.stdout)
        (cwd / "err").write_bytes(proc.stderr)
        (cwd / "stdin").write_bytes(src)
        record = dict(tool=tool, args=args, binary=digest(exe.read_bytes()), exit=proc.returncode,
                      stdout=digest(proc.stdout), stderr=digest(proc.stderr))
        try:
            same(ctx["programs"][tool], record["binary"], "changed binary")
            same([1 if expected is None else 0, b"" == proc.stderr], [proc.returncode, True], "exit/err")
            if expected is None:
                events = list(lines(proc.stdout))
                diag, = [r for r in events if r["event"] == "Diagnostic"]
                same(["Summary", 1, "error", False, "check", 1],
                     [events[-1][k] for k in ("event", "errors", "status", "truncated", "phase", "version")],
                     "invalid suffix")
                same(["bad.lite", 23, 24], [diag[k] for k in ("file", "start", "end")], "suffix span")
                require(diag["reason"] and re.fullmatch(r"E\d{4}", diag["code"]), "suffix cause")
                if suffix:
                    same(suffix, [diag["code"], diag["reason"]], "suffix contract")
                else:
                    record["unconfirmed"] = [diag["code"], diag["reason"]]
            elif isinstance(expected, bytes):
                same(expected.decode(), proc.stdout.decode(), "version")
            else:
                same(expected, list(lines(proc.stdout)), "token boundaries")
        except (ValueError, KeyError, IndexError) as exc:
            record["failure"] = str(exc)
        cases.append(record)
    save(folder / "probes.json", cases)
    return cases


def collect(folder, install, ctx):
    root, payload = old.collect(folder, ctx, install)
    def read(name):
        value = payload[name]
        return value.read_bytes() if isinstance(value, Path) else value
    verdict = old.result(ctx, root, read)
    save(folder / "original.json", verdict)
    payload["result.json"] = encode(verdict)
    key = archive(folder / "original.zip", payload)
    save(folder / "archive.json", dict(sha256=key, identity=ctx))
    return key


def main():
    p = argparse.ArgumentParser()
    p.add_argument("chain", type=Path)
    p.add_argument("--subject", required=True)
    p.add_argument("--records", nargs=2, required=True)
    p.add_argument("--development", action="store_true")
    p.add_argument("--suffix", nargs=2, metavar=("CODE", "REASON"), default=RULES["suffix"],
                   help="assert the approved suffix contract (cannot override it)")
    p.add_argument("--reference", type=Path, default=BASE)
    args = p.parse_args()
    if args.suffix != RULES["suffix"]:
        p.error("suffix does not match the approved contract")
    work = RUNS / "compat" / str(time.time_ns())
    work.mkdir(parents=True)
    print(work, flush=True)
    chain = args.chain.resolve()
    stages = verify_pair(chain, args.subject, args.records, args.development)
    oracle = inputs()
    save(work / "plan.json", dict(subject=args.subject, records=args.records, original=V, suffix=args.suffix,
                                 migration=fingerprint(oracle), development=args.development))
    for name, data in oracle.items():
        (work / Path(name).name).write_bytes(data)
    read_archive(args.reference, RULES["reference"])
    for stage, (ctx, record, std) in stages.items():
        folder = work / stage
        folder.mkdir()
        install = chain / stage / "install"
        probes(folder, install, ctx, args.suffix)
        key = collect(folder, install, ctx)
        print(stage, key, flush=True)
    verify_pair(chain, args.subject, args.records, args.development)
    same(fingerprint(oracle), fingerprint(inputs()), "changed migration criteria")
    sys.modules["pair"] = sys.modules[__name__]
    from audit import report
    return report(work, stages, args.reference)


if __name__ == "__main__":
    sys.exit(main())
