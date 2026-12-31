"""A separate verdict for a newly collected pair. Never overwrite the original verdict."""
import zipfile

import cases
from evidence import B0, decode, digest, encode, lines, read_archive, require, same
from pair import RULES, save
from projection import compare


def token_rows(items):
    return [dict(kind=k, start=a, end=b) for k, a, b in items]


def decide(test, rc, data, root, std, suffix):
    if test.key == "lex/not-syntax":
        require(suffix, "suffix contract not independently approved")
        same(RULES["suffix"], suffix, "invalid suffix contract")
        same(1, rc, "suffix exit")
        same([dict(kind="Error", code=suffix[0], start=3, end=4)], list(lines(data)), "invalid suffix")
        return "invalid suffix at a"
    if test.key in RULES["changes"]:
        same(0, rc, "new lexical exit")
        actual = list(lines(data))
        expected = token_rows(RULES["changes"][test.key])
        same(expected, actual, "lexical migration")
        return "lexical migration"
    same(test.exit, rc, "exit")
    if test.key.startswith("embedded/"):
        obj, = lines(data)
        module = test.args[1]
        same("0.8.0", obj["stdlib_version"], "stdlib version")
        for fn in obj["functions"]:
            pos = fn["definition"]
            same(module, pos["file"], "module")
            same(fn["name"], std[module][pos["start"]:pos["end"]].decode(), "stdlib position")
        if module == "std.io":
            legacy = {"ReadStdinUtf8", "Write", "WriteLine", "FlushStdout", "WriteErrorLine"}
            keep = [f for f in obj["functions"] if f["name"] in legacy]
            cases.embedded(module, dict(obj, functions=keep), False)
            return {"version": "0.8.0", "added": [f["name"] for f in obj["functions"] if f["name"] not in legacy]}
        cases.embedded(module, obj, False)
        return "stdlib version"
    cases.check(test, data, root, False)
    return None


def stage_report(folder, ctx, std, ref, suffix):
    root = folder / "tag"
    probes = decode((folder / "probes.json").read_bytes())
    errors = [{"probe": i, "reason": p["failure"]} for i, p in enumerate(probes) if "failure" in p]
    warnings, changes, facts, blocked = [], [], {}, []
    if not suffix:
        blocked.append(dict(key="suffix", observed=probes[-1].get("unconfirmed"),
                            reason="independently approved code and reason missing"))
    summary = decode((folder / "archive.json").read_bytes())
    same(ctx, summary["identity"], "stage identity")
    path = folder / "original.zip"
    read_archive(path, summary["sha256"])
    with zipfile.ZipFile(path) as z:
        original = decode(z.read("result.json"))
        same(decode((folder / "original.json").read_bytes()), original, "original verdict")
        rows = list(lines(z.read("events.jsonl")))
        tests = list(cases.plan(root))
        same(RULES["cases"], len(tests), "denominator")
        same(2 * len(tests) + 2, len(rows), "event count")
        same(dict(event="start", **ctx), rows[0], "context")
        same(dict(event="end", count=len(tests), inputs_unchanged=True), rows[-1], "terminal")
        plans = [t.plan(ctx["programs"]) for t in tests]
        same(plans, decode(z.read("expected.json")), "plan")
        ids = {t.key: i for i, t in enumerate(tests)}
        original_ids = {r["key"]: r["id"] for r in lines(ref.read("events.jsonl")) if r["event"] == "launch"}
        same(ids, original_ids, "reference plan")
        def actual(key):
            return z.read(f"raw/{ids[key]}/stdout")
        def legacy(key):
            return ref.read(f"raw/{ids[key]}/stdout")
        for i, t in enumerate(tests):
            start, end = rows[1+2*i:3+2*i]
            launch = plans[i].copy()
            del launch["exit"]
            same(dict(event="launch", id=i, **launch), start, t.key + " launch")
            out = actual(t.key)
            same(dict(event="finish", id=i, clean=True, binary=ctx["programs"][t.tool],
                      exit=end["exit"], stdout=digest(out), stderr=digest(t.stderr)), end, t.key + " finish")
            require(z.read(f"raw/{i}/stderr") == t.stderr, "unexpected stderr")
            try:
                same(t.exit, end["exit"], "old exit")
                cases.check(t, out, root, True)
            except Exception as exc:
                warnings.append(dict(key=t.key, reason=str(exc)))
            if t.key == "lex/not-syntax" and not suffix and end["exit"] == 1:
                blocked.append(dict(key=t.key, observed=out[:256].decode(errors="replace")))
                continue
            try:
                reason = decide(t, end["exit"], out, root, std, suffix)
                if reason:
                    changes.append(dict(key=t.key, reason=reason))
            except Exception as exc:
                errors.append(dict(key=t.key, reason=str(exc), stdout=out[:512].decode(errors="replace")))
        oldstd = {"std." + name[10:-5]: ref.read(name) for name in ref.namelist()
                  if name.startswith("input/std/") and name.endswith(".lite")}
        singles = {}
        for scope in B0["work"]:
            try:
                facts[scope], drift = compare(scope, actual, legacy, std, oldstd, singles)
                errors.extend(dict(scope=scope, reason=d) for d in drift)
                for tool, stat in facts[scope].items():
                    if stat["actual"] != stat["legacy"]:
                        warnings.append(dict(scope=scope, tool=tool, reason="workload changed"))
            except Exception as exc:
                errors.append(dict(scope=scope, reason=repr(exc)))
    return dict(stage=ctx["stage"], original=original, old_warnings=warnings, migrations=changes,
                incompatible=errors, blocked=blocked, facts=facts,
                status="failed" if errors else "blocked" if blocked else "passed",
                archive=summary["sha256"], probes=probes)


def report(work, stages, reference):
    result = decode((work / "plan.json").read_bytes())
    result["stages"] = {}
    with zipfile.ZipFile(reference) as ref:
        for stage, (ctx, _, std) in stages.items():
            r = stage_report(work / stage, ctx, std, ref, result["suffix"])
            save(work / stage / "compat.json", r)
            print(stage, r["status"], len(r["old_warnings"]), len(r["incompatible"]), flush=True)
            result["stages"][stage] = r
    a, b = result["stages"].values()
    result["status"] = "passed" if a["status"] == b["status"] == "passed" and (
        a["facts"], a["probes"]) == (b["facts"], b["probes"]) else "failed"
    save(work / "result.json", result)
    return int(result["status"] != "passed")
