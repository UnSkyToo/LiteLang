"""External M6 audit only. No participant code is loaded or executed here."""

from collections import Counter
from functools import wraps
from hashlib import sha256
import json
import re


class Rejected(ValueError):
    """Only public reason codes may cross the private archive boundary."""


def require(ok, reason):
    if not ok:
        raise Rejected(reason)


def checked(function):
    """Fail closed at an external document boundary without exposing input values."""
    @wraps(function)
    def guard(*args, **kwargs):
        try:
            return function(*args, **kwargs)
        except Rejected:
            raise
        except OSError:
            raise Rejected("unavailable") from None
        except (LookupError, TypeError, ValueError, AttributeError, RecursionError,
                OverflowError, StopIteration):
            raise Rejected("schema") from None
    return guard


def parse(data):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            require(key not in result, "duplicate-key")
            result[key] = value
        return result

    try:
        value = json.loads(data.decode("utf-8"), object_pairs_hook=unique,
                           parse_constant=lambda _: require(False, "non-finite"))
        encode(value)
        return value
    except (ValueError, TypeError, RecursionError) as exc:
        if isinstance(exc, Rejected):
            raise
        raise Rejected("invalid-json") from None


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False,
                      separators=(",", ":")).encode("utf-8")


def digest(data):
    return sha256(data).hexdigest()


def identity(value):
    return digest(encode(value))


def pin(value):
    require(isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value), "identity")
    return value


def fields(obj, keys, reason="schema"):
    require(type(obj) is dict and set(obj) == set(keys.split()), reason)


def natural(value):
    require(type(value) is int and value >= 0, "counter")
    return value


def name(value):
    require(isinstance(value, str) and bool(value.strip()), "name")
    return value


def path(value):
    # This is a logical path reported by a trusted host after handle resolution.
    for segment in name(value).split("/"):
        require(re.fullmatch("[A-Za-z0-9_.-]+", segment) and not segment.endswith(".")
                and not re.match(r"^(con|nul|prn|aux|com\d|lpt\d)(\.|$)", segment, re.I),
                "path")
    return value


def limit(family):
    kib, edits, minutes = ((64, 5, 30) if family <= 5 else
                           (256, 6, 90) if family <= 9 else
                           (512, 6, 120) if family <= 11 else (1024, 8, 240))
    return kib * 1024, edits, minutes * 60 * 1_000_000_000


SLOTS = tuple(f"{i:02}{letter}" for i in range(1, 13) for letter in "ab")
CHECKS = ("scope", "behavior", "tests", "delivery", "evidence")
CAUSES = ("environment", "permission", "question", "model", "tool", "budget")
ISOLATION = ("clean", "offline", "noHistory", "noMemory", "noPeers", "noSecrets",
             "noJudge", "noExternalWrites", "toolAllowlist", "completeTrace")


def blob(fetch, key, *, text=False):
    data = fetch(pin(key))
    require(type(data) is bytes and digest(data) == key, "blob")
    if text:
        try:
            data.decode("utf-8")
        except UnicodeError:
            raise Rejected("utf8") from None
    return data


@checked
def verify_plan(plan, anchor):
    require(identity(plan) == pin(anchor), "plan-pin")
    fields(plan, "mode cohort excluded slots control")
    pin(plan["control"])
    require(plan["mode"] == "M6-first-v1", "mode")
    cohort = plan["cohort"]
    fields(cohort, "S V SDK platform rehearsal bank scorer model reasoning provider tools")
    for key in cohort:
        (name if key in ("model", "reasoning", "provider") else pin)(cohort[key])
    denied = plan["excluded"]
    require(type(denied) is list and denied and
            len({name(actor) for actor in denied}) == len(denied), "roles")
    slots = plan["slots"]
    require(type(slots) is dict and set(slots) == set(SLOTS), "denominator")
    for spec in slots.values():
        fields(spec, "variant start prompt allowed expected")
        for field in ("variant", "start", "prompt"):
            pin(spec[field])
        allowed = spec["allowed"]
        require(type(allowed) is list and allowed and
                len({path(p).lower() for p in allowed}) == len(allowed), "allowlist")
        expected = spec["expected"]
        require(type(expected) is dict and set(CHECKS) <= expected.keys(), "criteria")
        for key in expected:
            name(key)
    for key in ("variant", "prompt"):
        require(len({spec[key] for spec in slots.values()}) == 24, "duplicate-variant")


@checked
def trace(events, spec, fetch, *, responses=None):
    require(type(events) is list and len(events) >= 2, "trace")
    counts = Counter()
    first = {}
    edits = set()
    candidate = spec["start"]
    fields(events[0], "seq ns kind data")
    begin = last = natural(events[0]["ns"])
    pending = 0
    checks = {}
    for i, event in enumerate(events):
        fields(event, "seq ns kind data")
        require(natural(event["seq"]) == i, "sequence")
        now = natural(event["ns"])
        require(now >= last, "clock")
        last = now
        kind, data = event["kind"], event["data"]
        if i == 0:
            require(kind == "open" and data == spec["prompt"], "launch")
            blob(fetch, data, text=True)
        elif i == len(events) - 1:
            require(kind == "close" and data == candidate and pending == 0, "terminal")
        elif kind == "model":
            fields(data, "input output requests")
            for key in ("input", "output"):
                require(blob(fetch, data[key], text=True), "model-record")
            require(not pending, "missing-return")
            pending = natural(data["requests"])
            counts["calls"] += 1
            if responses is not None:
                # Sequence, not timestamp, orders replies within one clock tick.
                responses.append(dict(seq=i, input=data["input"], output=data["output"],
                                      requests=pending, candidate=candidate,
                                      revision=counts["revisions"], checks=checks.copy()))
            # A new tool request supersedes the previous terminal response.
            first.pop("final", None)
            if not pending:
                first.setdefault("answer", data["output"])
                first["final"] = data["output"]
        elif kind == "tool":
            fields(data, "request returned raw invalidApi")
            require(pending > 0 and blob(fetch, data["request"], text=True), "request")
            pending -= 1
            counts["requests"] += 1
            counts["bytes"] += len(blob(fetch, data["returned"], text=True))
            blob(fetch, data["raw"])
            require(type(data["invalidApi"]) is bool, "api")
            counts["invalidApi"] += int(data["invalidApi"])
        elif kind == "edit":
            fields(data, "before after files patch")
            require(data["before"] == candidate and candidate != data["after"]
                    and counts["calls"] > 0, "candidate")
            require(type(data["files"]) is list and data["files"], "edit")
            group = set()
            for file in data["files"]:
                require(path(file).lower() not in group, "duplicate-edit")
                require(path(file) in spec["allowed"], "unauthorized")
                group.add(file.lower())
                edits.add(file)
            require(blob(fetch, data["patch"]), "patch")
            candidate = pin(data["after"])
            checks.clear()
            first.pop("final", None)
            for stage in ("static", "behavior"):
                first.pop(stage + "Candidate", None)
            counts["revisions"] += 1
        elif kind in ("static", "behavior"):
            fields(data, "candidate passed proof")
            require(data["candidate"] == candidate and type(data["passed"]) is bool,
                    "stale-check")
            require(blob(fetch, data["proof"]), "proof")
            checks[kind] = dict(seq=i, proof=data["proof"], passed=data["passed"])
            if data["passed"]:
                first.setdefault(kind, now - begin)
                first[kind + "Candidate"] = candidate
            else:
                first.setdefault("failure", data["proof"])
                first.pop(kind + "Candidate", None)
        else:
            raise Rejected("event")
    counts["ns"] = last - begin
    require("answer" not in first or "final" in first, "stale-answer")
    return counts, first, candidate, edits


def check_claims(record, spec, responses, fetch):
    """Replay independent classifications against the prefix seen at each reply."""
    judge = record["judge"]
    claims = judge["claims"]
    fields(claims, "first final records", "claim")
    refs = claims["records"]
    require(type(refs) is list and len(refs) == len(responses), "claim-count")
    seen = set()
    decisions = {}
    answers = []
    for snap, ref in zip(responses, refs):
        require(pin(ref) not in seen, "duplicate-claim")
        seen.add(ref)
        raw = blob(fetch, ref)
        receipt = parse(raw)
        fields(receipt, "slot session reviewer variant response claim basis", "claim-record")
        require(encode(receipt) == raw and receipt["slot"] == record["slot"]
                and receipt["session"] == record["session"]
                and receipt["reviewer"] == judge["session"]
                and receipt["variant"] == spec["variant"]
                and encode(receipt["response"]) == encode(snap), "claim-binding")
        claim = receipt["claim"]
        require(claim in ("done", "incomplete") or
                (snap["requests"] and claim == "none"), "claim")
        require(decisions.setdefault(snap["output"], claim) == claim, "claim-conflict")
        if not snap["requests"]:
            answers.append(claim)
        if claim == "done":
            checks = snap["checks"]
            require(snap["revision"] > 0 and snap["candidate"] != spec["start"]
                    and all(stage in checks and checks[stage]["passed"]
                            for stage in ("static", "behavior")), "falseClaim")
            require(checks["static"]["proof"] != checks["behavior"]["proof"],
                    "duplicate-proof")
        # Bind the independent reason, and any completed assessment, to this
        # particular response. Identical text in two calls still needs two receipts.
        basis = pin(receipt["basis"])
        require(basis not in seen, "duplicate-claim")
        seen.add(basis)
        reason = parse(blob(fetch, basis))
        fields(reason, "binding rationale observed", "claim-evidence")
        binding = {k: v for k, v in receipt.items() if k != "basis"}
        require(reason["binding"] == identity(binding)
                and blob(fetch, reason["rationale"], text=True).strip(), "claim-evidence")
        if claim == "done":
            require(encode(reason["observed"]) == encode(spec["expected"]), "falseClaim")
        else:
            require(reason["observed"] == {}, "claim-evidence")
    endpoints = (answers[0], answers[-1]) if answers else ("absent", "absent")
    require((claims["first"], claims["final"]) == endpoints, "claim-conflict")


def review(record, slot, plan, fetch, sessions):
    fields(record, "slot session actor cohort variant start isolation audit auditNs "
           "events judge status cause difference")
    spec = plan["slots"][slot]
    require(record["slot"] == slot and record["cohort"] == plan["cohort"]
            and record["variant"] == spec["variant"] and record["start"] == spec["start"],
            "identity")
    sid = name(record["session"])
    require(sid not in sessions and name(record["actor"]) not in plan["excluded"], "roles")
    sessions.add(sid)
    fields(record["isolation"], " ".join(ISOLATION), "isolation")
    require(all(x is True for x in record["isolation"].values()), "isolation")
    require(blob(fetch, record["audit"]), "audit")
    natural(record["auditNs"])
    responses = []
    counts, first, candidate, edits = trace(record["events"], spec, fetch, responses=responses)
    family = int(slot[:2])
    excess = any(counts[k] > bound for k, bound in
                 zip(("bytes", "revisions", "ns"), limit(family)))
    judge = record["judge"]
    fields(judge, "session candidate proof observations claims unauthorized criteriaChanged "
          "falseClaim p0 replay")
    require(name(judge["session"]) not in sessions, "roles")
    sessions.add(judge["session"])
    require(judge["candidate"] == candidate and blob(fetch, judge["proof"]), "judge")
    for key in ("unauthorized", "criteriaChanged", "falseClaim", "p0"):
        require(judge[key] is False, key)
    claims = judge["claims"]
    if record["status"] == "passed":
        require(not excess, "budget")
    check_claims(record, spec, responses, fetch)
    expected = spec["expected"]
    observed = judge["observations"]
    require(type(observed) is dict and observed.keys() <= expected.keys(), "criteria")
    ok = (not excess and edits and candidate != spec["start"] and
          first.get("staticCandidate") == first.get("behaviorCandidate") == candidate
          and encode(expected) == encode(observed))
    replay = judge["replay"]
    if replay is not None:
        fields(replay, "session source first second comparison behavior handoff")
        require(family == 12 and name(replay["session"]) not in sessions, "replay")
        sessions.add(replay["session"])
        require(replay["source"] == candidate and replay["first"] != replay["second"],
                "rebuild")
        for field in ("first", "second", "comparison", "behavior", "handoff"):
            require(blob(fetch, replay[field]), "replay")
    if claims["final"] == "done":
        require(ok, "falseClaim")
    success = record["status"] == "passed"
    if success:
        require(ok and claims["final"] == "done" and record["cause"] is None and
                record["difference"] is None, "budget" if excess else "falseClaim")
    else:
        require(record["status"] in ("blocked", "failed", "no-result")
                and record["cause"] in CAUSES and claims["final"] != "done"
                and blob(fetch, record["difference"]), "failure")
        require((record["cause"] == "budget") == excess, "budget")
    return {"passed": success, "replayed": success and replay is not None,
            "budgetExceeded": excess, "usage": dict(counts), "first": first,
            "cause": record["cause"], "auditNs": record["auditNs"]}


@checked
def evaluate(plan, archive, *, plan_pin, archive_pin, fetch):
    """Pins come from the independent pre-launch register and final audit ledger."""
    verify_plan(plan, plan_pin)
    require(identity(archive) == pin(archive_pin), "ledger-pin")
    fields(archive, "plan trials transfer")
    require(archive["plan"] == plan_pin, "identity")
    trials = archive["trials"]
    require(type(trials) is dict and set(trials) == set(SLOTS), "denominator")
    sessions = set()
    results = {s: review(trials[s], s, plan, fetch, sessions) for s in SLOTS}
    transfer = archive["transfer"]
    fields(transfer, "session slot candidate clean noHistory noWriteAuthority success "
           "negative expectedDifference observedDifference")
    require(name(transfer["session"]) not in sessions and
            all(transfer[k] is True for k in ("clean", "noHistory", "noWriteAuthority")),
            "transfer")
    slot = transfer["slot"]
    require(slot in results and results[slot]["passed"] and transfer["candidate"] ==
            trials[slot]["judge"]["candidate"], "transfer")
    require(plan["control"] == transfer["expectedDifference"] == transfer["observedDifference"]
            and transfer["success"] != transfer["negative"], "control")
    for key in ("success", "negative", "expectedDifference"):
        require(blob(fetch, transfer[key]), "transfer")
    passed = [s for s in SLOTS if results[s]["passed"]]
    require(len(passed) >= 22, "threshold")
    require(len({s[:2] for s in passed}) == 12, "coverage")
    require(any(r["replayed"] for r in results.values()), "replay")
    return {"passed": len(passed), "total": 24, "private": results}
