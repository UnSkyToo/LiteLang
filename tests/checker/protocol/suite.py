"""Input inventory for the two black boxes. No expected data enters the run directory."""

from collections import defaultdict
from dataclasses import dataclass, field
import json
from pathlib import Path
import re
import tomllib

from heldout.cases import cases, span
from .verify import Inputs, require, decode, fields, unique_object, reject_number, RANK, LOCATION


HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[1]
WORK = ROOT / "target/v06/events/checker-tests"
LEGACY = ROOT / "tests/fixtures/v04/selfhost/lite.toml"
IMPORT = re.compile(rb"(?m)^[ \t]*import[ \t]+([a-zA-Z0-9_.]+)\b")


@dataclass
class Case:
    name: str
    files: dict
    args: list
    inputs: Inputs | None
    expected: list = field(default_factory=list)
    metadata: dict = field(default_factory=dict)
    group: str = ""

    @property
    def exit_code(self):
        if self.inputs is None:
            return 2
        return int(self.expected[-1]["status"] == "error")


def inventory(files, roots, prefix=""):
    """All suite programs use top-level line-initial imports."""
    modules = {}
    members = defaultdict(list)
    sources = {}
    for path, data in files.items():
        if not path.endswith(".lite"):
            continue
        p = Path(path).relative_to(prefix)
        mod = ".".join(p.parent.parts) if prefix else p.stem
        modules[path] = mod
        members[mod].append(path)
        sources[path] = data
    for path in (ROOT / "std").glob("*.lite"):
        mod = "std." + path.stem
        modules[mod] = mod
        sources[mod] = path.read_bytes()
        members[mod].append(mod)
    targets = {}
    for target, root in roots.items():
        reachable = set()
        todo = [root]
        while todo:
            mod = todo.pop()
            require(mod in members, f"missing fixture module {mod}")
            for path in members[mod]:
                if path not in reachable:
                    reachable.add(path)
                    todo.extend(s.decode() for s in IMPORT.findall(sources[path].removeprefix(b"\xef\xbb\xbf")))
        targets[target] = reachable
    return Inputs(sources, modules, targets)


def summary(error=False):
    return dict(event="Summary", status="error" if error else "ok", truncated=False)


def patterns(path):
    with path.open("rb") as f:
        return [decode(line) for line in f]


def project_cases(manifest, group, names):
    base = manifest.parent
    raw = manifest.read_bytes()
    config = tomllib.loads(raw.decode("utf-8-sig"))
    prefix = config["project"]["source"]
    require(all(re.fullmatch("[a-z][a-z0-9_]*", part) for part in prefix.split("/")), "bad source root")
    roots = config["targets"]
    require(roots == {name: "cmd." + name for name in names}, f"{group} needs exactly {names}, got {roots}")
    files = {"lite.toml": raw}
    for p in (base / prefix).rglob("*.lite"):
        require(p.resolve().is_relative_to(base.resolve()), f"source outside fixture: {p}")
        files[p.relative_to(base).as_posix()] = p.read_bytes()
    for name in [*sorted(names), "all"]:
        selection = roots if name == "all" else {name: roots[name]}
        args = ["--project", "lite.toml"]
        args += ["--all-targets"] if name == "all" else ["--target", name]
        yield Case(group + "-" + name, files, args + ["--no-gc"],
                   inventory(files, selection, prefix), [summary()], group=group)


def file_cases():
    hand = HERE / "hand"
    manifest = patterns(hand / "cases.jsonl")
    ids = [r["id"] for r in manifest]
    require(len(ids) == len(set(ids)), "duplicate hand id")
    require(set(ids) == {p.name for p in hand.iterdir() if p.is_dir()}, "unregistered or missing hand case")
    for meta in manifest:
        folder = hand / meta["id"]
        files = {p.name: p.read_bytes() for p in folder.glob("*.lite")}
        args = ["main.lite"] + ([] if meta.get("gc") else ["--no-gc"])
        if meta.get("library"):
            args.append("--library")
        expected = patterns(folder / "expected.jsonl")
        require(expected[-1]["status"] == ("ok" if "run" in meta else "error"), f"{folder} status")
        yield Case("hand-" + meta["id"], files, args, inventory(files, {"main": "main"}), expected, meta)
    for name, src, expected, metadata in cases():
        files = {"main.lite": src}
        expected.append(summary(any(p["event"] == "Diagnostic" for p in expected)))
        yield Case("heldout-" + name, files, ["main.lite", "--no-gc"],
                   inventory(files, {"main": "main"}), expected, metadata)

    src = b"pub enum Ticket { Open, Closed(int) }\npub int Fee() { return 3; }\n"
    files = {"main.lite": src}
    inputs = inventory(files, {"main": "main"})
    variants = [dict(event="Declaration", **span(src, name), kind="variant", name=name,
                     type="Ticket", payload=payload) for name, payload in (("Open", ""), ("Closed", "int"))]
    yield Case("library-enum", files, ["main.lite", "--no-gc", "--library"], inputs,
               [*variants, dict(event="Instance", **span(src, "Fee")),
                dict(event="Effects", **span(src, "Fee"), requires_gc=False, status="known"), summary()])
    yield Case("file-no-main", files, ["main.lite", "--no-gc"], inputs,
               [*variants, dict(event="Diagnostic", code="E0102"), summary(True)])


def negative_cases():
    manifest = b'[project]\nname="test"\nsource="src"\n[targets]\none="one"\ntwo="two"\n'
    source = b"int Main() { return 1; }\n"
    files = {"lite.toml": manifest, "src/one/main.lite": source, "src/two/main.lite": source}
    for name, flags in [("ambiguous", []), ("unknown", ["--target", "One"]),
                        ("project-library", ["--target", "one", "--library"]),
                        ("conflict", ["--all-targets", "--target", "two"])]:
        yield Case("usage-" + name, files, ["--project", "lite.toml", *flags], None)
    yield Case("usage-invalid", {"lite.toml": b"[targets]\nbad = "},
               ["--project", "lite.toml", "--all-targets"], None)
    yield Case("usage-missing", {}, ["missing.lite"], None)
    yield Case("usage-option", {"main.lite": source}, ["main.lite", "--invalid"], None)


def unused_error_cases():
    """A04. The unused definition fails while the valid call and its edge remain available."""
    src = (b"int Healthy(int n) { return n; }\n"
           b"int Unused() { return true; }\n"
           b"int Main() { return Healthy(42); }\n")
    expected = [
        dict(event="Body", declaration=span(src, "Healthy"), status="known"),
        dict(event="Body", declaration=span(src, "Unused"), status="error"),
        dict(event="Body", declaration=span(src, "Main"), status="known"),
        dict(event="Expression", **span(src, "true"), role="return", type="bool", expected="int", status="error"),
        dict(event="Call", **span(src, "Healthy(42)"), valid=True, result_type="int"),
        dict(event="CallEdge", **span(src, "Healthy(42)"), caller=span(src, "Main"),
             declaration=span(src, "Healthy"), kind="direct"),
        dict(event="Diagnostic", **span(src, "true"), code="E0104"),
        dict(summary(True), errors=1, blocked=0),
    ]
    stale = {"events.jsonl": b'{"event":"Summary","status":"ok"}\n',
             ".lite/main/program.ll": b"define i32 @main() { ret i32 0 }\n",
             "main.exe": b"MZ stale"}
    for name, other in (("clean", {}), ("stale", stale)):
        files = {"main.lite": src, **other}
        yield Case("unused-error-" + name, files, ["main.lite", "--no-gc"],
                   inventory(files, {"main": "main"}), expected,
                   {"absent": [dict(event="Instance", **span(src, "Unused"))]})


def integration_cases(folder=HERE / "integration"):
    intent = json.loads((folder / "intent.json").read_text(encoding="utf-8"),
                        object_pairs_hook=unique_object, parse_float=reject_number, parse_constant=reject_number)
    require(type(intent) is dict and intent, "missing integration intent")
    paths = {p.stem: p for p in folder.glob("*.lite")}
    require(intent.keys() == paths.keys(), f"integration source/intent mismatch: {intent.keys() ^ paths.keys()}")
    for name, entry in intent.items():
        fields(entry, {"check", "exit"})
        check, native = entry["check"], entry["exit"]
        require(type(check) is int and check in (0, 1), f"invalid check intent: {name}")
        require((native is None if check else type(native) is int), f"inconsistent native intent: {name}")
        files = {"main.lite": paths[name].read_bytes()}
        metadata = {"source": paths[name].name, "intent": entry}
        if check:
            metadata["cause"] = "semantic rejection"
        yield Case("integration-" + name, files, ["main.lite", "--no-gc"],
                   inventory(files, {"main": "main"}), [summary(bool(check))], metadata)


def integration_stats(records):
    """Check exit agreement is distinct from full event conformance and native execution."""
    result = {}
    for status, key in ((0, "positive"), (1, "negative")):
        selected = [c for c in records if c["case"].startswith("integration-") and c["expected_exit"] == status]
        result[key] = dict(total=len(selected), passed=sum(c["ok"] for c in selected),
                           compared=sum("main" in c["compared"] for c in selected),
                           failed=[c["case"] for c in selected if not c["ok"]])
        for side in ("checker", "reference"):
            result[key][side + "_check_matched"] = sum(
                c["sides"][side]["runs"].get("detail", {}).get("exit") == status for c in selected)
    return result


def check_inventory(suite):
    require(len(suite) == len({c.name for c in suite}), "duplicate case")
    for case in suite:
        require(re.fullmatch("[a-zA-Z0-9_-]+", case.name), "invalid case name")
        if case.inputs is None:
            continue
        require(case.expected[-1]["event"] == "Summary", case.name)
        require(all(p["event"] in RANK for p in case.expected[:-1]), case.name)
        for p in case.expected + case.metadata.get("absent", []):
            require(not set(k for k in p if k.startswith("$")) - {"$within", "$execution"}, case.name)
            if LOCATION <= p.keys():
                case.inputs.span(p, case.inputs.targets, nested=False, point=True)


def suite_for(project):
    old = ["lexer", "parser", "resolver"]
    suite = [*file_cases(), *integration_cases(), *negative_cases(), *unused_error_cases(),
             *project_cases(LEGACY, "v04", old),
             *project_cases(project, "selfhost", old + ["checker", "native", "lite"])]
    check_inventory(suite)
    return suite
