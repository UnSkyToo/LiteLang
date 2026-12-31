"""Operator-side transport. This stores public messages only. No participant commands."""
import argparse
import json
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "trials"), str(HERE / "evaluation")]
from host import Host, digest, envelope, line, parse, pin, pinned, plain, require


def persist(file, data):
    with file.open("xb") as stream:
        stream.write(data)


def open_trial(work, anchor):
    transport = work / "inbox"
    transport.mkdir()
    h = Host(work / "trial", work / "policy.json", anchor, create=True)
    require("envelopeSource" in h.policy, "no measured envelope")
    data = h.fetch(h.state["next"])
    h.commit()
    persist(transport / "0.input", data)
    persist(transport / "0.state", (h.root / "summary.json").read_bytes())
    return data


def exchange(work, anchor, index, previous, permit):
    transport = work / "inbox"
    source = transport / str(index)
    msg = parse(plain(source.with_suffix(".json")).read_bytes())
    require(set(msg) == {"thread", "turn", "model", "effort", "input", "output", "opened", "finished"},
            "message fields")
    require(msg["model"] == "gpt-6.3-astra" and msg["effort"] == "high", "model")
    for field in ["thread", "turn"]:
        require(re.fullmatch("[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", msg[field]), "id")
    require(type(msg["opened"]) is int and type(msg["finished"]) is int and
            msg["finished"] >= msg["opened"], "missing timing")
    require(type(msg["output"]) is str and msg["output"], "missing answer or request")
    for prior in range(index):
        row = parse(plain(transport / f"{prior}.json").read_bytes())
        require(row["thread"] == msg["thread"] and row["turn"] != msg["turn"], "session or replay")
    h = Host(work / "trial", work / "policy.json", anchor)
    state = pinned(source.with_suffix(".state"), pin(previous))
    require(state == (h.root / "summary.json").read_bytes(), "external state mismatch")
    raw = plain(source.with_suffix(".input")).read_bytes()
    require(envelope(h.policy, raw) == msg["input"].encode(), "transport bytes")
    data = h.transport(raw, msg["output"].encode(), permit=permit)
    h.commit()
    state = (h.root / "summary.json").read_bytes()
    persist(transport / f"{index + 1}.state", state)
    if data:
        persist(transport / f"{index + 1}.input", data)
    else:
        require(h.state["next"] is None and h.state["answers"], "unfinished")
    return data


def run():
    args = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    args.add_argument("directory", type=Path)
    args.add_argument("pin")
    args.add_argument("--index", type=int)
    args.add_argument("--previous")
    args.add_argument("--permit")
    cli = args.parse_args()
    work = cli.directory.resolve(strict=True)
    if cli.index is None:
        data = open_trial(work, cli.pin)
    else:
        require(cli.index >= 0 and cli.previous is not None, "index")
        data = exchange(work, cli.pin, cli.index, cli.previous, cli.permit)
    state = (work / "trial/summary.json").read_bytes()
    summary = parse(state)
    print(json.dumps(dict(payload=data.hex(), counter=summary["bytes"], state=digest(state),
                          journal=summary["head"], finished=not data)))


if __name__ == "__main__":
    run()
