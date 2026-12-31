"""Check the fixed B0 project per target, then expand merged facts back to each target."""
from collections import Counter, defaultdict
from hashlib import sha256

from evidence import B0, TARGETS, decode, encode, lines, require, same


def inventory_cases():
    for scope in B0["work"]:
        opts = ["--all-targets"] if scope == "all" else ["--target", scope]
        for tool in ("resolver", "checker"):
            args = ["--project", "lite.toml", *opts]
            if tool == "checker":
                args.append("--no-gc")
            for count in (False, True):
                key = scope + "/" + tool + ("/count" if count else "/detail")
                yield key, tool, args + (["--count-only"] if count else []), b"", None, 0


def location(row):
    return row["file"], row["start"], row["end"]


def summary(raw, phase, selected):
    last, = lines(raw)
    for key, value in dict(event="Summary", version=1, phase=phase, status="ok",
                           truncated=False, errors=0).items():
        same(value, last[key], phase + "/" + key)
    if phase == "check":
        same(0, last["blocked"], "blocked")
        same(selected, last["targets"], "count targets")
    return last


def events(raw, count, selected, projection):
    seen = False
    for i, line in enumerate(raw.splitlines(keepends=True)):
        require(line.endswith(b"\n") and b"\r" not in line, "incomplete JSONL")
        require(not seen, "extra event after summary")
        row = decode(line)
        if row["event"] == "Summary":
            same(count, row, "count-only vs detail")
            seen = True
            continue
        ts = row.pop("targets")
        require(ts and ts == sorted(set(ts)) and set(ts) <= set(selected), f"targets at {i}")
        # Keep multiplicity and semantic order within each file (including cleanup).
        key = row["event"], row.get("file", "")
        data = encode(row)
        for target in ts:
            projection[target][key].update(data)
        yield row, tuple(ts)
    require(seen, "missing summary")


def audit_scope(scope, read, root, singles):
    selected = TARGETS if scope == "all" else [scope]
    projection = {t: defaultdict(sha256) for t in selected}
    modules, deferred, decls, edges, dependencies = {}, set(), {}, set(), set()
    names, types = Counter(), Counter()
    for tool, phase in (("resolver", "names"), ("checker", "check")):
        prefix = scope + "/" + tool
        total = summary(read(prefix + "/count"), phase, selected)
        for row, ts in events(read(prefix + "/detail"), total, selected, projection):
            kind = row["event"]
            if phase == "names":
                names[kind] += 1
                if kind == "Module":
                    module = row["module"]
                    require(module not in modules, "duplicate module")
                    if module.startswith("std."):
                        paths = [module]
                    else:
                        paths = sorted(p.relative_to(root).as_posix()
                                       for p in (root / "src" / module.replace(".", "/")).glob("*.lite"))
                    same(paths, row["files"], module + " inputs")
                    modules[module] = dict(files=paths, targets=ts)
                elif kind == "Declaration":
                    decls[location(row)] = row["name"]
                elif kind == "Import":
                    require(row["state"] == "resolved" and set(ts) <= set(modules[row["path"]]["targets"]),
                            "missing input " + row["path"])
                    dependencies.add((row["module"], row["path"]))
                elif kind == "Use" and row["state"] == "deferred":
                    require(row["reason"] == "receiver_type", "unexpected deferred")
                    deferred.add((location(row), row["role"], ts))
            else:
                types[kind] += 1
                if kind == "Binding":
                    key = (location(row), row["role"], ts)
                    require(row["status"] == "known" and key in deferred, f"unpaired binding {key}")
                    deferred.remove(key)
                if kind == "CallEdge" and row["declaration"]:
                    dst = row["declaration"]
                    for t in ts:
                        edges.add((t, row["caller"]["module"], dst["module"], decls[location(dst)]))
                if kind == "Call":
                    require(row["valid"] is True, "invalid call")
        files = [f for m in modules.values() for f in m["files"]]
        same(len(set(files)), total["files"], "files")
        if phase == "names":
            for key, family in (("modules", "Module"), ("scopes", "Scope"), ("uses", "Use"),
                                ("declarations", "Declaration")):
                same(names[family], total[key], key)
            same(len(deferred), total["deferred"], "deferred")
        else:
            same(dict({"Capture": 0, "Diagnostic": 0}, **types), total["counts"], "types")
    require(not deferred, "unresolved use")
    same(names["Declaration"], types["Declaration"], "declaration coverage")
    consumers = sorted(set(selected) & {"lite", "native"})
    same(consumers, modules.get("backend", {}).get("targets", []), "backend consumers")
    for t in consumers:
        calls = [("cmd." + t, "driver", "Run" if t == "native" else "BuildProject")]
        if t == "native":
            calls.append(("driver", "backend", "Generate"))
        else:
            calls.append(("driver", "semantics.check", "Analyze"))
            calls.extend(("driver", "backend", name) for name in ("RequireCheckedTarget", "Lower", "Emit"))
        for edge in calls:
            require((t, *edge) in edges, f"missing caller {t} {edge}")
    for t, groups in projection.items():
        signature = {k: h.hexdigest() for k, h in groups.items()}
        if scope == "all":
            require(signature.keys() == singles[t].keys(), "missing projection " + t)
            for key, value in signature.items():
                same(singles[t][key], value, f"{t} projection {key}")
        else:
            singles[t] = signature
    work = [len(files), len(modules), names["Import"], names["Declaration"], names["Use"],
            types["Binding"], types["Call"], types["Instance"], types["CallEdge"]]
    same(B0["work"][scope], work, scope + " workload")
    if scope == "all":
        same(131, len(dependencies), "B0 direct dependencies")
        sources = list((root / "src").rglob("*.lite"))
        same([213, 1647200], [len(sources), sum(p.stat().st_size for p in sources)], "B0 sources")
        same(sorted(p.relative_to(root).as_posix() for p in sources),
             sorted(f for f in files if f.startswith("src/")), "unreachable B0 file")
    return dict(work=dict(zip(B0["columns"], work)), modules=modules, imports=sorted(dependencies), missing=[],
                errors=0, blocked=0, truncated=False, backend=consumers)
