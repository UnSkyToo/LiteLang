"""Local external trial recorder. The only participant-controlled argument is output bytes."""

import argparse
from pathlib import Path
import sys
from time import monotonic_ns

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "evaluation"), str(HERE)]
import audit
from audit import Rejected, digest, encode, fields, identity, name, parse, pin, require
from candidate import inspect, layout, logical, plain, revise, utf8
from native import NATIVE, execute, validate
from evidence import envelope, validate_behavior, verify


TOOLS = NATIVE | {"list", "read", "search", "edit", "page"}
PAGE = 4096


def line(value):
    return encode(value) + b"\n"


def pinned(file, key):
    data = plain(file).read_bytes()
    require(digest(data) == pin(key), "pin-mismatch")
    return data


def policy_at(file, anchor):
    policy = parse(pinned(file, anchor))
    fields(policy, "slot prompt source files allowed tools commands" +
           "".join(" " + k for k in ("promptSha256", "envelopeSource", "reviewer") if k in policy))
    if "reviewer" in policy:
        name(policy["reviewer"])
        require("promptSha256" in policy, "prompt-pin")
    envelope(policy, b"")
    require(policy["slot"] in audit.SLOTS, "slot")
    logical(policy["prompt"])
    logical(policy["source"])
    files, allowed, tools = policy["files"], policy["allowed"], policy["tools"]
    require(type(files) is dict and type(allowed) is list and allowed
            and len(set(allowed)) == len(allowed), "allowlist")
    layout(set(files).union(allowed))
    for key in files.values():
        pin(key)
    require(type(tools) is list and len(tools) == len(set(tools))
            and set(tools) <= TOOLS and "page" in tools, "tools")
    if NATIVE.intersection(tools):
        require(all(Path(file).suffix.lower() in (".lite", ".md", ".txt", ".toml", ".json")
                    for file in allowed), "control-change")
    validate(policy["commands"], tools, set(files).union(allowed))
    return policy


class Host:
    def __init__(self, root, policy, anchor, *, create=False):
        self.started = monotonic_ns()
        self.root = root
        self.policy = policy_at(policy, anchor)
        self.bounds = audit.limit(int(self.policy["slot"][:2]))
        self.anchor = anchor
        self.events = []
        self.log = root / "events.jsonl"
        self.ledger = root / "audit.jsonl"
        self.statefile = root / "state.json"
        self.previous = None
        self.heads = {}
        self.last = 0
        if create:
            plain(root.parent, directory=True)
            root.mkdir()
            for folder in ("blobs", "jobs", "candidates"):
                (root / folder).mkdir()
            self.save(pinned(policy, anchor))
            prompt = plain(policy.parent / self.policy["prompt"]).read_bytes()
            if "promptSha256" in self.policy:
                require(digest(prompt) == pin(self.policy["promptSha256"]), "prompt-pin")
            require(utf8(prompt) and not prompt.startswith(b"\xef\xbb\xbf"), "prompt")
            files = self.policy["files"]
            for file, key in files.items():
                data = pinned(policy.parent / self.policy["source"] / file, key)
                utf8(data)
                self.save(data)
            self.state = dict(files=files, prompt=self.save(envelope(self.policy, prompt)),
                              promptPayload=self.save(prompt), answers=[], page=None,
                              envelopeBytes=0, inputEnvelopeBytes=0, payloads=[],
                              build=None, returned=0, revisions=0, auditNs=0, closed=False,
                              next=digest(prompt), policy=anchor, location=str(root))
            self.snapshot()
            self.event("open", self.state["prompt"])
        else:
            plain(root, directory=True)
            raw = plain(self.ledger).read_bytes()
            count = 0
            for record in raw.splitlines(keepends=True):
                item = parse(record)
                require(record == line(item) and item["previous"] == self.previous
                        and count < item["through"], "ledger")
                count = item["through"]
                self.previous = digest(record)
                self.heads[count] = self.previous
            require(self.previous, "ledger")
            self.state = parse(pinned(self.statefile, item["state"]))
            require(self.state["policy"] == anchor and self.state["location"] == str(root)
                    and not self.state["closed"], "session")
            data = pinned(self.log, item["events"])
            self.events = [parse(row) for row in data.splitlines()]
            self.last = len(self.events)
            require(self.last == count, "ledger")
            require(self.events[-1]["ns"] <= self.started, "clock")
            self.fetch(anchor)

    def save(self, data):
        key = digest(data)
        folder = plain(self.root / "blobs", directory=True)
        file = folder / key
        try:
            with file.open("xb") as stream:
                stream.write(data)
        except FileExistsError:
            pass
        require(self.fetch(key) == data, "blob")
        return key

    def fetch(self, key):
        return pinned(self.root / "blobs" / pin(key), key)

    def materialize(self, folder):
        for file, key in self.state["files"].items():
            dest = folder / logical(file)
            dest.parent.mkdir(parents=True, exist_ok=True)
            plain(dest.parent, directory=True)
            with dest.open("xb") as stream:
                stream.write(self.fetch(key))
            pinned(dest, key)

    def snapshot(self):
        folder = plain(self.root / "candidates", directory=True) / str(self.state["revisions"])
        folder.mkdir()
        self.materialize(folder)
        self.save(encode(self.state["files"]))

    def event(self, kind, data):
        now = monotonic_ns()
        require(not self.events or now >= self.events[-1]["ns"], "clock")
        self.events.append(dict(seq=len(self.events), ns=now, kind=kind, data=data))

    def remaining_seconds(self):
        return max(0, self.bounds[2] - (monotonic_ns() - self.events[0]["ns"])) / 1e9

    def spec(self):
        return dict(prompt=self.state["prompt"], start=identity(self.policy["files"]),
                    allowed=self.policy["allowed"])

    def commit(self):
        state = self.state
        if state["closed"]:
            responses = []
            counts, first, candidate, _ = verify(self.events, self.policy, self.spec(), self.fetch,
                                                 state, heads=self.heads, responses=responses)
            require(candidate == identity(state["files"]) and counts["bytes"] == state["returned"]
                    and counts["revisions"] == state["revisions"], "audit")
        with self.log.open("ab" if self.last else "xb") as stream:
            stream.writelines(line(event) for event in self.events[self.last:])
        event_data = b"".join(map(line, self.events))
        require(plain(self.log).read_bytes() == event_data, "journal")
        state["auditNs"] += monotonic_ns() - self.started - getattr(self, "work_ns", 0)
        state_bytes = encode(state)
        if self.last:
            plain(self.statefile)
        self.statefile.write_bytes(state_bytes)
        entry = line(dict(previous=self.previous, state=self.save(state_bytes),
                          events=digest(event_data), through=len(self.events)))
        with self.ledger.open("ab" if self.last else "xb") as stream:
            stream.write(entry)
        summary = dict(slot=self.policy["slot"], policy=self.anchor, spec=self.spec(),
                       candidate=identity(state["files"]), revisions=state["revisions"],
                       bytes=state["returned"], answers=state["answers"], closed=state["closed"],
                       envelopeBytes=state["envelopeBytes"],
                       inputEnvelopeBytes=state["inputEnvelopeBytes"],
                       envelopePerMessage=len(envelope(self.policy, b"")),
                       payloadBytes=state["returned"] - state["envelopeBytes"],
                       undelivered=state["next"] == digest(b""),
                       auditNs=state["auditNs"], head=digest(entry), isolatedByHost=False)
        if state["closed"]:
            summary.update(usage=dict(counts), first=first, responses=responses,
                           events=self.save(event_data), audit=self.save(self.ledger.read_bytes()))
        file = self.root / "summary.json"
        if self.last:
            plain(file)
        file.write_bytes(line(summary))

    def page(self, payload, pos, cap):
        # Fragment the JSON text, including escapes, without splitting UTF-8 code points.
        text = utf8(self.fetch(payload))
        lo, hi = pos + 1, min(len(text), pos + cap)
        best = None
        while lo <= hi:
            end = (lo + hi) // 2
            cursor = identity([payload, end, len(self.events), str(self.root)])
            result = line(dict(part=text[pos:end], cursor=cursor if end < len(text) else None))
            if len(result) <= cap:
                best = result, end, cursor
                lo = end + 1
            else:
                hi = end - 1
        require(best, "budget")
        data, end, cursor = best
        if end < len(text):
            self.state["page"] = dict(cursor=cursor, payload=payload, pos=end)
        return data

    def dispatch(self, output, permit, cap):
        state = self.state
        page, state["page"] = state["page"], None
        try:
            request = parse(output)
            require(type(request) is dict and request.get("tool") in self.policy["tools"], "tool")
            op = request["tool"]
            if op == "page":
                fields(request, "tool cursor")
                require(page and request["cursor"] == page["cursor"], "cursor")
                return self.page(page["payload"], page["pos"], cap), page["payload"], False
            if op in NATIVE:
                reply, raw = execute(self, request, permit)
            else:
                if op == "edit":
                    require(state["revisions"] < self.bounds[1], "revision-limit")
                    updated, event = revise(request, state["files"], self.policy["allowed"],
                                            self.fetch, self.save)
                    event["patch"] = self.save(output)
                    state.update(files=updated, revisions=state["revisions"] + 1, build=None)
                    self.snapshot()
                    self.event("edit", event)
                    reply = dict(candidate=event["after"], files={k: updated[k] for k in event["files"]})
                else:
                    reply = inspect(request, state["files"], self.fetch)
                raw = self.save(encode(reply))
            data = line(reply)
            if len(data) > cap:
                data = self.page(self.save(encode(reply)), 0, cap)
            return data, raw, False
        except Rejected as exc:
            if str(exc) in ("pin-mismatch", "blob", "clock", "reparse", "directory", "file"):
                raise
            data = line(dict(error=str(exc)))
            return data, self.save(data), True

    def turn(self, model_input, output, *, permit=None, resume=None):
        state = self.state
        require(utf8(model_input) and utf8(output), "model-record")
        if state["next"] is None:
            require(resume and digest(model_input) == pin(resume), "resume")
        else:
            require(resume is None and self.fetch(state["next"]) == model_input, "input")
        require(self.remaining_seconds() > 0, "expired")
        try:
            value = parse(output)
            answer = (type(value) is dict and set(value) in ({"answer"}, {"answer", "claim"})
                      and ("claim" not in value or value["claim"] in ("incomplete", "done"))
                      and bool(name(value["answer"])))
        except Rejected:
            answer = False
        key = self.save(output)
        wrapped = envelope(self.policy, model_input)
        overhead = len(wrapped) - len(model_input)
        state["inputEnvelopeBytes"] += overhead
        state["payloads"].append(dict(seq=len(self.events), input=self.save(model_input)))
        self.event("model", dict(input=self.save(wrapped), output=key, requests=int(not answer)))
        if answer:
            state["answers"].append(dict(output=key, candidate=identity(state["files"]),
                                         revision=state["revisions"], seq=len(self.events) - 1,
                                         declared=value.get("claim")))
            state.update(next=None, page=None)
            return b""
        cap = max(0, min(PAGE, self.bounds[0] - state["returned"]) - overhead)
        if cap < 128:
            error = line(dict(error="budget"))
            data = error if cap >= len(error) else b""
            raw, invalid = self.save(data), True
        else:
            started = monotonic_ns()
            data, raw, invalid = self.dispatch(output, permit, cap)
            self.work_ns = monotonic_ns() - started
        require(len(data) <= cap, "budget")
        delivered = envelope(self.policy, data) if data else b""
        state["returned"] += len(delivered)
        state["envelopeBytes"] += len(delivered) - len(data)
        state["next"] = self.save(data)
        state["payloads"][-1]["returned"] = state["next"]
        self.event("tool", dict(request=key, returned=self.save(delivered), raw=raw, invalidApi=invalid))
        return data

    def transport(self, model_input, output, *, permit=None, resume=None):
        # Reserve the turn before interpreting it. A rejected or interrupted delivery
        # stays in the private archive and cannot silently be retried at the same seq.
        file = self.root / ("delivery-" + str(self.last) + ".json")
        with file.open("xb") as stream:
            stream.write(line(dict(ns=monotonic_ns(), previous=self.previous,
                                   input=self.save(model_input), output=self.save(output),
                                   permit=permit, resume=resume)))
        return self.turn(model_input, output, permit=permit, resume=resume)

    def behavior(self, raw):
        # An external reviewer attests the current committed prefix, never a model request.
        require(self.last == len(self.events) and self.previous
                and not (self.root / ("delivery-" + str(self.last) + ".json")).exists(),
                "behavior-order")
        proof = parse(raw)
        candidate = identity(self.state["files"])
        validate_behavior(proof, self.policy, self.anchor, self.previous, candidate,
                          self.state["revisions"])
        folder = self.root / "candidates" / str(self.state["revisions"])
        for file, key in self.state["files"].items():
            require(pinned(folder / logical(file), key) == self.fetch(key), "candidate")
        self.event("behavior", dict(candidate=candidate, passed=proof["passed"],
                                    proof=self.save(raw)))

    def close(self, behavior=None):
        candidate = identity(self.state["files"])
        if behavior is not None:
            require("reviewer" not in self.policy, "separate-behavior")
            proof = parse(behavior)
            fields(proof, "candidate passed evidence")
            require(proof["candidate"] == candidate and type(proof["passed"]) is bool
                    and proof["evidence"], "behavior")
            self.event("behavior", dict(candidate=candidate, passed=proof["passed"],
                                        proof=self.save(behavior)))
        self.event("close", candidate)
        self.state["closed"] = True


def main():
    cli = argparse.ArgumentParser(allow_abbrev=False)
    cli.add_argument("action", choices=["open", "turn", "behavior", "close"])
    for arg in ("root", "policy", "input", "output", "behavior"):
        cli.add_argument("--" + arg, type=Path, required=arg in ("root", "policy"))
    for arg in ("pin", "permit", "resume", "proof-pin"):
        cli.add_argument("--" + arg, required=arg == "pin")
    args = cli.parse_args()
    try:
        require(bool(args.behavior) == bool(args.proof_pin)
                and (args.action in ("behavior", "close") or not args.behavior)
                and (args.action != "behavior" or args.behavior), "proof")
        require(args.action == "turn" or not any((args.input, args.output, args.resume, args.permit)),
                "transport")
        host = Host(args.root, args.policy.absolute(), args.pin, create=args.action == "open")
        data = b""
        if args.action == "turn":
            require(args.input and args.output, "transport")
            data = host.transport(plain(args.input.absolute()).read_bytes(),
                                  plain(args.output.absolute()).read_bytes(),
                                  permit=args.permit, resume=args.resume)
        elif args.action == "behavior":
            host.behavior(pinned(args.behavior.absolute(), args.proof_pin))
        elif args.action == "close":
            host.close(pinned(args.behavior.absolute(), args.proof_pin) if args.behavior else None)
        host.commit()
        sys.stdout.buffer.write(data)
    except (OSError, ValueError, TypeError, KeyError, RecursionError) as exc:
        print(str(exc) if isinstance(exc, Rejected) else "host-error", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
