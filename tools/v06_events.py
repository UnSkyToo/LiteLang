"""Audit A04/A33 evidence. Run with python -I from a checkout, Python 3.11+.

--baseline target/v06/baseline.zip checks the original reports and replays the
released resolver/checker against 2bbf492. Add --reports DIR to audit a full
rerun of the frozen suites. --reports DIR alone audits the live five targets.
--inventory only computes the required corpus sizes, never passes an audit.
"""
import argparse
import base64
from collections import Counter
import gzip
from hashlib import file_digest, sha256
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import zipfile
import zlib


ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
OLD = DIST / "reports-0.5.0"
WORK = ROOT / "target/v06/events"
REV = "2bbf49278dbd1ea74c31f2c3a87fa918c3d50221"
TREE = "8a3b3f3bde750497b604ffd6e3e973c8c7168ea7a3c505b45d281c745630ed87"
BASELINE = "6cc11699c8253112fa8d60dbdbd214558898b144d78ed1952748bc64606adf6c"
TARGETS = ("lexer", "parser", "resolver", "checker", "native", "lite")
HISTORY = dict(zip(TARGETS[:4], (959, 300, 73, 197)))
REPORT = {k: ("" if k == "lexer" else k + "-") + "conformance.json" for k in HISTORY}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(data):
    return sha256(data).hexdigest()


def fingerprint(path):
    with path.open("rb") as f:
        return dict(bytes=path.stat().st_size, sha256=file_digest(f, "sha256").hexdigest())


def source(name):
    return name.endswith(".lite") and name.startswith(("selfhost/src/", "std/"))


def frozen(path):
    with zipfile.ZipFile(path) as z:
        require(z.comment.decode() == REV, "expected git archive of " + REV)
        # Ignore ZIP timestamps and compression settings. Pin every member, including old assertions.
        tree = sha256()
        files = {}
        for item in z.infolist():
            if not item.is_dir():
                data = z.read(item)
                tree.update(item.filename.encode() + b"\0" + sha256(data).digest())
                if source(item.filename) or item.filename == "selfhost/lite.toml":
                    files[item.filename] = data
        require(tree.hexdigest() == TREE, "changed 2bbf492 archive contents")
    baseline = (OLD / "baseline.json").read_bytes()
    require(digest(baseline) == BASELINE, "changed v0.5.0 release record")
    info = json.loads(baseline)
    for folder, key in ((OLD, "reports"), (DIST, "archives")):
        for name, expected in info[key].items():
            require(fingerprint(folder / name) == expected, f"changed {name}")
    totals = [sum(int(n) for n in re.findall(r"test result: ok\. (\d+) passed", "\n".join(c["stdout"])))
              for c in info["checks"] if c["args"][0] == "test" and c["exit"] == 0]
    require(totals == [549, 628], f"historical Cargo totals: {totals}")
    with zipfile.ZipFile(DIST / "lite-0.5.0-windows-x64.zip") as z:
        require(all(z.read(name) == data for name, data in files.items()), "kit differs from 2bbf492")
    return files


def live():
    return {p.relative_to(ROOT).as_posix(): p.read_bytes()
            for folder in ("selfhost/src", "std") for p in (ROOT / folder).rglob("*.lite")} | {
                "selfhost/lite.toml": (ROOT / "selfhost/lite.toml").read_bytes()}


def index(report, stage):
    key = "case" if stage == "checker" else "name"
    cases = {r[key]: r for r in report["cases"]}
    require(len(cases) == len(report["cases"]) == report["total"], f"{stage}: missing or duplicate cases")
    require(report["ok"] is True and not report.get("selected") and report.get("complete", True)
            and (report["failed"] == 0 if stage == "lexer" else report["passed"] == len(cases)),
            f"{stage}: incomplete or failed suite")
    for name, row in cases.items():
        if stage == "checker":
            require(set(row["sides"]) == {"checker", "reference"} and
                    all(not item["errors"] and not item["unverified"] for item in (row, *row["sides"].values())),
                    f"{stage}: unverified {name}")
        passed = not row["failures"] if stage == "lexer" else row["ok"] is True and not row.get("failures")
        require(passed, f"{stage}: {name}")
    return cases


def expected_cases(stage, files, historical):
    old = index(json.loads((OLD / REPORT[stage]).read_bytes()), stage)
    require(len(old) == HISTORY[stage], f"{stage}: wrong frozen total")
    names = set(old)
    if historical:
        return names
    if stage in ("lexer", "parser"):
        # A renamed source still has to be covered, and the unchanged corpus must remain intact.
        return {n for n in names if not source(n)} | {n for n in files if source(n)}
    names.add("selfhost-native")
    names.add("selfhost-lite")
    return names | ({"v06-stdlib"} if stage == "resolver" else {"unused-error-clean", "unused-error-stale"})


def frozen_results(stage, row):
    """Compare reruns using the fields the original harness retained across directories."""
    sides = (stage, "reference")
    if stage == "lexer":
        return row["stdin"], [row.get(s, {}).get("stdout") for s in sides]
    if stage == "parser":
        return row["sha256"], [row[s].get("summary") for s in sides]
    if stage == "resolver":
        return row["files"], [row["runs"][s]["direct"]["stdout"] for s in sides]
    return row["sources"], [row["sides"][s]["runs"][m]["stdout"]["sha256"]
                            for s in sides for m in ("detail", "count")]


def unpack(value):
    if isinstance(value, str):
        return value.encode()
    data = zlib.decompress(base64.b64decode(value["zlib_base64"], validate=True))
    require(len(data) == value["size"], "incorrect source length")
    return data


def site(row, target):
    return target, row["file"], row["start"], row["end"], row["role"]


def bindings(lines, expected, targets, phase, summary):
    """Index by raw byte span, role and target. Count merged and expanded facts separately."""
    h = sha256()
    sites = set()
    counts = Counter()
    files = {t: set() for t in targets}
    end = None
    for i, line in enumerate(lines, 1):
        h.update(line)
        require(end is None and line.endswith(b"\n") and b"\r" not in line, f"{phase} line {i}: framing")
        row = json.loads(line)
        event = row["event"]
        if event == "Summary":
            end = row
            continue
        counts[event] += 1
        selected = row["targets"]
        require(selected and sorted(set(selected)) == selected and set(selected) <= targets,
                f"{phase} line {i}: target coverage")
        if event == "Module":
            for target in selected:
                files[target].update(row["files"])
        if event == "Use" and row["state"] == "deferred":
            require(row["reason"] == "receiver_type", f"unexpected deferral at {i}")
            counts["deferred"] += 1
        elif event == "Binding":
            require(row["status"] == "known" and row["reason"] == ""
                    and (row["declaration"] is not None or len(row["contracts"]) > 1),
                    f"unresolved binding at {i}")
        else:
            continue
        for target in selected:
            key = site(row, target)
            require(key not in sites, f"duplicate {key}")
            sites.add(key)
    require(h.hexdigest() == expected, f"{phase}: changed raw evidence")
    require(end is not None and end == summary and end["version"] == 1 and end["phase"] == phase and end["status"] == "ok"
            and not end["errors"] and not end["truncated"], f"{phase}: invalid summary")
    if phase == "check":
        require(end["targets"] == sorted(targets) and not end["blocked"]
                and counts == Counter(end["counts"]), "type summary disagrees with detail")
    else:
        for event, field in (("Module", "modules"), ("Scope", "scopes"), ("Declaration", "declarations"),
                             ("Use", "uses"), ("deferred", "deferred")):
            require(counts[event] == end[field], f"names summary disagrees on {field}")
    return sites, {t: sorted(v) for t, v in files.items()}


def agree(expected, actual, label):
    if expected != actual:
        raise ValueError(f"{label}: missing {min(expected - actual, default=None)}, "
                         f"extra {min(actual - expected, default=None)}")


def replay(work, files, targets, log):
    """Fresh processes from the pinned samples ZIP. Historical reference digests stay separate."""
    with zipfile.ZipFile(DIST / "lite-samples-0.5.0-windows-x64.zip") as z:
        for role in ("resolver", "checker"):
            (work / (role + ".exe")).write_bytes(z.read(role + ".exe"))
    for name, data in files.items():
        if name.startswith("selfhost/"):
            path = work / name.removeprefix("selfhost/")
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(data)
    for t in [*targets, "all"]:
        selection = ["--all-targets"] if t == "all" else ["--target", t]
        for role, extra in (("resolver", []), ("checker", ["--no-gc"]),
                            ("checker", ["--no-gc", "--count-only"])):
            args = [str(work / (role + ".exe")), "--project", "lite.toml", *selection, *extra]
            name = t + "-" + role + ("-count" if len(extra) == 2 else "")
            output = work / (name + ".jsonl")
            with output.open("wb") as out, output.with_suffix(".err").open("wb") as err:
                p = subprocess.run(args, cwd=work, stdin=subprocess.DEVNULL, stdout=out, stderr=err, timeout=180)
            log[name] = dict(argv=args, exit=p.returncode, stdout=fingerprint(output))
            require(p.returncode == 0 and not output.with_suffix(".err").stat().st_size, f"replay failed: {name}")


def audit_targets(names, types, raw, targets, sources, evidence, work=None):
    summary, singles = {}, set()
    for target in [*targets, "all"]:
        group = set(targets) if target == "all" else {target}
        name = "selfhost-" + target
        n, c = names[name], types[name]
        require(n["files"] == c["sources"] == sources, f"{target}: changed project inputs")
        compared = sorted(group)
        if target == "all":
            compared += [f"{side} single/all {t}" for side in ("checker", "reference") for t in sorted(group)]
        require(c["compared"] == compared, f"{target}: missing checker comparisons")
        for side in ("resolver", "reference"):
            trials = n["runs"][side]
            require(all(trials[m]["exit"] == 0 and not trials[m]["stderr_bytes"] and not trials[m].get("failure")
                        for m in ("direct", "relocated"))
                    and trials["direct"]["stdout"] == trials["relocated"]["stdout"],
                    f"{target}/{side}: unstable name output or exit")
        nr = n["runs"]["resolver"]["direct"]
        if work:
            name_bytes = (work / f"{target}-resolver.jsonl").read_bytes()
        else:
            name_bytes = zlib.decompress(base64.b64decode(raw[nr["stdout"]], validate=True))
        deferred, reached = bindings(io.BytesIO(name_bytes), nr["stdout"], group, "names", nr["summary"])
        require(reached == c["reachable"], f"{target}: different module coverage")
        if target == "all":
            agree(singles, deferred, "name single/all")
            agree(set(sources) - {"lite.toml"}, {p for paths in reached.values() for p in paths
                                                if p.startswith("src/")}, "source coverage")
        else:
            singles.update(deferred)
        for side in ("checker", "reference"):
            data = c["sides"][side]
            runs = data["runs"]
            detail, count = runs["detail"], runs["count"]
            check = detail["summary"]
            require(all(runs[m]["exit"] == 0 and not runs[m]["stderr"]["bytes"]
                        for m in ("detail", "count", "repeat", "reverse"))
                    and detail["stdout"] == runs["repeat"]["stdout"] == runs["reverse"]["stdout"]
                    and check == count["summary"] and check["files"] == nr["summary"]["files"],
                    f"{target}/{side}: unstable output, summary or exit")
            if work and side == "reference":
                # The original release includes the reference report and wire hashes, not its executable.
                continue
            if work:
                stream = (work / f"{target}-checker.jsonl").open("rb")
                count_bytes = (work / f"{target}-checker-count.jsonl").read_bytes()
            else:
                folder = evidence / name / side
                count_bytes = gzip.decompress((folder / count["stdout"]["file"]).read_bytes())
                stream = gzip.open(folder / detail["stdout"]["file"], "rb")
            with stream:
                completed, _ = bindings(stream, detail["stdout"]["sha256"], group, "check", check)
            require(digest(count_bytes) == count["stdout"]["sha256"] and json.loads(count_bytes) == check,
                    f"{target}/{side}: wrong count stream")
            agree(deferred, completed, f"{target}/{side} deferred vs Binding")
        summary[target] = dict(files=nr["summary"]["files"], deferred=nr["summary"]["deferred"],
                               expanded=len(deferred), **c["sides"]["checker"]["runs"]["detail"]["summary"]["counts"])
    return summary


def audit(args, result):
    historical = args.baseline is not None
    files = frozen(args.baseline) if historical else live()
    if historical:
        result["history"] = dict(archive=fingerprint(args.baseline), tree_sha256=TREE, release_sha256=BASELINE,
                                 recorded_cargo=dict(regular=549, additional_native=79),
                                 mode="frozen suite reports" if args.reports else "sample resolver/checker replay")
    targets = TARGETS[:4] if historical else TARGETS
    manifest = tomllib.loads(files["selfhost/lite.toml"].decode("utf-8-sig"))
    require(manifest["targets"] == {t: "cmd." + t for t in targets}, "wrong selfhost targets")
    sources = {k.removeprefix("selfhost/"): digest(v) for k, v in files.items() if k.startswith("selfhost/")}
    std = {Path(k).name: digest(v) for k, v in files.items() if k.startswith("std/")}
    result.update(snapshot=REV if historical else "live", sources=sources, standard_library=std,
                  source_files=len(sources) - 1, source_bytes=sum(len(v) for k, v in files.items()
                                                                if k.startswith("selfhost/src/")),
                  reports={}, totals={})
    for stage, filename in REPORT.items():
        expected = expected_cases(stage, files, historical)
        result["totals"][stage] = len(expected)
        if args.inventory:
            continue
        path = (args.reports or OLD) / filename
        data = path.read_bytes()
        report = json.loads(data)
        cases = index(report, stage)
        agree(expected, cases.keys(), stage)
        if historical and args.reports:
            old = index(json.loads((OLD / filename).read_bytes()), stage)
            for name, row in old.items():
                require(frozen_results(stage, row) == frozen_results(stage, cases[name]),
                        f"{stage}: historical input or result drift in {name}")
        result["reports"][filename] = dict(bytes=len(data), sha256=digest(data))
        del data
        if stage in ("lexer", "parser"):
            for k, data in files.items():
                if source(k):
                    actual = digest(unpack(cases[k]["stdin"])) if stage == "lexer" else cases[k]["sha256"]
                    require(actual == digest(data), f"{stage}: stale {k}")
        elif stage == "resolver":
            require(report["standard_library"] == {"std." + Path(k).stem: h for k, h in std.items()},
                    "resolver standard library drift")
            names, raw = cases, report["zlib_base64"]
        else:
            require(report["standard_library"] == std, "checker standard library drift")
    if args.inventory:
        return
    work = None
    if historical and not args.reports:
        WORK.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix="replay-", dir=WORK))
        result.update(evidence=str(work), replay={})
        replay(work, files, targets, result["replay"])
    result["targets"] = audit_targets(names, cases, raw, targets, sources, Path(report["evidence"]), work)
    if historical:
        merged = result["targets"]["all"]
        require((result["source_files"], result["source_bytes"], merged["files"], merged["deferred"],
                 merged["Binding"]) == (67, 575961, 73, 9747, 9747), "wrong frozen totals")
    result["ok"] = True


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--baseline", type=Path)
    cli.add_argument("--reports", type=Path)
    cli.add_argument("--inventory", action="store_true")
    cli.add_argument("--out", type=Path)
    args = cli.parse_args()
    if not args.inventory and (not args.out or not (args.baseline or args.reports)):
        cli.error("supply --out and --reports or --baseline")
    result = dict(ok=False, inventory=args.inventory, argv=sys.argv)
    try:
        audit(args, result)
    except (ValueError, KeyError, TypeError, OSError, EOFError, zlib.error, zipfile.BadZipFile,
            subprocess.SubprocessError) as exc:
        result["error"] = str(exc)
    if args.out:
        args.out.parent.mkdir(exist_ok=True, parents=True)
        args.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf8", newline="\n")
    print(json.dumps({k: v for k, v in result.items() if k in
                      ("ok", "inventory", "totals", "source_files", "source_bytes", "targets", "error")}))
    return int("error" in result)


if __name__ == "__main__":
    sys.exit(main())
