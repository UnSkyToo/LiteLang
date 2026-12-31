"""Re-read trial evidence without launching any candidate or SDK process."""

import re

import audit
from audit import digest, encode, identity, parse, require
from candidate import revise
from native import NATIVE


def envelope(policy, payload):
    if "envelopeSource" not in policy:
        return payload
    source = policy["envelopeSource"]
    require(type(source) is str and re.fullmatch(
        r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", source), "envelope")
    return (b"<codex_delegation>\n  <source_thread_id>" + source.encode("ascii") +
            b"</source_thread_id>\n  <input>" + payload + b"</input>\n</codex_delegation>")


def validate_behavior(proof, policy, policy_pin, head, candidate, revision):
    audit.fields(proof, "slot policy head candidate revision reviewer passed evidence", "behavior")
    require("reviewer" in policy and proof["reviewer"] == policy["reviewer"], "reviewer")
    require(proof["policy"] == policy_pin and proof["slot"] == policy["slot"]
            and proof["head"] == head and proof["candidate"] == candidate
            and audit.natural(proof["revision"]) == revision and revision > 0,
            "stale-behavior")
    require(type(proof["passed"]) is bool and proof["evidence"], "behavior")


def verify(events, policy, spec, fetch, state, *, heads, responses=None):
    counts, first, candidate, edits = audit.trace(events, spec, fetch, responses=responses)
    files = policy["files"]
    require(identity(files) == spec["start"] and spec["allowed"] == policy["allowed"], "policy")
    if "promptSha256" in policy:
        require(fetch(spec["prompt"]) == envelope(policy, fetch(policy["promptSha256"])),
                "prompt-pin")
    require(fetch(spec["start"]) == encode(files), "manifest")
    for key in files.values():
        audit.blob(fetch, key)
    expected_input = spec["prompt"]
    current_request = None
    payloads = iter(state["payloads"])
    charged = 0
    revision = 0
    for event in events:
        kind, data = event["kind"], event["data"]
        if kind == "model":
            payload = next(payloads, None)
            require(payload and payload["seq"] == event["seq"] and
                    fetch(data["input"]) == envelope(policy, fetch(payload["input"])), "envelope")
            require(expected_input is None or fetch(data["input"]) == fetch(expected_input),
                    "input")
            expected_input = None
            current_request = data["output"]
        elif kind == "tool":
            require(data["request"] == current_request, "request")
            body = fetch(payload["returned"])
            actual = fetch(data["returned"])
            require(actual == (envelope(policy, body) if body else b"") and len(actual) <= 4096,
                    "envelope")
            charged += len(actual) - len(body)
            expected_input = data["returned"]
            if not data["invalidApi"]:
                op = parse(fetch(current_request))["tool"]
                require(op in policy["tools"], "tool")
                if op in NATIVE:
                    proof = parse(fetch(data["raw"]))
                    require(proof["operation"] == op and proof["candidate"] == identity(files),
                            "native")
                    for stream in ("stdout", "stderr"):
                        audit.blob(fetch, proof[stream])
        elif kind == "edit":
            revision += 1
            require(current_request == data["patch"], "patch")
            request = parse(fetch(current_request))
            require(request["tool"] == "edit", "patch")
            files, result = revise(request, files, policy["allowed"], fetch, digest)
            require(data == dict(result, patch=current_request), "replay-edit")
            require(fetch(data["after"]) == encode(files), "manifest")
        elif kind == "static":
            proof = parse(fetch(data["proof"]))
            require(proof["operation"] == "check" and proof["candidate"] == identity(files),
                    "static")
        elif kind == "behavior":
            proof = parse(fetch(data["proof"]))
            if "reviewer" in policy:
                require(event["seq"] in heads, "behavior-order")
                validate_behavior(proof, policy, state["policy"], heads[event["seq"]],
                                  identity(files), revision)
            else:
                require(event["seq"] == len(events) - 2, "behavior-order")
            require(proof["passed"] is data["passed"] and proof["candidate"] == identity(files),
                    "behavior")
    require(candidate == identity(files), "candidate")
    require(next(payloads, None) is None and charged == state["envelopeBytes"]
            and state["inputEnvelopeBytes"] == counts["calls"] * len(envelope(policy, b"")),
            "envelope")
    for key in files.values():
        audit.blob(fetch, key)
    return counts, first, candidate, edits
