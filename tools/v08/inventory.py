"""Recount the candidate from real resolver/checker streams. No historical count substitutes."""
import argparse
from collections import Counter, defaultdict
import gzip
from hashlib import sha256
from pathlib import Path
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "verify"))
from evidence import decode, digest, encode, require, same
from facts import events, location, summary


def save(path, raw):
    with path.open("xb") as f:
        f.write(raw)


def run(output, kit, exe, project, selection, identity):
    args = [str(kit / (exe + ".exe")), "--project", "lite.toml", *selection]
    if exe == "checker":
        args.append("--no-gc")
    results = {}
    for mode in ("count", "detail"):
        cmd = args + (["--count-only"] if mode == "count" else [])
        start = time.monotonic_ns()
        proc = subprocess.run(cmd, cwd=project, stdin=subprocess.DEVNULL, capture_output=True, timeout=240)
        elapsed = time.monotonic_ns() - start
        base = output / (exe + "-" + mode)
        save(base.with_suffix(".stdout.gz"), gzip.compress(proc.stdout, compresslevel=1, mtime=0))
        save(base.with_suffix(".stderr"), proc.stderr)
        save(base.with_suffix(".json"), encode(dict(argv=cmd, cwd=str(project), exe=identity,
                                                   elapsed_ns=elapsed, exit=proc.returncode,
                                                   stdout=digest(proc.stdout), stderr=digest(proc.stderr))))
        require(proc.returncode == 0 and not proc.stderr, f"{exe} {mode} failed ({proc.returncode})")
        results[mode] = proc.stdout
    return results


def collect(project, kit, pins, selected, all_targets, projections, folder):
    folder.mkdir()
    sources, modules, definitions = {}, {}, {}
    deferred = set()
    imports, calls = set(), set()
    counters = {}
    view = {t: defaultdict(sha256) for t in selected}
    opts = ["--all-targets"] if all_targets else ["--target", selected[0]]
    for exe, phase in (("resolver", "names"), ("checker", "check")):
        raw = run(folder, kit, exe, project, opts, pins[exe])
        total = summary(raw["count"], phase, selected)
        count = Counter()
        for row, ts in events(raw["detail"], total, selected, view):
            kind = row["event"]
            count[kind] += 1
            if phase == "names":
                if kind == "Module":
                    mod = row["module"]
                    require(mod not in modules, "duplicate module " + mod)
                    files = [mod] if mod.startswith("std.") else sorted(
                        p.relative_to(project).as_posix() for p in (project / "src" / mod.replace(".", "/")).glob("*.lite"))
                    same(files, row["files"], mod)
                    for path in files:
                        require(path not in sources, "duplicate source " + path)
                        sources[path] = ts
                    modules[mod] = ts
                elif kind == "Import":
                    require(row["state"] == "resolved" and set(ts) <= set(modules[row["path"]]), "missing import")
                    imports.add((row["module"], row["path"]))
                elif kind == "Declaration":
                    definitions[location(row)] = row["name"]
                elif kind == "Use" and row["state"] == "deferred":
                    require(row["reason"] == "receiver_type", "unexpected deferred cause")
                    deferred.add((location(row), row["role"], ts))
            elif kind == "Binding":
                key = location(row), row["role"], ts
                require(row["status"] == "known" and key in deferred, f"unpaired binding {key}")
                deferred.remove(key)
            elif kind == "CallEdge" and row["declaration"]:
                dst = row["declaration"]
                for target in ts:
                    calls.add((target, row["caller"]["module"], dst["module"], definitions[location(dst)]))
            elif kind == "Call":
                require(row["valid"] is True, "invalid call")
        same(len(sources), total["files"], "input count")
        if phase == "names":
            for key, family in (("modules", "Module"), ("scopes", "Scope"), ("declarations", "Declaration"), ("uses", "Use")):
                same(count[family], total[key], family)
            same(len(deferred), total["deferred"], "deferred")
        else:
            same({k: v for k, v in total["counts"].items() if v}, dict(count), "checker totals")
        counters[phase] = dict(count)
    require(not deferred, "missing binding")
    same(counters["names"]["Declaration"], counters["check"]["Declaration"], "declarations")
    same(sorted({"lite", "native"} & set(selected)), list(modules.get("backend", [])), "backend consumers")
    for target in selected:
        if target == "lite":
            for edge in [("cmd.lite", "driver", "BuildProject"), ("driver", "semantics.check", "Analyze"),
                         ("driver", "backend", "Lower"), ("driver", "backend", "Emit")]:
                require((target, *edge) in calls, f"missing call {edge}")
        if target == "native":
            require((target, "driver", "backend", "Generate") in calls, "native does not use backend.Generate")
        for key, value in view[target].items():
            if all_targets:
                same(projections[target][key], value.hexdigest(), f"{target} {key}")
        if not all_targets:
            projections[target] = {k: h.hexdigest() for k, h in view[target].items()}
        else:
            require(view[target].keys() == projections[target].keys(), f"projection incomplete for {target}")
    if all_targets:
        expected = sorted(p.relative_to(project).as_posix() for p in (project / "src").rglob("*.lite"))
        same(expected, sorted(s for s in sources if s.startswith("src/")), "unreachable sources")
    record = dict(sources=sources, modules=modules, imports=sorted(imports), counts=counters,
                  calls=sorted(calls), missing=[], errors=0, blocked=0, truncated=False)
    save(folder / "facts.json", encode(record))
    return dict(files=len(sources), local=sum(f.startswith("src/") for f in sources), modules=len(modules),
                dependencies=len(imports), counts=counters, facts=digest(encode(record)))


def verify(stage, expected, output):
    raw = (stage / "record.json").read_bytes()
    same(expected, digest(raw), "stage approval")
    receipt = decode(raw)
    require(receipt["audit"] is True and receipt["status"] == "complete", "incomplete stage")
    source = (stage.parent / "input.json").read_bytes()
    same(receipt["source"], digest(source), "different source")
    spec = decode(source)
    kit = stage / "install"
    pins = {exe: receipt["install"][exe + ".exe"] for exe in ("checker", "resolver")}
    results = {}
    for kind, homes, goals in (("selfhost", "source/selfhost", "targets"), ("sdk", "clients/sdk", "downstream")):
        project = stage / homes
        paths = {key[len(kind) + 1:]: val for key, val in spec["files"].items()
                 if key.startswith(kind + "/src/") or key == kind + "/lite.toml"}
        if kind == "selfhost":
            paths["src/semantics/builtin/sources.lite"] = spec["generated"]
        same(sorted(k for k in paths if k.endswith(".lite")),
             sorted(p.relative_to(project).as_posix() for p in (project / "src").rglob("*.lite")), "source inventory")
        for key, sha in paths.items():
            same(sha, digest((project / key).read_bytes()), "wrong input " + key)
        targets = spec[goals]
        same(["checker", "lexer", "lite", "native", "parser", "resolver"] if kind == "selfhost"
             else ["bench", "codec", "runner"], targets, "targets")
        projections = {}
        for name in targets + ["all"]:
            for exe, sha in pins.items():
                same(sha, digest((kit / (exe + ".exe")).read_bytes()), "wrong " + exe)
            key = kind + "-" + name
            row = collect(project, kit, pins, targets if name == "all" else [name],
                          name == "all", projections, output / key)
            results[key] = row
            print(key, row["local"], row["files"], row["counts"]["check"].get("CallEdge", 0), flush=True)
    return dict(stage=receipt["stage"], source=receipt["source"], receipt=expected, results=results)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("stage", type=Path)
    cli.add_argument("expected")
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    args.output.mkdir(parents=True)
    try:
        result = verify(args.stage.resolve(), args.expected, args.output)
        save(args.output / "result.json", encode(result))
    except Exception as error:
        save(args.output / "first-difference.json", encode({"stage": args.expected, "reason": str(error)}))
        raise
