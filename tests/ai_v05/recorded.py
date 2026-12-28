"""Portable A27 evidence. Only the participant's actual tool reads are replayed."""
import json
from pathlib import Path
import re
import tempfile

from packets import TASKS, digest, interaction, load, require, setup, write

HERE = Path(__file__).resolve().parent
ARCHIVE = HERE / "blind"


def names():
    return [f"{key}-{arm}" for key in TASKS for arm in ("base", "plus")]


def export(suite, read_round):
    """Keep the first tool inputs and replies, even when a retry was necessary."""
    for name in names():
        folder, record, metrics = read_round(suite, name)
        require(not metrics["denied"] and (folder / "entry/sealed").is_file(), name)
        actions = {e["argv"][0] for e in metrics["events"]}
        packets = {key: (folder / "entry" / record["allowed"][key]["file"]).read_bytes().decode()
                   for key in sorted(actions)}
        attempts = []
        for attempt in sorted((suite / "grades" / name).glob("attempt-*")):
            original = load(attempt / "result.json")
            operator = load(attempt / "operator.json")
            require(original["metrics"]["events"] == metrics["events"], "read after seal")
            for identity in operator["input"], original["compiler"]:
                identity.pop("path", None)
            attempts.append(dict(operator=operator, original=original,
                                 **{p.stem: p.read_bytes().decode() for p in attempt.glob("*.txt")}))
        require(attempts and attempts[-1]["original"]["passed"] is True, f"incomplete {name}")
        # The complete first page is in packets.start. Subsequent CLI results
        # are preserved byte-for-byte in packets, so the audit needs only metadata.
        trace = {key: {k: v for k, v in info.items() if k != "stdout"}
                 for key, info in record["records"].items() if key in actions or key == TASKS[record["key"]].start}
        write(ARCHIVE / (name + ".json"), dict(name=name, files=record["files"], packets=packets,
              allowed=record["allowed"], trace=trace, attempts=attempts))


def restore(folder, name):
    data = load(ARCHIVE / (name + ".json"))
    key, arm = name.rsplit("-", 1)
    require(data["name"] == name and name in names(), name)
    task = TASKS[key]
    sources = setup(task, folder / "inputs")
    require(sources == data["files"], f"input changed for {name}")
    public = folder / "entry"
    allowed = data["allowed"]
    for action, item in allowed.items():
        require(re.fullmatch("[a-z-]+", action) and item["file"] == f"packets/{action}.txt", action)
    write(public / "allowed.json", allowed)
    for action, packet in data["packets"].items():
        write(public / allowed[action]["file"], packet)
    attempts = data["attempts"]
    events = attempts[0]["original"]["metrics"]["events"]
    write(public / "reads.jsonl", "".join(json.dumps(e) + "\n" for e in events))
    records = data["trace"]
    for action, row in records.items():
        raw = data["packets"].get(action)
        if raw is None:
            require(action == task.start, "missing observed CLI output")
            raw = data["packets"]["start"].encode()[-row["bytes"]:].decode()
        require(len(raw.encode()) == row["bytes"] and allowed[action]["sha256"] == digest(raw.encode()),
                f"changed {action} output")
        row["stdout"] = raw
    record = dict(key=key, arm=arm, records=records, allowed=allowed, files=sources)
    metrics = interaction(folder, record)
    for i, item in enumerate(attempts, 1):
        original = item["original"]
        operator = item["operator"]
        require(operator["attempt"] == i and original["trial"] == name, "wrong attempt identity")
        require(original["metrics"]["events"] == events and not metrics["denied"], "unexpected reads")
        require(all(original["metrics"][k] == value for k, value in metrics.items()), "different metrics")
        require(digest(item["instruction"].encode()) == operator["instruction_sha256"], "instruction changed")
        require(digest(item["reply"].encode()) == original["reply_sha256"], "reply changed")
        require(len(item.get("feedback", "").encode()) == original["metrics"].get("feedback_bytes", 0),
                "feedback changed")
    return record, metrics, attempts


def replay(base, lite, identity, judge, output):
    work = Path(tempfile.mkdtemp(dir=base, prefix="recorded-"))
    trials = {}
    threads = set()
    for name in names():
        folder = work / name
        record, metrics, attempts = restore(folder, name)
        rows = []
        for index, item in enumerate(attempts, 1):
            original = item["original"]
            op = item["operator"]
            require((op["model"], op["effort"]) == ("gpt-6.3-astra", "high"), op)
            if index == 1:
                require(op["thread"] not in threads, "shared context")
                threads.add(op["thread"])
            result = judge(lite, identity, folder, record, original["metrics"], item["reply"].encode(),
                           "replay", folder / f"attempt-{index:02d}")
            rows.append(dict(original=original["passed"], replay=result["passed"],
                             original_difference=original.get("first_difference"),
                             difference=result.get("first_difference"), operator=op, result=result))
        trials[name] = dict(first_success=rows[0]["original"], attempts=rows,
                            final=rows[-1]["replay"], metrics=metrics)
    passed = all(t["final"] and all(a["original"] == a["replay"] for a in t["attempts"])
                 for t in trials.values())
    write(output, dict(mode="replay", compiler=identity, trials=trials, ok=passed, evidence=str(work)))
    return passed
