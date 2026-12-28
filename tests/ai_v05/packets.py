"""Compile read-only packets in independent directories before any participant runs."""
import json
from pathlib import Path
import subprocess

from ask import digest, serve
from tasks import TASKS, gaps, instruction, ranges, LIBS, RACE, RELATED

HERE = Path(__file__).resolve().parent
PROJECT = ["--project", "lite.toml", "--all-targets"]
ENTRY = "src/cmd/a/main.lite"
MANIFEST = '[project]\nname="rewrite"\nsource="src"\n[targets]\na="cmd.a"\nb="cmd.b"\n'


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        data = data.encode()
    if not isinstance(data, bytes):
        data = (json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode()
    with path.open("xb") as stream:
        stream.write(data)


def load(path):
    return json.loads(path.read_bytes())


def query(lite, root, kind, *extra, project=False, budget=None, codes=(0, 1)):
    cmd = [kind, *(PROJECT if project else ["main.lite"]), "--json", "--json-version", "2",
           "--no-gc", *extra]
    if budget:
        cmd += ["--max-bytes", str(budget)]
    p = subprocess.run([lite, *cmd], cwd=root, capture_output=True, input=b"", timeout=45)
    require(p.returncode in codes and not p.stderr, (cmd, p.returncode, p.stdout[:800], p.stderr[:300]))
    require(p.stdout.endswith(b"\n") and (not budget or len(p.stdout) <= budget), "invalid byte count")
    obj = json.loads(p.stdout)
    require(obj["version"] == 2, "expected JSON v2")
    return dict(command=cmd, exit=p.returncode, stdout=p.stdout.decode(), bytes=len(p.stdout)), obj


def project_files(source):
    return {"lite.toml": MANIFEST, ENTRY: source, "src/cmd/b/main.lite":
            "import first;\nint Main() { return first.Sum(); }\n",
            **{"src/" + name[:-5] + "/sum.lite": body for name, body in LIBS.items()}}


def materialize(root, files):
    for name, body in files.items():
        write(root / name, body)


def setup(task, folder):
    files = {"current": {"main.lite": task.source}}
    if task == TASKS["broken"]:
        files["related"] = {"main.lite": RELATED}
    elif task == TASKS["budget"]:
        files["gaps"] = {"main.lite": task.source + gaps(24)}
    elif task == TASKS["race"]:
        files = {"current": project_files(task.source), "old": project_files(RACE),
                 "before": {"main.lite": RACE + gaps(12), **LIBS},
                 "after": {"main.lite": task.source + gaps(12), **LIBS}}
    for name, bodies in files.items():
        materialize(folder / name, bodies)
    return files


def prepare(lite, root, key, arm):
    task = TASKS[key]
    public = root / "entry"
    private = root / "inputs"
    files = setup(task, private)
    records = {}
    allowed = {}
    budget = 4096 if key in ("budget", "race") else 8192
    focus = str(task.source.index(task.focus))
    selected = (["--file", ENTRY] if key == "race" else []) + ["--offset", focus]

    def packet(name, raw, source=0, cli=0, after=None):
        file = f"packets/{name}.txt"
        write(public / file, raw)
        allowed[name] = dict(file=file, sha256=digest(raw), json_bytes=cli, source_bytes=source)
        if after:
            allowed[name]["after"] = after

    def fetch(name, kind, *args, variant="current", pages=1, codes=(0, 1)):
        project = key == "race" and variant in ("old", "current")
        parent = None
        cursor = []
        first = None
        for _ in range(pages):
            record, result = query(lite, private / variant, kind, *args, *cursor,
                                   budget=budget, project=project, codes=codes)
            if first is None:
                first = result
            records[name] = dict(variant=variant, **record)
            raw = record["stdout"].encode()
            packet(name, raw, cli=len(raw), after=parent)
            if not result.get("page", {}).get("next_cursor"):
                break
            parent = name
            name = "next-" + name
            cursor = ["--cursor", result["page"]["next_cursor"]]
        return first

    start = fetch(task.start, task.start, pages=2)
    fetch("check" if task.start == "api" else "api", "check" if task.start == "api" else "api", pages=2)
    if arm == "plus":
        fetch("type", "type", *selected, "--why", pages=2)
        fetch("ownership", "ownership", *selected, pages=2)
        if start["diagnostics"]:
            ref = start["diagnostics"][0]["diagnostic_ref"]
            fetch("explain", "explain", "--diagnostic", ref, pages=2)
            fetch("fix-context", "context", "--intent", "fix", "--diagnostic", ref, pages=2)
        if key == "interface":
            fetch("signature", "context", "--intent", "change-signature", "--offset",
                  str(task.source.index("Report(")), pages=2)
    if key == "broken":
        packet("read-related", RELATED.encode(), source=len(RELATED.encode()))
        fetch("related", "check", variant="related", codes=(1,))
        if arm == "plus":
            fetch("related-type", "type", *selected, "--why", variant="related", codes=(1,))
    if key == "budget":
        if arm == "plus":
            fetch("gaps", "type", *selected, "--why", variant="gaps", pages=3, codes=(1,))
        else:
            fetch("gaps", "check", variant="gaps", pages=3, codes=(1,))
        require("next-gaps" in allowed, "secondary input did not paginate")
    if key == "race":
        fetch("old-plan", "rename", *selected, "--to", "Add", "--allow-public", variant="old", codes=(0,))
        fetch("old-check", "check", variant="before", codes=(1,))
        fetch("current-check", "check", variant="after", codes=(1,))
        if arm == "plus":
            fetch("binding", "definition", *selected, codes=(0,))
    slots = {s: dict(span=span, text=task.slots[s]) for s, span in ranges(task).items()}
    intro = instruction(task, allowed) + f"\n{task.source}\n" + json.dumps(slots, ensure_ascii=False)
    intro += f"\n{task.start} (exit {records[task.start]['exit']}, JSON v2, max {budget} bytes)\n"
    initial = records[task.start]["stdout"].encode()
    packet("start", intro.encode() + initial, len(task.source.encode()), len(initial))
    write(public / "ask.py", (HERE / "ask.py").read_bytes())
    write(public / "allowed.json", allowed)
    write(root / "record.json", dict(key=key, arm=arm, allowed=allowed, records=records, files=files))


def interaction(root, record):
    public = root / "entry"
    require(load(public / "allowed.json") == record["allowed"], "changed allowlist")
    events = [json.loads(row) for row in (public / "reads.jsonl").read_bytes().splitlines()]
    require(events and events[0]["argv"] == ["start"], "no initial read")
    for index, event in enumerate(events):
        raw, code, item = serve(public, event["argv"], events[:index])
        require(event["seq"] == index + 1 and event["exit"] == code and
                (event["sha256"], event["bytes"]) == (digest(raw), len(raw)) and
                all(event[k] == item.get(k, 0) for k in ("json_bytes", "source_bytes")),
                f"changed read {index + 1}")
    records = record["records"]
    counts = {k: sum(e[k] for e in events) for k in ("bytes", "json_bytes", "source_bytes")}
    actions = [e["argv"][0] for e in events if not e["exit"]]
    checks = sum(records[a]["command"][0] == "check" and "--cursor" not in records[a]["command"]
                 for a in actions if a in records)
    return dict(events=events, first_bytes=events[0]["bytes"], extra_reads=events[1:],
                extra_bytes=counts["bytes"] - events[0]["bytes"],
                check_rounds=checks + actions.count("start") * (TASKS[record["key"]].start == "check"),
                denied=sum(bool(e["exit"]) for e in events), **counts)
