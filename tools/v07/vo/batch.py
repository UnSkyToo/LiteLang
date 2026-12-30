"""Only the new CLI receives batch requests. Reconstruct all facts across page boundaries."""
from run import V2, load, need, same
from cases import BAD, BORROW, DEF, MAIN, RENAME, WHY
import json

THREE = [
    dict(id="def", kind="definition", offset=603),
    dict(id="call", kind="type", span=[596, 648], why=True),
    dict(id="borrow", kind="ownership", offset=615),
]
CMD = "query --batch questions.json --json --json-version 2 --max-bytes "


def request(r, questions, **changes):
    doc = dict(version=2, entry=MAIN, questions=questions)
    doc.update(changes)
    r.write("questions.json", json.dumps(doc))


def singles(r, semantic):
    result = {}
    for q, cmd in zip(THREE, (DEF, WHY, BORROW)):
        d = r.call(cmd + " --json" + V2 + " --max-bytes 65536")
        same(False, d["page"]["truncated"])
        semantic(cmd, d["result"])
        result[q["id"]] = d
    return result


def full(r, questions, expected, rc=0):
    request(r, questions)
    d = r.call(CMD + "65536", rc)
    same(False, d["page"]["truncated"])
    same(2, d["version"])
    same("query", d["command"])
    same([q["id"] for q in questions], [q["id"] for q in d["results"]])
    same(1, d["work"]["analyses"])
    same(1, d["work"]["reads"])
    same(1, d["work"]["parses"])
    need(d["work"]["body_checks"] > 0, "no real body checks")
    for row in d["results"]:
        if row["id"] == "gap":
            same("missing", row["resolution"])
            need(row["reliability"] != "known", "false reliability")
            continue
        single = expected[row["id"]]
        same("known", row["reliability"])
        for field in ("snapshot", "targets", "coverage", "diagnostics"):
            same(single[field], d[field], field)
        for field in ("selection", "resolution", "result"):
            same(single[field], row[field], row["id"]+"."+field)
    return d


def answers(r, semantic):
    r.write(MAIN, r.batch)
    expected = singles(r, semantic)
    base = full(r, THREE, expected)
    for questions, code in [(THREE[::-1], 0), ([THREE[0], dict(id="gap", kind="definition", offset=9), *THREE[1:]], 1),
                            (THREE[:1], 0), (THREE, 0)]:
        same(base["work"], full(r, questions, expected, code)["work"], "analysis reuse")


def pages(r, semantic):
    r.write(MAIN, r.batch)
    base = full(r, THREE, singles(r, semantic))
    cursor = ""
    seen = set()
    offset = 0
    results = {q["id"]: {} for q in THREE}
    counts = {key: 0 for key in results}
    while True:
        d = r.call(CMD + "4096" + cursor)
        for field in ("snapshot", "coverage", "work", "diagnostics", "targets"):
            same(base[field], d[field], field)
        p = d["page"]
        same(offset, p["start"])
        same(base["page"]["total"], p["total"])
        same(list(results), [q["id"] for q in d["results"]])
        n = 0
        for row, ref in zip(d["results"], base["results"]):
            key = row["id"]
            dest = results[key]
            for field in ("kind", "resolution", "selection", "reliability"):
                same(ref[field], row[field])
            same(counts[key], row["page"]["start"])
            part = 0
            for name, value in row["result"].items():
                if isinstance(value, list) and ref["result"][name]:
                    dest.setdefault(name, []).extend(value)
                    part += len(value)
                else:
                    need(name not in dest, f"duplicate {key}.{name}")
                    dest[name] = value
                    part += 1
            same(part, row["page"]["returned"])
            counts[key] += part
            n += part
        same(n, p["returned"])
        offset += n
        need(n and offset <= p["total"], "invalid page progress")
        if not p["truncated"]:
            same(p["total"], offset)
            need(not p.get("next_cursor"), "cursor after end")
            break
        token = p["next_cursor"]
        need(token and token not in seen, "repeated or missing cursor")
        cursor = " --cursor " + token
        seen.add(token)
    need(seen, "4096 should require continuation")
    for row in base["results"]:
        same(row["result"], results[row["id"]])
    for change in ("opts", "request", "source"):
        request(r, THREE[::-1] if change == "request" else THREE)
        if change == "source":
            r.write(MAIN, r.batch.replace(b">=", b" >"))
        d = r.call(CMD + "4096" + cursor + (" --no-gc" if change == "opts" else ""), 2)
        same("invalid_cursor", d["diagnostics"][0]["reason"])


def invalid(r, questions, changes):
    r.write(MAIN, r.batch)
    request(r, questions, **changes)
    r.call(CMD+"4096", 2)


def stale(r):
    r.write(MAIN, r.batch)
    token = load(r.old / "local/001.stdout")["plan_id"]
    r.call(RENAME + " --apply --plan-id " + token, 2)
    ref = load(r.old / "bad-check-2/001.stdout")["diagnostics"][0]["diagnostic_ref"]
    r.write(MAIN, BAD)
    d = r.call("explain main.lite --diagnostic " + ref + " --json", 2)
    same("stale_reference", d["diagnostics"][0]["reason"])


def batch(r, semantic):
    r.case("old-credentials", stale)
    r.case("batch-answers", lambda r: answers(r, semantic))
    r.case("batch-pages", lambda r: pages(r, semantic))
    for i, (qs, changes) in enumerate(((THREE+THREE[:1], {}), (THREE, dict(version=1)),
                                        (THREE, dict(entry="../main.lite")), (THREE, dict(apply=True)),
                                        ([dict(id="write", kind="rename", offset=518)], {}))):
        r.case("batch-invalid-"+str(i), lambda r: invalid(r, qs, changes))
