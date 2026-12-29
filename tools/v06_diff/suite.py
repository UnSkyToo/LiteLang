"""Build matrices, failure classification and bounded, predicate-preserving reduction."""

import json
from dataclasses import replace
from pathlib import Path

from .fault import inject
from .model import Case, HAND, PROFILES
from .runner import Incomplete, encode, require, save, sha


def configurations(case):
    for profile in PROFILES:
        for probe in ([True, False] if case.plain else [True]):
            yield profile, probe, "seed", None
            yield profile, probe, "selfhost", "on"
            if case.kind in HAND:
                yield profile, probe, "selfhost", "off"


def matrix(runner, root, case):
    first = None
    divergent = False
    baseline = {}
    for profile, probe, side, mir in configurations(case):
        name = f"{profile}-{'probe' if probe else 'plain'}-{side}-{mir or 'default'}"
        folder = root / name
        folder.mkdir()
        (folder / "main.lite").write_bytes(case.source())
        exe = runner.build(folder, side, profile, probe, mir, case)
        for n in case.domain:
            expected = case.expected(n)
            actual, delta = runner.execute(folder, exe, n, probe, side, expected)
            # Correct probe reports may differ in counters. Keep raw bytes when
            # the probe itself is malformed. Do not vote on the expected value.
            comparable = (actual["exit"], actual["stdout"], actual["files"],
                          actual["stderr"] if delta else None)
            if side == "seed":
                baseline[n] = comparable
            else:
                divergent |= comparable != baseline[n]
            if delta and first is None:
                first = dict(side=side, profile=profile, probe=probe, mir=mir, argc=n,
                             expected_exit=expected["exit"], actual_exit=actual["exit"], **delta)
            if not delta:
                runner.counts["error_edges" if expected["exit"] == 13 else "success_edges"] += 1
    if first is None:
        return dict(status="passed", code=0)
    status = "diverged" if divergent else "failed"
    # Keep the observed path, side and actual mismatch. In particular a crash
    # or a source rejection must never replace a user-visible output error.
    return dict(status=status, code=1, difference=first, signature=[status, first])


def run_case(runner, case, label):
    root = runner.root / label
    root.mkdir()
    (root / "main.lite").write_bytes(case.source())
    save(root / "case.json", case.plan())
    before = runner.counts.copy()
    try:
        result = (inject if case.kind == "slt-sle" else matrix)(runner, root, case)
    except Incomplete as exc:
        result = dict(status=exc.status, code=exc.code, error=str(exc))
    except (ValueError, TypeError, KeyError, OSError) as exc:
        result = dict(status="failed", code=2, error=str(exc))
    result.update(directory=str(root), source_sha256=sha(case.source()),
                  counts=dict(runner.counts - before))
    save(root / "result.json", result)
    save(root / "tools.json", runner.tools)
    return result


def restore(folder):
    folder = Path(folder)
    # Never trust a path from a report. The user can pass either one case
    # directory or a batch directory containing exactly one generated case.
    if not (folder / "case.json").is_file():
        candidates = list(folder.glob("*/case.json"))
        require(len(candidates) == 1, "select one case directory")
        folder = candidates[0].parent
    raw = (folder / "case.json").read_bytes()
    plan = json.loads(raw)
    require(plan["generator"] == Case("boundary").plan()["generator"], "unsupported generator")
    case = Case.restore(plan["case"])
    require(raw == encode(case.plan()) and (folder / "main.lite").read_bytes() == case.source(),
            "changed source, generator parameters, inputs or independent expectation")
    result = json.loads((folder / "result.json").read_bytes())
    require(result["source_sha256"] == sha(case.source()), "source identity mismatch")
    return case, result


def same_failure(old, new):
    return (old.get("code") == new.get("code") == 1 and old.get("signature") is not None
            and new.get("signature") == old["signature"])


def candidates(case, argc):
    if len(case.domain) > 1:
        yield replace(case, inputs=(argc,))
    values = case.p.values
    if len(values) > 1:
        # Remove successively smaller chunks, including both ends. Retry
        # after each accepted deletion, ending with single-element deletions.
        size = (len(values) + 1) // 2
        while size:
            for i in range(0, len(values), size):
                yield replace(case, values=values[:i] + values[i+size:])
            size //= 2
    if case.kind == "slt-sle" and values == (0,) and case.inputs == (0,) and case.stage < 2:
        yield replace(case, stage=case.stage + 1)


def reduce_case(runner, case, old):
    require(case.kind in ("slt-sle", "random") and old.get("signature"),
            "reduction requires a recorded bounded execution mismatch")
    runner.counts["reduction_requests"] += 1
    start = run_case(runner, case, "original")
    if start["code"] == 2:
        return start
    if not same_failure(old, start):
        raise Incomplete("original failure no longer reproducible", "unstable")
    current = case
    seen = {case}
    trace = []
    while True:
        for candidate in candidates(current, start["difference"]["argc"]):
            if candidate in seen:
                continue
            seen.add(candidate)
            result = run_case(runner, candidate, f"try-{len(trace):03}")
            accepted = same_failure(start, result)
            trace.append(dict(directory=result["directory"], accepted=accepted,
                              bytes=len(candidate.source()), status=result["status"]))
            save(runner.root / "attempts.json", trace)
            if result["code"] == 2:
                return result
            if accepted:
                current = candidate
                break
        else:
            break
    if len(current.source()) >= len(case.source()):
        return dict(status="failed", code=1, error="no smaller reproducer", directory=start["directory"])
    final = run_case(runner, current, "reduced")
    if final["code"] == 2:
        return final
    if not same_failure(start, final):
        raise Incomplete("reduced case changed on clean rebuild", "unstable")
    if case.kind == "slt-sle":
        require(current.inputs == (0,) and current.stage == 2 and final["extra_visits"] == 1,
                "did not isolate a single visit 0")
    runner.counts["reduced"] += 1
    return dict(status="passed", code=0, original=start["directory"], directory=final["directory"],
                failure_status=final["status"], difference=final["difference"], attempts=len(trace),
                original_bytes=len(case.source()), reduced_bytes=len(current.source()))
