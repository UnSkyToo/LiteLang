"""The only participant entry point. No compiler, shell, edit or path arguments."""
import datetime
import hashlib
import json
from pathlib import Path
import sys


def digest(data):
    return hashlib.sha256(data).hexdigest()


def serve(root, argv, events):
    manifest = json.loads((root / "allowed.json").read_bytes())
    action = argv[0] if len(argv) == 1 else ""
    if action not in manifest or (not events and action != "start"):
        return b"Denied. Run start first and use one listed command.\n", 2, {}
    item = manifest[action]
    if "after" in item and not any(e["argv"] == [item["after"]] and e["exit"] == 0 for e in events):
        return b"Read the previous page first.\n", 2, {}
    data = (root / item["file"]).read_bytes()
    if digest(data) != item["sha256"]:
        raise ValueError("packet changed")
    return data, 0, item


def main():
    root = Path(__file__).resolve().parent
    log = root / "reads.jsonl"
    if (root / "sealed").exists():
        sys.exit("This trial is sealed.")
    events = [json.loads(row) for row in log.read_bytes().splitlines()] if log.exists() else []
    argv = sys.argv[1:]
    data, code, item = serve(root, argv, events)
    event = dict(seq=len(events) + 1, time=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                 argv=argv, exit=code, bytes=len(data), sha256=digest(data),
                 json_bytes=item.get("json_bytes", 0), source_bytes=item.get("source_bytes", 0))
    with log.open("ab") as stream:
        stream.write((json.dumps(event) + "\n").encode())
    sys.stdout.buffer.write(data)
    sys.exit(code)


if __name__ == "__main__":
    main()
