"""External handoff between the sealed message host and its independent reviewer.

Use only after an authorized reviewer has bound a real observation to the
current prefix. It neither produces a judgment nor sends the observation
to the actor. All earlier checkpoints remain independently addressable.
"""
import argparse
from pathlib import Path
import sys

TOOLS = Path(__file__).resolve().parents[1] / "v08"
sys.path.insert(0, str(TOOLS))
from trials_transport import Host, digest, envelope, line, parse, persist, pin, pinned, plain, require


def attest(work, anchor, previous, proof, approved):
    host = Host(work / "trial", work / "policy.json", anchor)
    snapshot = pinned(host.root / "summary.json", pin(previous))
    index = len(host.state["payloads"])
    require(index > 0 and host.state["next"] and not host.state["closed"], "no pending result")
    require(host.events[-1]["kind"] == "tool", "out of order")
    # A result must be reviewed before it is sent. Once the next answer
    # exists it is too late to attach evidence to the preceding request.
    inbox = plain(work / "inbox", directory=True)
    require(not (inbox / f"{index}.json").exists(), "response already present")
    require(plain(inbox / f"{index}.state").read_bytes() == snapshot, "stale checkpoint")
    require(pinned(inbox / f"{index}.input", host.state["next"]), "empty tool reply")
    evidence = pinned(proof, pin(approved))
    host.behavior(evidence)
    host.commit()
    state = plain(host.root / "summary.json").read_bytes()
    persist(inbox / f"{index}.review", state)
    return dict(head=parse(state)["head"], state=digest(state), before=digest(snapshot), proof=approved, index=index)


def after_review(work, anchor, index, before, approved, previous, permit=None):
    host = Host(work / "trial", work / "policy.json", anchor)
    end = host.events[-1]
    require(end["kind"] == "behavior" and end["data"]["proof"] == pin(approved), "missing review")
    require(index == len(host.state["payloads"]) and index > 0, "wrong delivery")
    inbox = plain(work / "inbox", directory=True)
    original = parse(pinned(inbox / f"{index}.state", pin(before)))
    current = pinned(inbox / f"{index}.review", pin(previous))
    require(plain(host.root / "summary.json").read_bytes() == current, "stale head")
    review = parse(host.fetch(approved))
    require(review["head"] == original["head"] and review["candidate"] == original["candidate"],
            "different candidate")
    raw = pinned(inbox / f"{index}.input", host.state["next"])
    message = parse(plain(inbox / f"{index}.json").read_bytes())
    require(set(message) == {"thread", "turn", "model", "effort", "input", "output", "opened", "finished"},
            "message shape")
    require(message["model"] == "gpt-6.3-astra" and message["effort"] == "high", "unexpected model")
    require(type(message["opened"]) is int and type(message["finished"]) is int
            and message["opened"] <= message["finished"], "timing")
    for i in range(index):
        prior = parse(plain(inbox / f"{i}.json").read_bytes())
        require(prior["thread"] == message["thread"] and prior["turn"] != message["turn"], "replayed turn")
    require(envelope(host.policy, raw) == message["input"].encode(), "transport bytes")
    result = host.transport(raw, message["output"].encode(), permit=permit)
    host.commit()
    state = plain(host.root / "summary.json").read_bytes()
    persist(inbox / f"{index + 1}.state", state)
    if result:
        persist(inbox / f"{index + 1}.input", result)
    else:
        require(host.state["next"] is None and host.state["answers"], "unfinished")
    summary = parse(state)
    return dict(payload=result.hex(), counter=summary["bytes"], state=digest(state),
                journal=summary["head"], finished=not result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("work", type=Path)
    parser.add_argument("anchor")
    parser.add_argument("previous")
    parser.add_argument("approved")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--proof", type=Path)
    mode.add_argument("--index", type=int)
    parser.add_argument("--before")
    parser.add_argument("--permit")
    args = parser.parse_args()
    base = args.work.resolve(strict=True)
    if args.proof:
        record = attest(base, args.anchor, args.previous, args.proof.absolute(), args.approved)
    else:
        record = after_review(base, args.anchor, args.index, args.before, args.approved, args.previous, args.permit)
    sys.stdout.buffer.write(line(record))
