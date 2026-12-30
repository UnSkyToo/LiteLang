"""Inventory and first failure of each of the 269 frozen Rust client tests."""
from hashlib import sha256
import re

from evidence import require, save

GROUPS = ("cli", "fixes", "native", "native_v05", "v02", "v03", "v04_language", "v04_project",
          "v04_queries", "v05_cli")
# SHA-256 of sorted suite::test names joined with LF, from the verified 269/269 old run.
INVENTORY = "d436f03a0f4ba977776c80bfe7af6f6548da1109e876f93d00ec455e5f708258"
# These are review candidates, never automatic acceptance decisions.
SITES = {
    ("v02/modules.rs", 54): ("version", 'String("0.7.0")'),
    ("v02/native.rs", 45): ("archive", "core.obj"),
    ("v02/native.rs", 308): ("view-definition", "missing IR for EqualWord"),
    ("v02/native.rs", 56): ("roots", "left: false"),
    ("v03/native.rs", 283): ("sum-definition", "Option::unwrap"),
    ("v03/native.rs", 317): ("diamond", "left: 0"),
    ("v03/native.rs", 62): ("archive", "core.obj"),
    ("v04_language/native.rs", 31): ("archive", "core.obj"),
    ("v04_project/native.rs", 68): ("archive", "core.obj"),
    ("native_v05.rs", 186): ("definition", "Option::unwrap"),
    ("native_v05.rs", 224): ("callback-return", "ret %Callback"),
    ("native_v05.rs", 260): ("environment", "getelementptr ptr"),
    ("native_v05.rs", 308): ("dispatch", "left: 0"),
    ("native_v05.rs", 377): ("capture", "Option::unwrap"),
    ("native_v05.rs", 470): ("handoff", "Option::unwrap"),
    ("native_v05.rs", 505): ("address", "@F.Log("),
}


def records(group, text, origin):
    entries = {}
    for hit in re.finditer(r"(?m)^test ([^ \n]+) \.\.\. (ok|FAILED|ignored.*)$", text):
        name, state = hit.groups()
        key = group + "::" + name
        require(key not in entries, "duplicate client " + key)
        entries[key] = dict(status=state, stream=str(origin), line=text.count("\n", 0, hit.start()) + 1)
    for hit in re.finditer(r"(?m)^thread '([^']+)' .*?panicked at tests[\\/](.+?\.rs):(\d+):(\d+):\n", text):
        key = group + "::" + hit[1]
        if key not in entries or entries[key]["status"] != "FAILED" or "first" in entries[key]:
            continue
        message = text[hit.end():].split("\n\n", 1)[0]
        source = hit[2].replace("\\", "/")
        pos = int(hit[3])
        category, clue = SITES.get((source, pos), ("blocked", ""))
        if clue not in message:
            category = "blocked"
        entries[key].update(first=dict(file=source, line=pos, column=int(hit[4]), message=message[:1200],
                                       stream_line=text.count("\n", 0, hit.start()) + 1),
                            review=category)
    return entries


def inventory(entries, path):
    fingerprint = sha256("\n".join(sorted(entries)).encode()).hexdigest()
    counts = {state: sum(r["status"] == state for r in entries.values()) for state in ("ok", "FAILED")}
    report = dict(expected=269, counts=counts, inventory=fingerprint, cases=entries)
    save(path, report)
    require(len(entries) == sum(counts.values()) == 269 and fingerprint == INVENTORY,
            f"incomplete or changed 269-case inventory {counts}, see {path}")
    return report


def read_raw(root, path):
    out, err = (root / "raw/clients" / name for name in ("stdout", "stderr"))
    groups = re.findall(r"Running tests[\\/](\w+)\.rs", err.read_text("utf8", errors="replace"))
    raw = out.read_text("utf8", errors="replace")
    sections = list(re.finditer(r"(?m)^running \d+ tests?$", raw))
    require(len(sections) == len(groups) and sorted(groups) == sorted(GROUPS), "missing or repeated Rust client")
    entries = {}
    for i, (group, hit) in enumerate(zip(groups, sections)):
        end = sections[i+1].start() if i+1 < len(sections) else len(raw)
        items = records(group, raw[hit.start():end], out)
        offset = raw.count("\n", 0, hit.start())
        for item in items.values():
            item["line"] += offset
            if "first" in item:
                item["first"]["stream_line"] += offset
        entries.update(items)
    return inventory(entries, path)
