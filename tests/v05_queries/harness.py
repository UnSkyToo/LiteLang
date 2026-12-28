"""No compiler or project helpers. Compare observable fields with hand-written expectations."""

from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess

OLD = Path(__file__).resolve().parents[1] / "fixtures" / "v04"
MAIN = "main.lite"
V2 = " --json-version 2"


def save(path, value):
    path.write_bytes((json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode())


def require(condition, reason):
    if not condition:
        raise AssertionError(reason)


def eq(actual, expected, label="value"):
    if actual != expected or type(actual) is not type(expected):
        raise AssertionError(f"{label}: expected {expected!r}, got {actual!r}")


def fields(actual, /, **expected):
    for key, value in expected.items():
        if isinstance(value, dict):
            fields(actual[key], **value)
        else:
            eq(actual[key], value, key)


def one(rows, **wanted):
    matches = [r for r in rows if all(r.get(k) == v for k, v in wanted.items())]
    eq(len(matches), 1, f"matches for {wanted}")
    return matches[0]


def site(start, end, file=MAIN):
    return dict(file=file, start=start, end=end)


def known(name):
    return dict(type=name, status="known")


def control(name):
    return (OLD / "controls" / (name + ".lite")).read_bytes()


def unique(pairs):
    require(len(dict(pairs)) == len(pairs), "duplicate JSON key")
    return dict(pairs)


def check_coverage(c, targets):
    """Counts are page-local. A merged gap may belong to several targets."""
    rows = c["blocked"]
    fields(c, targets=targets, blocked_returned=len(rows),
           blocked_omitted=c["blocked_total"] - len(rows))
    require(c["blocked_omitted"] >= 0, "negative coverage omission")
    if c["blocked_total"]:
        eq(c["complete"], False, "coverage with gaps")
    reasons = Counter(row["reason"] for row in rows)
    owners = Counter(target for row in rows for target in row.get("targets", []))
    for key, observed in (("blocked_by_reason", reasons), ("blocked_by_target", owners)):
        groups = c[key]
        require(isinstance(groups, dict) and observed.keys() <= groups.keys(),
                f"missing {key} summary for {observed}")
        for name, counts in groups.items():
            total = counts["total"]
            require(type(total) is int and total >= observed[name], f"{key}.{name}: {counts}")
            fields(counts, returned=observed[name], omitted=total - observed[name])
        if key == "blocked_by_reason":
            eq(sum(x["total"] for x in groups.values()), c["blocked_total"], key)
        else:
            require(groups.keys() <= set(targets), f"unselected target in {key}")
        if not c["blocked_omitted"]:
            eq({k: v["total"] for k, v in groups.items()}, dict(observed), key)


def semantic_fixes(code, fixes):
    require(isinstance(fixes, list), f"{code}: invalid fixes")
    if code == "E1002":
        require(fixes, "E1002 must explain the required choice")
    for fix in fixes:
        require(fix["applicability"] in ("suggested", "requires_context"),
                f"{code}: unsafe semantic fix")
        effects = fix["effects"]
        require(isinstance(effects, list) and effects and
                all(isinstance(effect, str) and effect.strip() for effect in effects),
                f"{code}: missing effects")
        if code == "E1002":
            fields(fix, applicability="requires_context")
            eq(fix.get("edits", []), [], "E1002 edits")


class Trial:
    def __init__(self, root, lite):
        self.root = root
        self.work = root / "work"
        self.work.mkdir(parents=True)
        self.lite = lite
        self.log = []
        self.metrics = {}
        self.before = {}

    def write(self, source, file=MAIN):
        path = self.work / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(source.encode() if isinstance(source, str) else source)
        return path

    def inputs(self):
        return {p.relative_to(self.work): p.read_bytes() for p in self.work.rglob("*")
                if p.is_file() and ".lite" not in p.relative_to(self.work).parts
                and p.suffix in (".lite", ".toml", ".json", ".txt")}

    def reproducer(self):
        if self.log:
            save(self.root / "repro.json", self.log[-1])
        for name, data in self.before.items():
            path = self.root / "repro" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)

    def execute(self, args, status, *, native=False, writes=False):
        self.before = self.inputs()
        command = [str(self.work / "main.exe" if native else self.lite), *args]
        # Save distinct input sets before edits so later cases cannot overwrite evidence.
        if not self.log or self.before != self.previous:
            self.previous = self.before
            self.revision = f"input-{len(self.log)+1:03}"
            for name, data in self.before.items():
                path = self.root / self.revision / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
        record = dict(argv=command, expected=status, cwd=str(self.work), inputs=self.revision)
        self.log.append(record)
        inventory = set(self.work.rglob("*"))
        result = subprocess.run(command, cwd=self.work, capture_output=True,
                                stdin=subprocess.DEVNULL, timeout=90)
        self.size = len(result.stdout)
        prefix = f"{len(self.log):03}"
        record.update(status=result.returncode, stdout_bytes=self.size, streams=prefix)
        for stream in ("stdout", "stderr"):
            (self.root / f"{prefix}.{stream}").write_bytes(getattr(result, stream))
        if not writes:
            if args[:1] != ["build"]:
                eq(set(self.work.rglob("*")) ^ inventory, set(), "file inventory changed")
            after = self.inputs()
            changed = [str(k) for k in self.before.keys() | after.keys()
                       if self.before.get(k) != after.get(k)]
            eq(changed, [], "unexpected changes")
        eq(result.returncode, status, f"exit for {args}")
        return result

    def text(self, cmd, status, *tokens):
        result = self.execute(cmd.split(), status)
        text = (result.stdout + result.stderr).decode()
        require(not text.lstrip().startswith("{"), "JSON returned for text query")
        for token in tokens:
            require(token in text, f"missing text evidence {token!r}")

    def cli(self, cmd, status=0, *, writes=False):
        args = cmd.split() + ["--json"]
        raw = self.execute(args, status, writes=writes).stdout
        require(raw.endswith(b"\n") and b"\r" not in raw, "expected UTF-8 JSON with LF")
        j = json.loads(raw.decode(), object_pairs_hook=unique)
        v2 = V2 in cmd or args[0] in ("type", "ownership", "explain") or "--intent fix" in cmd
        eq(j["version"], 2 if v2 else 1, "protocol")
        if "--max-bytes" in args and status != 2:
            limit = int(args[args.index("--max-bytes") + 1])
            require(len(raw) <= limit, f"{len(raw)} > {limit} bytes")
        if status == 2:
            require(j["diagnostics"], "tool error without diagnostic")
        elif v2:
            fields(j, command=args[0], ok=status == 0)
            for key in ("resolution", "page", "result", "selection", "diagnostics"):
                require(key in j, f"missing v2 {key}")
            if args[0] == "explain" and "--diagnostic" not in args:
                require(not j.get("snapshot"), "rule lookup invented a project")
                return j
            require(j["snapshot"] and j["targets"], "missing snapshot/targets")
            check_coverage(j["coverage"], j["targets"])
            for d in j["diagnostics"]:
                require(d["reason"] and d["diagnostic_ref"], "unidentified diagnostic")
                if d["code"] == "E1002" or d.get("phase") in ("type", "ownership", "name"):
                    semantic_fixes(d["code"], d["fixes"])
            r = j["result"]
            if "fixes" in r and "diagnostic" in r:
                semantic_fixes(r["diagnostic"]["code"], r["fixes"])
            for item in j["inputs"]:
                if not item.get("embedded"):
                    base = self.work
                    if "--project" in args:
                        base = (base / args[args.index("--project") + 1]).parent
                    path = base / item["file"]
                    if args[0] == "rename":
                        data = self.before[path.relative_to(self.work)]
                    else:
                        data = path.read_bytes()
                    eq(item["fingerprint"], "sha256:" + sha256(data).hexdigest(), item["file"])
        return j

    def native(self, code, output, instance=None):
        report = self.cli("build main.lite --no-gc --test-runtime")
        fields(report, ok=True, requires_gc=False, io=["stdout"] if output else [])
        if instance:
            fields(one(report["instances"], declaration="Pick"),
                   function_type_arguments=[instance], called=True)
        run = self.execute([], code, native=True)
        eq(run.stdout.replace(b"\r\n", b"\n"), output, "native stdout")
        require(re.fullmatch(rb"lite:alloc calls=\d+ live=0\r?\n", run.stderr),
                f"runtime probe: {run.stderr!r}")
