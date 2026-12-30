"""Same-host paired comparisons. All timings are whole new processes."""
from itertools import permutations
import json
import os
from pathlib import Path
from random import Random
from statistics import median
import zipfile

from run import FLAGS, expect, package
from v06_measure.common import describe, file_info, require, save

QUESTIONS = [
    dict(id="def", kind="definition", offset=603),
    dict(id="call", kind="type", span=[596, 648], why=True),
    dict(id="borrow", kind="ownership", offset=615),
]
PLAN = dict(rounds=12, warmups=1, seed=7008, flags=FLAGS, questions=QUESTIONS,
            time_ns=[0.25, 5_000_000], peak_bytes=[0.25, 4 * 1024**2],
            exe_bytes=[0.10, 4096], package_bytes=[0.10, 1024**2],
            interval_order=[3, 10], clock="perf_counter_ns",
            memory="PeakWorkingSetSize of named process only, max for three sequential queries",
            policy="review on excess, crossing or unstable controls; verify once in independent run")


def facts(answers):
    definition, typed, owned = answers
    symbol = definition["symbol"]

    def span(start, end):
        return dict(file="batch.lite", start=start, end=end)

    require(symbol["name"] == "ReportTo" and symbol["definition"] == span(219, 227),
            "definition target")
    call = typed["call"]
    require(call["receiver_type"] == "Batch<int>" and call["method_type_arguments"] == ["Total"]
            and call["owner_type_arguments"] == ["int"] and call["site"] == span(596, 648)
            and any(d["implementation"]["definition"] == span(120, 126)
                    for d in typed["dispatches"]), "type or dispatch")
    require(owned["ownership"]["argument_mode"] == "mut" and
            any(a["path"] == "total" and a["action"] == "borrow_mut"
                and a["site"] == span(615, 620) for a in owned["accesses"]), "mutable access")


def sample(*rows):
    peaks = [r["peak_working_set_bytes"] for r in rows]
    require(min(peaks) > 0, "missing peak working set")
    return dict(commands=[r["index"] for r in rows], time_ns=sum(r["wall_ns"] for r in rows),
                peak_bytes=max(peaks))


def queries(suite, cwd, measures, batch_first):
    entry = "batch.lite"
    save(cwd / "questions.json", dict(version=2, entry=entry, questions=QUESTIONS))
    answers, rows = [], []
    for kind in (["batch", "single"] if batch_first else ["single", "batch"]):
        if kind == "batch":
            if suite.old:
                continue
            data, row = suite.cli(cwd, ["query", "--batch", "questions.json",
                                        "--max-bytes", "65536"], "batch")
            require(len(Path(row["stdout"]).read_bytes()) <= 65536, "batch exceeds budget")
            results = data["results"]
            require([(r["id"], r["kind"], r["reliability"]) for r in results] ==
                    [(q["id"], q["kind"], "known") for q in QUESTIONS], "batch status or order")
            batch = [r["result"] for r in results]
            measures[kind] = sample(row)
        else:
            for q in QUESTIONS:
                args = (["--offset", str(q["offset"])] if "offset" in q
                        else ["--span", "596..648", "--why"])
                data, row = suite.cli(cwd, [q["kind"], entry, *args, "--max-bytes", "65536"], q["kind"])
                require(data["coverage"]["complete"] and not data["diagnostics"] and
                        not data["page"].get("next_cursor") and Path(row["stdout"]).stat().st_size <= 65536,
                        "incomplete or oversized query")
                answers.append(data["result"])
                rows.append(row)
                measures[q["kind"]] = sample(row)
            measures[kind] = sample(*rows)
    facts(answers)
    if not suite.old:
        require(batch == answers, "batch differs from fresh answers")


def trial(suite, source, label, number):
    cwd = suite.root / f"{label}{number:02d}"
    cwd.mkdir()
    path = cwd / "batch.lite"
    path.write_bytes(source)
    fixed = (1700000000, 1700000000)
    os.utime(path, fixed)
    lock = suite.lock(cwd, "lld")
    measures = {}
    queries(suite, cwd, measures, number % 2 == 0)
    require(not (cwd / ".lite").exists(), "cold cache not empty")
    for step in ("cold", "hot", "edit"):
        if step == "edit":
            # Keep size, mtime and every coordinate, change equality at the threshold.
            path.write_bytes(source.replace(b"x >= limit", b"x >  limit"))
            os.utime(path, fixed)
        require(path.stat().st_size == 674 and path.stat().st_mtime == fixed[1], "edit metadata")
        data, paths, row = suite.build(cwd, path.name, FLAGS, step)
        phases = [(item["phase"], item["result"]) for item in data["phases"]]
        outcome = "hit" if step == "hot" else "rebuilt"
        require(phases == [(p, outcome) for p in ("emit", "object", "link")],
                f"{step} cache states {phases}")
        meta = row["files"]["exe"]
        row["input"] = file_info(path)
        if step == "cold":
            cold = meta["sha256"]
        else:
            require((meta["sha256"] == cold) is (step == "hot"), f"{step} output identity")
        trial_run = suite.call(cwd, [paths["exe"]], "run-" + step, timeout=10)
        expect(trial_run, 22 if step == "edit" else 42)
        measures[step] = dict(sample(row), exe_bytes=meta["bytes"])
        if step == "cold":
            measures["program"] = sample(trial_run)
    require((cwd / "lite.toolchain.lock").read_bytes() == lock, "lock changed")
    return measures


def stats(values):
    m = median(values)
    return dict(median=m, mad=median(abs(x - m) for x in values), low=min(values), high=max(values))


def compare(left, right, metric):
    ratio, absolute = PLAN[metric]
    changes = [b - a for a, b in zip(left, right, strict=True)]
    margins = [delta - max(absolute, ratio * a) for delta, a in zip(changes, left)]
    lo, hi = [sorted(margins)[i - 1] for i in PLAN["interval_order"]]
    status = "within" if hi <= 0 else "excess" if lo > 0 else "uncertain"
    return dict(status=status, interval=[lo, hi], excess=margins, differences=changes,
                median_relative=median(d / a for d, a in zip(changes, left)))


def summarize(samples, report):
    summary = {}
    review = []
    for name, row in samples[0].items():
        for task, values in row.items():
            for metric in sorted(values.keys() - {"commands"}):
                key = f"{task}.{metric}"
                series = [s[name][task][metric] for s in samples]
                summary.setdefault(key, {})[name] = stats(series)
    for key, item in summary.items():
        task, metric = key.split(".")
        if task == "batch":
            item["comparison"] = "new capability, no v0.6.0 ranking"
            continue
        left = [s["A"][task][metric] for s in samples]
        for name in ("A2", "B"):
            if name not in item:
                continue
            right = [s[name][task][metric] for s in samples]
            paired = compare(left, right, metric)
            if name == "A2":
                paired["reverse"] = compare(right, left, metric)["status"]
                if paired["reverse"] != "within" or paired["status"] != "within":
                    review.append(key + ":control")
            elif paired["status"] != "within":
                review.append(key + ":" + paired["status"])
            if name == "B" and key + ":control" in review:
                paired["status"] = "unstable control, no ranking"
            item["A_vs_" + name] = paired
    report.update(summary=summary, review=review)
    if "B" in samples[0]:
        report["three_queries"] = {m: compare([s["B"]["single"][m] for s in samples],
                                             [s["B"]["batch"][m] for s in samples], m)
                                   for m in ("time_ns", "peak_bytes")}


def benchmark(args, base, report, old, candidate, source):
    suites = dict(A=old, A2=old)
    report["plan"] = PLAN
    if candidate:
        frozen = json.loads(args.baseline.read_bytes())
        require(frozen["ok"] and frozen["operation"] == "baseline"
                and len(frozen["rounds"]) == PLAN["rounds"], "incomplete baseline")
        for key in ("host_id", "processor", "cpus", "host", "python", "source", "plan", "driver",
                    "old_packages"):
            require(frozen[key] == report[key], f"incomparable {key}")
        for a, b in zip(report["old"]["files"][2:], report["candidate"]["files"][2:], strict=True):
            require(a["sha256"] == b["sha256"], f"incomparable tool {a['path']}")
        report["baseline"] = file_info(args.baseline)
        report["prior_review"] = frozen["review"]
        report["packages"] = [package(args.kit), package(args.samples)]
        with zipfile.ZipFile(args.kit) as z:
            for exe in ("lite.exe", "native.exe"):
                require(describe(z.read(exe))["sha256"] == file_info(args.bin / exe)["sha256"],
                        "package and candidate differ")
            require(z.read("examples/batch.lite") == source, "different packaged example")
        with zipfile.ZipFile(args.samples) as z:
            for name in ("add", "builder", "cycle", "player", "lexer", "parser", "resolver",
                         "checker", "native"):
                require(z.getinfo(name + ".exe").file_size > 0, "empty sample " + name)
            require("lite.exe" not in z.namelist(), "wrong sample package")
        suites["B"] = candidate
    order = list(permutations(suites))
    order *= PLAN["rounds"] // len(order)
    Random(PLAN["seed"]).shuffle(order)
    save(base / "plan.json", dict(plan=PLAN, order=order))
    report.update(rounds=[], warmup={})
    for name, suite in suites.items():
        report["warmup"][name] = trial(suite, source, name, 0)
    for number, seq in enumerate(order, 1):
        row = {}
        report["rounds"].append(row)
        for name in seq:
            row[name] = trial(suites[name], source, name, number)
        save(base / f"round-{number}.json", row)
    summarize(report["rounds"], report)
    if candidate:
        ratio, absolute = PLAN["package_bytes"]
        for old_zip, new_zip in zip(report["old_packages"], report["packages"]):
            for key in ("bytes", "expanded"):
                delta = new_zip[key] - old_zip[key]
                new_zip["delta_" + key] = delta
                if delta > max(absolute, ratio * old_zip[key]):
                    report["review"].append(new_zip["path"] + ":" + key)
        require(not report["review"], "performance requires review, see review[]")
