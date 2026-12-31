"""Offline AI12 export and independent two-generation receipt import. No execution."""

import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import audit, digest, fields, identity, line, name, parse, pin, pinned, plain, require
from candidate import layout, logical
from evidence import verify


SIX = {"lexer", "parser", "resolver", "checker", "native", "lite"}


def export(root, head, destination):
    def fetch(key):
        return pinned(root / "blobs" / pin(key), key)

    journal = plain(root / "events.jsonl").read_bytes()
    rows = journal.splitlines(keepends=True)
    events = [parse(row) for row in rows]
    chain, count = None, 0
    heads = {}
    for row in plain(root / "audit.jsonl").read_bytes().splitlines(keepends=True):
        item = parse(row)
        require(item["previous"] == chain and count < item["through"] <= len(events), "ledger")
        chain, count = digest(row), item["through"]
        heads[count] = chain
        require(digest(b"".join(rows[:count])) == item["events"], "journal")
        state = parse(fetch(item["state"]))
    require(chain == pin(head) and count == len(events) and state["closed"], "seal")
    policy = parse(fetch(state["policy"]))
    require(policy["slot"].startswith("12") and "promptSha256" in policy, "slot")
    spec = dict(start=identity(policy["files"]), prompt=state["prompt"],
                allowed=policy["allowed"])
    _, first, candidate, edits = verify(events, policy, spec, fetch, state, heads=heads)
    files = state["files"]
    layout(files)
    require(identity(files) == candidate and candidate != spec["start"] and edits
            and first.get("final"), "candidate")
    # Executable control, locks, launcher and policy changes are not transportable.
    require(all(Path(file).suffix in (".lite", ".md", ".txt") for file in edits),
            "control-change")
    require("selfhost/lite.toml" in files and "bootstrap/embed.lite" in files, "selfhost")
    require(any(f.startswith("selfhost/") and f.endswith(".lite") for f in edits), "selfhost")
    plain(destination.parent, directory=True)
    destination.mkdir()
    for file, key in files.items():
        out = destination / "source" / logical(file)
        out.parent.mkdir(parents=True, exist_ok=True)
        with out.open("xb") as stream:
            stream.write(fetch(key))
        pinned(out, key)
    # Deliberately omit prompts, transcripts, permissions, judges and paths to the trial.
    package = line(dict(source=candidate, start=spec["start"], files=files, audit=head,
                        changes=sorted(edits), slot=policy["slot"]))
    (destination / "handoff.json").write_bytes(package)
    return digest(package)


def accept(package, package_pin, review, review_pin, destination, seed):
    """The review and pins must originate from an independent trusted reviewer."""
    manifest = parse(pinned(package, package_pin))
    source = pin(manifest["source"])
    require(source == identity(manifest["files"]), "source")
    layout(manifest["files"])
    for file, key in manifest["files"].items():
        pinned(package.parent / "source" / logical(file), key)
    decision = parse(pinned(review, review_pin))
    fields(decision, "session source first second comparison behavior handoff")
    name(decision["session"])
    require(source == decision["source"] and package_pin == decision["handoff"], "review")
    objects = {package_pin: pinned(package, package_pin)}

    def evidence(key):
        data = pinned(review.parent / "blobs" / pin(key), key)
        require(data, "empty")
        objects[key] = data
        return parse(data)

    earlier = None
    for stage in ("first", "second"):
        current = evidence(decision[stage])
        fields(current, "source stage directory producer products log")
        require(current["source"] == source and current["stage"] == stage, "generation")
        logical(current["directory"])
        pin(current["producer"])
        require(SIX <= current["products"].keys(), "six")
        if earlier:
            require(current["directory"].casefold() != earlier["directory"].casefold()
                    and current["producer"] == earlier["products"]["lite"]
                    and current["products"].keys() == earlier["products"].keys(), "parent")
        else:
            require(current["producer"] == pin(seed), "seed")
        for key in [current["log"], *current["products"].values()]:
            require(pinned(review.parent / "blobs" / pin(key), key), "empty-product")
        earlier = current
    for kind in ("comparison", "behavior"):
        proof = evidence(decision[kind])
        fields(proof, "source first second kind passed evidence")
        require(proof["kind"] == kind and proof["source"] == source
                and proof["first"] == decision["first"] and proof["second"] == decision["second"]
                and proof["passed"] is True and proof["evidence"], "comparison")
    plain(destination.parent, directory=True)
    destination.mkdir()
    (destination / "blobs").mkdir()
    for key, data in objects.items():
        (destination / "blobs" / key).write_bytes(data)
    result = line(decision)
    (destination / "replay.json").write_bytes(result)
    return digest(result)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(allow_abbrev=False)
    actions = cli.add_subparsers(dest="action", required=True)
    send = actions.add_parser("export")
    send.add_argument("--root", type=Path, required=True)
    send.add_argument("--head", required=True)
    take = actions.add_parser("accept")
    take.add_argument("--seed", required=True)
    for arg in ("package", "review"):
        take.add_argument("--" + arg, type=Path, required=True)
        take.add_argument("--" + arg + "-pin", required=True)
    for sub in (send, take):
        sub.add_argument("--out", type=Path, required=True)
    args = cli.parse_args()
    try:
        if args.action == "export":
            print(export(args.root.absolute(), args.head, args.out.absolute()))
        else:
            print(accept(args.package.absolute(), args.package_pin, args.review.absolute(),
                         args.review_pin, args.out.absolute(), args.seed))
    except (OSError, ValueError, TypeError, LookupError, AttributeError) as exc:
        sys.exit(str(exc) if isinstance(exc, audit.Rejected) else "handoff-error")
