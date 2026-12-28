"""Independent projections of the checked wire format and authored assertions."""

from bisect import bisect_right
from collections import Counter, defaultdict
import json

from .verify import RANK, loc


def matches(row, expected):
    if type(row) is not type(expected):
        return False
    if isinstance(expected, dict):
        if expected.get("$execution"):
            if row.get("kind") == "address":
                return False
            expected = {k: v for k, v in expected.items() if k != "$execution"}
        if expected.get("event") == "Diagnostic" and "related" in expected:
            if not all(any(matches(p, q) for p in row["related"]) for q in expected["related"]):
                return False
            expected = {k: v for k, v in expected.items() if k != "related"}
        if expected.get("$within"):
            if not (expected["start"] <= row["start"] <= row["end"] <= expected["end"]):
                return False
            expected = {k: v for k, v in expected.items() if k not in ("start", "end", "$within")}
        return all(k in row and matches(row[k], v) for k, v in expected.items())
    if isinstance(expected, list):
        return len(row) == len(expected) and all(map(matches, row, expected))
    return row == expected


def assertions(rows, summary, expected, metadata):
    """Patterns are partial facts, not an ordering of unrelated event families."""
    families = defaultdict(list)
    for r in rows:
        families[r["event"]].append(r)
    families["Summary"].append(summary)
    errors = []
    ordered = metadata.get("ordered", [])
    used = defaultdict(set)
    for i, pattern in enumerate(expected, 1):
        e = pattern["event"]
        pool = families[e]
        hits = [j for j, r in enumerate(pool) if matches(r, pattern)]
        if len(hits) != 1:
            nearby = sorted(pool, key=lambda r: abs(r.get("start", 0) - pattern.get("start", 0)))
            errors.append({"assertion": i, "pattern": pattern, "matches": len(hits), "nearby": nearby[:2]})
        elif hits[0] in used[e] or (e in ordered and hits[0] <= max(used[e], default=-1)):
            errors.append({"assertion": i, "reused_or_out_of_order": pattern})
        else:
            used[e].add(hits[0])
    if metadata.get("cause") and metadata["cause"] != "missing_semicolon":
        if any(r["code"].startswith("E00") for r in families["Diagnostic"]):
            errors.append({"syntax_error_in_semantic_case": metadata["cause"]})
    if metadata.get("intent", {}).get("check") == 1 and not families["Diagnostic"]:
        errors.append({"missing_family": "Diagnostic"})
    for p in metadata.get("absent", []):
        for r in families[p["event"]]:
            if matches(r, p):
                errors.append({"forbidden": p, "actual": r})
                break
    return errors


def enclosing(bodies, row):
    file, a, b = loc(row)
    intervals = bodies[file]
    index = bisect_right(intervals, (a, float("inf")))
    for i in range(index - 1, -1, -1):
        if intervals[i][1] >= b:
            return file, *intervals[i]
    # Implicit operations outside a body still have a file-level order.
    return file, -1, -1


def project(rows, target):
    """Canonical bytes avoid retaining a full second object graph for big projects."""
    buckets = defaultdict(list)
    bodies = defaultdict(list)
    for r in rows:
        if r["event"] == "Body" and target in r["targets"]:
            bodies[r["file"]].append((r["start"], r["end"]))
    for intervals in bodies.values():
        intervals.sort()
    counts = Counter({k: 0 for k in RANK})
    for r in rows:
        if target not in r["targets"]:
            continue
        e = r["event"]
        counts[e] += 1
        # Array order, including GC paths, argument order and related evidence, is observable.
        payload = json.dumps({k: v for k, v in r.items() if k != "targets"}, sort_keys=True,
                             ensure_ascii=False, separators=(",", ":")).encode()
        if e in ("Access", "Cleanup"):
            key = RANK[e], enclosing(bodies, r)
        else:
            key = RANK[e], loc(r), r.get("role", ""), payload
        buckets[key].append(payload)
    return [line for k in sorted(buckets) for line in buckets[k]], dict(counts)


def difference(left, right):
    if left == right:
        return None
    limit = min(len(left), len(right))
    pos = next((i for i in range(limit) if left[i] != right[i]), limit)
    start = max(0, pos - 1)
    a = json.loads(left[pos]) if pos < len(left) else {}
    b = json.loads(right[pos]) if pos < len(right) else {}
    if a.get("event") == b.get("event"):
        fields = [a["event"] + "." + k for k in sorted(a.keys() | b.keys())
                  if k not in a or k not in b or a[k] != b[k]]
    else:
        # Both projections already obey the family order. Only the earlier
        # family has an unmatched row; the other side has reached the next one.
        earlier = min((r["event"] for r in (a, b) if r), key=RANK.get)
        fields = [earlier + ".presence_or_order"]
    return {"index": pos, "first_fields": fields, "window_start": start,
            "left": [json.loads(row) for row in left[start:pos + 2]],
            "right": [json.loads(row) for row in right[start:pos + 2]]}


def summary_difference(left, right):
    # Raw counts are already reconciled with each stream. The permitted target
    # merging may change those and the two derived diagnostic/binding counts.
    fields = ("event", "version", "phase", "targets", "files", "status", "truncated")
    return {key: [left[key], right[key]] for key in fields if left[key] != right[key]}
