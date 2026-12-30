"""Fail closed on an incomplete release, including a mixture of individually valid stages."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from archives import (ROOT, KIT, SAMPLES, TARGETS, REPORTS, VERSION, PROGRAMS, docs, verify_zip, kit_files,
                      sample_programs, confirm, compare, digest, save, verify_stage, describe_file,
                      read_json, member, require, unique, regular)

DIST = ROOT / "dist"
ALL = {f"A{i:02}" for i in range(1, 37)}
EXPERIMENTS = {"X01", "X02", "X03"}
STAGES = ("C1", "C2", "C3", "Replay", "First", "Second", "Restore", "Unpack", "Next")
SHARED = ("public", "numeric", "vo", "vx", "matrix", "history", "protocol", "language", "hand",
          "abi", "maintenance", "diff", "variant", "controls", "equivalent")
CLIENT_DELTA = {"version", "definition", "view-definition", "sum-definition", "roots", "diamond",
                "environment", "dispatch", "capture", "handoff", "callback-return", "address"}


def historical():
    docs.check_history()
    sha = {
        "reports-0.6.0/delivery.json": "16273191a9e9d3a9c71d760d346c84203d1f36e2ab2938c7781472853aa0b69f",
        "lite-0.6.0-windows-x64.zip": "f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c",
        "lite-samples-0.6.0-windows-x64.zip": "bc99eb7bcae4ddfd0e0821f3107be7d207c2f28acd75c08f7cdfbf89dcaf7409",
    }
    for name, value in sha.items():
        require(digest(member(DIST, name)) == value, "historical drift " + name)
    return sha


def review_checks(path, fingerprint, binary):
    rows = [json.loads(line, object_pairs_hook=unique) for line in path.read_bytes().splitlines()]
    require(rows and all(r["exit"] == 0 for r in rows), "failed verification command")
    args = [r["args"] for r in rows if r["tool"] == "cargo"]
    for required in ("fmt --all -- --check", "clippy --locked --all-targets -- -D warnings", "test --locked",
                     "test --locked --all-targets -- --include-ignored", "build --locked --bins --release"):
        require(args.count(required.split()) == 1, "missing or repeated cargo " + required)
    runs = [Path(arg) for r in rows for arg in r["args"] if arg.endswith((".ps1", ".py"))]
    paths = ["tools/history_v04.py", "tools/embed_std.py", "tests/toolchain06/run.ps1", "tests/v04_provider/check.py",
             "tools/v07/g/smoke.py", "tests/v03_protocol/test_conformance.py", "tests/v04_protocol/test_conformance.py",
             "tests/checker/bench/test_bench.py", "tests/ai_v05/test_protocol.py", "tools/checker_hand.py",
             "tools/conformance.py", "tools/parser_conformance.py", "tools/resolver_conformance.py",
             "tools/checker_conformance.py", "tools/v06_events.py"]
    paths += ["runtime/tests/" + name + ".ps1" for name in ("run", "table", "platform", "process", "write")]
    paths += [f"tests/v06/{name}/test_{name}.py" for name in ("delivery", "events", "diff", "bootstrap", "measure")]
    for name in paths:
        require(ROOT / name in runs, f"missing check {name}")
    require(any("-RebuildRuntime" in r["args"] for r in rows), "missing runtime rebuild")
    snapshots = [json.loads(r["stdout"][0])["repository"]["sources_sha256"] for r in rows
                 if str(ROOT / "tools/check_delivery.py") in r["args"] and "--packages" not in r["args"]]
    require(snapshots == [fingerprint, fingerprint], "source changed during verification")
    for exe in ("native", "lite"):
        present = [r for r in rows if Path(r["tool"]).name == exe + ".exe" and r["args"] == ["--version"]]
        require(len(present) == 1 and present[0]["stdout"] == [exe + " " + VERSION]
                and digest(Path(present[0]["tool"])) == binary[exe + ".exe"], "wrong compiler " + exe)
    summaries = {}
    for r in rows:
        if Path(r["tool"]).name == "checker.exe" and "--count-only" in r["args"]:
            require(digest(Path(r["tool"])) == binary["checker.exe"], "wrong checker")
            key = "all" if "--all-targets" in r["args"] else r["args"][r["args"].index("--target") + 1]
            require(key not in summaries and len(r["stdout"]) == 1, f"duplicate checker {key}")
            result = json.loads(r["stdout"][0], object_pairs_hook=unique)
            require(result["targets"] == (sorted(TARGETS) if key == "all" else [key]) and
                    result["status"] == "ok" and result["errors"] == result["blocked"] == 0 and
                    not result["truncated"], f"invalid checker summary {key}")
            summaries[key] = result
    require(set(summaries) == {*TARGETS, "all"}, "missing coverage")
    return summaries


def clients(original, equivalent):
    # Keep the old raw verdict separate. A difference outside the recorded
    # migration boundaries is always a blocker, even if the second run passes.
    origin = original.parent
    check = read_json(origin / "clients.json")
    before = check["cases"]
    after = read_json(equivalent.parent / "comparison.json")
    require(after["separate"] == {"ok": 269, "FAILED": 0} and
            Path(after["raw_directory"]) == origin and after["original"] == check["counts"],
            "client run pairing")
    require(len(before) == 269 and set(before) == set(after["cases"]), "missing frozen client")
    delta = {}
    for name, result in before.items():
        pair = after["cases"][name]
        require(pair["original"] == result and pair["separate"]["status"] == "ok", name)
        if result["status"] != "ok":
            require(result["status"] == "FAILED" and result.get("review") in CLIENT_DELTA,
                    "unresolved client failure " + name)
            delta[name] = result["review"]
    return dict(original=check["counts"], independent=after["separate"], first_differences=delta)


def language_cases(original, independent, stage, source, binary):
    """Require all twelve executions and a second, independently bound hand pass.

    The old check stops at a literal symbol-name regex before its runtime check.
    No other error, including a cleanup failure, qualifies for this comparison.
    """
    raw = read_json(original)
    rows = {row["name"]: row for row in raw["steps"]}
    expected = {f"{exe}-{mode}-{style}" for exe in ("lite", "native")
                for mode in ("dev", "release", "size") for style in ("plain", "probe")}
    require(len(rows) == len(raw["steps"]) and set(rows) == expected | {
        "freeze", "schedule", "checker-hand", "diagnostics", "identities"}, "language inventory")
    require(all(r["status"] == "passed" for k, r in rows.items() if k != "checker-hand"), "language failure")
    legacy = rows["checker-hand"]
    if legacy["status"] != "passed":
        literal = r"box first difference: missing IR pattern call i8 @[^\n(]*Get[^\n(]*\("
        require(legacy["status"] == "failed" and legacy["difference"].strip() ==
                "checker-hand exit 1, expected 0; " + literal, "unexpected original oracle failure")
        require((original.parent / "raw/checker-hand/stderr").read_text("utf8").strip() == literal,
                "different raw first failure")
    for name in expected:
        row = rows[name]["result"]
        size = 74 if name.endswith("-probe") else 88
        require(row["cases"] == row["matched"] == row["builds"] == size and
                row["compilers"]["selfhost"]["sha256"] == binary[name.split("-")[0] + ".exe"]
                and not row["problems"], f"missing or incorrect language case {name}")
    hand = read_json(independent)
    require(hand["status"] == "passed" and hand["compiler"] == binary["lite.exe"] and
            hand["source"] == source and hand["stage"] == stage and not hand["failures"], "hand identity")
    required = {"box", "batch", "batch_strict", "batch_trace", "cleanup_all", "cleanup_0", "cleanup_1", "cleanup_2"}
    require(set(hand["mapped"]) == required and len(hand["cases"]) == hand["count"] == 139, "hand case inventory")
    require(all(all(r[k] == "passed" for k in ("build", "check", "events")) for r in hand["cases"].values()),
            "missing hand result")
    for case in required:
        root = independent.parent / "cases" / case
        note = read_json(root / "call-proof.json")
        require(len(note["calls"]) == 2 and note["sha256"] == digest(root / ".lite/main/program.ll")
                and (case != "box" or note["controls"] == 5), f"invalid call proof {case}")
    return dict(builds=sum(rows[name]["result"]["builds"] for name in expected),
                runs=sum(rows[name]["result"]["runs"] for name in expected),
                hand=hand["count"], original_hand=legacy["status"])


def verify_results(base):
    stage_records = {}
    verdicts = {}
    source = base["source"]
    chain = member(ROOT, base["manifest"]).parent
    require(confirm(chain) == source, "wrong frozen source")
    for key in STAGES:
        folder = chain / key
        path = member(folder, "record.json")
        require(digest(path) == base["stages"][key], f"changed receipt {key}")
        record = read_json(path)
        if key not in ("C1", "C2", "C3"):
            stage = "Variant" if key in ("First", "Second") else key
            expected = source
            if stage in ("Variant", "Next"):
                trial = chain / ("review-" + key)
                delta = read_json(trial / "intent.json")
                expected = digest(trial / "manifest.json")
                changed = read_json(trial / "manifest.json")["files"]
                original = read_json(chain / "input.json")["files"]
                require(source == delta["baseline"] and expected != source and set(changed) == set(original)
                        and [p for p in changed if changed[p] != original[p]] == [delta["file"]]
                        and original[delta["file"]] == delta["before"] and changed[delta["file"]] == delta["after"],
                        f"invalid {key} source delta")
                require(member(chain / "S", delta["file"]).read_bytes().replace(
                    delta["from"].encode(), delta["to"].encode(), 1) == member(trial / "S", delta["file"]).read_bytes(),
                    "not a single source edit")
            verify_stage(folder, stage, expected, chain / "C2")
        audit = read_json(chain / "audit" / key / "result.json")
        require(audit["status"] == "passed" and audit["source"] == record["source"] and
                audit["receipt"] == base["stages"][key] and audit["actions"] == len(record["actions"]) and
                audit["report"] == digest(chain / "audit" / key / "actions.json"), f"audit mismatch {key}")
        stage_records[key] = record
    for key in ("C3", "Replay", "Restore", "Unpack"):
        for name in TARGETS:
            for kind in ("exe", "ir", "object", "instances"):
                left = Path(stage_records["C2"]["targets"][name][kind]["file"])
                right = Path(stage_records[key]["targets"][name][kind]["file"])
                require(not left.samefile(right), "reused output")
                compare(left, right)
    require(stage_records["Replay"]["reverse"] and stage_records["Replay"]["jobs"] == 2 and
            read_json(chain / "Replay/log/build-all/audit.json")["peakWorkers"] == 2, "missing overlap")
    for key in ("C1", "C2", "C3"):
        tasks = base["judges"][key]
        required = {"public", "numeric", "qc", "core", "driver", "reject", "vx"} if key == "C1" else {*SHARED, "clients"}
        require(required <= set(tasks), f"missing suite {key}: {required - set(tasks)}")
        reports = {}
        for mode, location in tasks.items():
            meta = member(ROOT, location)
            job = read_json(meta)
            require(job["source"] == source and job["receipt"] == base["stages"][key] and
                    job["stage"] == key and job["mode"] == mode and job["compiler"] == stage_records[key]["install"]["lite.exe"],
                    f"foreign verdict {location}")
            require(job["judge"] == digest(Path(job["command"][3])), "changed judge " + mode)
            for stream in ("stdout", "stderr"):
                require(job[stream] == digest(meta.parent / stream), f"changed raw output {location}")
            if mode not in ("clients", "language"):
                require(job["status"] == "passed" and job["exit"] == 0, f"incomplete {location}")
            if job.get("report"):
                report = member(ROOT, job["report"])
                require(digest(report) == job["report_sha256"], "changed report " + str(report))
                reports[mode] = report
        if key != "C1":
            verdicts[key] = clients(reports["clients"], reports["equivalent"])
            verdicts[key]["language"] = language_cases(reports["language"], reports["hand"], key,
                                                      source, stage_records[key]["install"])
    require(verdicts["C2"] == verdicts["C3"], "different client outcomes")
    return verdicts


def verify_files(files, folder, baseline, evidence):
    require(baseline["version"] == evidence["version"] == VERSION, "wrong version")
    require(baseline["sources_sha256"] == docs.fingerprint(files), "workspace differs from approved release")
    require(baseline["source"] == evidence["source"] and baseline["archives"] == evidence["archives"]
            and baseline["stages"] == evidence["stages"], "mixed candidates")
    require(set(evidence["items"]) == ALL and set(evidence["experiments"]) == EXPERIMENTS, "wrong evidence inventory")
    records = {}
    for number, item in {**evidence["items"], **evidence["experiments"]}.items():
        require(item["status"] == "passed" and item["records"], "incomplete " + number)
        for field in ("command", "expected", "actual", "inputs"):
            require(isinstance(item[field], str) and item[field].strip(), f"{number}: missing {field}")
        for key, expected in item["records"].items():
            if key not in records:
                records[key] = describe_file(member(ROOT, key))
            require(records[key] == expected and records[key]["bytes"] > 0, f"{number} stale evidence {key}")
    chain = member(ROOT, baseline["manifest"]).parent
    require(baseline["historical"] == historical(), "wrong historical input")
    verdicts = verify_results(baseline)
    c2 = read_json(chain / "C2/record.json")["install"]
    require(review_checks(member(ROOT, baseline["checks"]), baseline["sources_sha256"], c2)
            == baseline["summaries"], "checker drift")
    installed = chain / "C2/install"
    kit = kit_files(installed, chain / "input.json", files)
    small = {name + ".exe": member(ROOT, baseline["programs"][name]) for name in PROGRAMS}
    summaries = {}
    for name, members in ((KIT, kit), (SAMPLES, sample_programs(installed, small))):
        path = member(folder, name)
        require(describe_file(path) == baseline["archives"][name], f"wrong archive {name}")
        summaries[name] = verify_zip(path, members)
        compare(path, member(ROOT, baseline["reproduced"][name]))
    return dict(version=VERSION, source=baseline["source"], sources_sha256=baseline["sources_sha256"],
                records=len(records), members=summaries, archives=baseline["archives"], clients=verdicts)


def verify(files, folder=DIST):
    base = member(folder, f"{REPORTS}/baseline.json")
    index = member(folder, f"{REPORTS}/evidence.json")
    receipt = member(folder, f"{REPORTS}/delivery.json")
    result = verify_files(files, folder, read_json(base), read_json(index))
    require(read_json(receipt) == dict(release=result, baseline=describe_file(base), evidence=describe_file(index)),
            "changed release receipt")
    return result


def seal(args):
    # A reviewed evidence plan names immutable originals. Copy nothing to the
    # release location until both archives and all attached judgments agree.
    files = docs.source_files()
    source_hash = docs.fingerprint(files)
    require(source_hash == args.source_sha256, "preflight hash mismatch")
    plan = read_json(args.evidence)
    baseline, evidence = plan["baseline"], plan["evidence"]
    require(source_hash == baseline["sources_sha256"], "candidate source changed")
    chain = member(ROOT, baseline["manifest"]).parent
    # If invoked by verify.ps1 the command log itself will grow after we exit.
    # Seal its complete independent verification prefix in an immutable file.
    checks = args.evidence.parent / ("checks-" + digest(args.checks) + ".jsonl")
    if not checks.exists():
        shutil.copyfile(args.checks, checks)
    require(digest(checks) == digest(args.checks), "different verification run")
    baseline["checks"] = checks.relative_to(ROOT).as_posix()
    baseline["summaries"] = review_checks(checks, source_hash, read_json(chain / "C2/record.json")["install"])
    staging = Path(tempfile.mkdtemp(dir=DIST, prefix="review-07-"))
    print(staging, flush=True)
    for name in (KIT, SAMPLES):
        shutil.copyfile(member(ROOT, plan["packages"][name]), staging / name)
    reports = staging / REPORTS
    reports.mkdir()
    save(reports / "baseline.json", baseline)
    save(reports / "evidence.json", evidence)
    result = verify_files(files, staging, baseline, evidence)
    save(reports / "delivery.json", dict(release=result, baseline=describe_file(reports / "baseline.json"),
                                        evidence=describe_file(reports / "evidence.json")))
    verify(files, staging)
    if not args.install:
        return
    names = (KIT, SAMPLES, REPORTS)
    regular(DIST)
    require(not any(os.path.lexists(DIST / name) for name in names), "release name already occupied")
    placed = []
    try:
        for name in names:
            (staging / name).rename(DIST / name)
            placed.append(name)
        verify(files)
    except Exception:
        for name in reversed(placed):
            (DIST / name).rename(staging / name)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--checks", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--source-sha256", required=True)
    parser.add_argument("--install", action="store_true", help="place the approved artifacts in the local dist directory")
    config = parser.parse_args()
    config.evidence = config.evidence.resolve(strict=True)
    config.checks = config.checks.resolve(strict=True)
    seal(config)
