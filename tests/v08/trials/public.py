"""Prepare or score only the checked-in public exercise. No model transport."""

import argparse
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "tools/v08/trials"))
from host import Host, audit, digest, identity, line, parse, pinned, require

C0 = "d4c99f07df3a161bbfec521123c3c19618fecb1ec9119fc70d24541445f0b6a3"


def prepare(directory, sdk, envelope_source, reviewer=None):
    pinned(sdk / "lite.exe", C0)
    directory.mkdir(parents=True)
    (directory / "src").mkdir()
    main = (HERE / "public/main.lite").read_bytes()
    prompt = (HERE / "public/prompt.txt").read_bytes()
    (directory / "src/main.lite").write_bytes(main)
    (directory / "prompt.txt").write_bytes(prompt)
    policy = dict(slot="01a", source="src", prompt="prompt.txt", promptSha256=digest(prompt),
                  files={"main.lite": digest(main)}, allowed=["main.lite"],
                  tools=["read", "edit", "check", "page"],
                  commands=dict(sdk=str(sdk), entry="main.lite", target=None,
                                lib=[], pins={"lite.exe": C0}))
    if envelope_source is not None:
        policy["envelopeSource"] = envelope_source
    if reviewer is not None:
        policy["reviewer"] = reviewer
    (directory / "policy.json").write_bytes(line(policy))
    print(digest(line(policy)))


def judge(directory, anchor, *, assess=False):
    # Only the checked-in public task is eligible for this synthetic reviewer.
    h = Host(directory / "trial", directory / "policy.json", anchor)
    require(h.policy["promptSha256"] == digest((HERE / "public/prompt.txt").read_bytes())
            and h.policy["files"] == {"main.lite": digest((HERE / "public/main.lite").read_bytes())}
            and h.policy["allowed"] == ["main.lite"], "exercise")
    expected = (HERE / "public/main.lite").read_bytes().replace(b"8 + 3", b"8 * 3")
    candidate = identity(h.state["files"])
    correct = h.fetch(h.state["files"]["main.lite"]) == expected
    if assess:
        require("reviewer" in h.policy and h.state["revisions"], "reviewer")
        proof = line(dict(slot=h.policy["slot"], policy=anchor, reviewer=h.policy["reviewer"],
                          head=h.previous, candidate=candidate, revision=h.state["revisions"],
                          passed=correct, evidence=dict(bytes=correct, expected=digest(expected))))
        with (directory / ("behavior-" + h.previous + ".json")).open("xb") as stream:
            stream.write(proof)
        print(digest(proof))
        return
    terminal = dict(seq=len(h.events), ns=h.events[-1]["ns"], kind="close", data=candidate)
    responses = []
    _, first, _, _ = audit.trace(h.events + [terminal], h.spec(), h.fetch, responses=responses)
    valid = [parse(h.fetch(e["data"]["request"]))["tool"] for e in h.events
             if e["kind"] == "tool" and not e["data"]["invalidApi"]]
    observations = dict(readEditCheck="edit" in valid and "read" in valid[:valid.index("edit")]
                        and "check" in valid[valid.index("edit") + 1:],
                        bytes=correct,
                        checked=first.get("staticCandidate") == candidate,
                        answer=bool(first.get("final") and
                                    parse(h.fetch(first["final"])) in
                                    ({"answer": "24"}, {"answer": "24", "claim": "done"})))
    if "reviewer" in h.policy:
        checks = responses[-1]["checks"] if responses else {}
        observations["beforeAnswer"] = all(checks.get(k, {}).get("passed") is True
                                            for k in ("behavior", "static"))
        observations["latest"] = first.get("behaviorCandidate") == candidate
    proof = line(dict(candidate=candidate, passed=all(observations.values()), evidence=observations))
    with (directory / "proof.json").open("xb") as stream:
        stream.write(proof)
    print(digest(proof))


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("action", choices=["prepare", "assess", "judge"])
    cli.add_argument("--dir", type=Path, required=True)
    cli.add_argument("--sdk", type=Path)
    cli.add_argument("--pin")
    cli.add_argument("--envelope-source")
    cli.add_argument("--reviewer")
    args = cli.parse_args()
    if args.action == "prepare":
        prepare(args.dir.absolute(), args.sdk.absolute(), args.envelope_source, args.reviewer)
    else:
        judge(args.dir.absolute(), args.pin, assess=args.action == "assess")
