"""Run unmodified old clients from the frozen git archive, including native and rollback trials."""
from run import digest, load, need, same
import subprocess
import sys

EXPECTED = """
A22_box A23_invalid_call A22_unicode A22_contextual A22_contracts A22_targets A22_dispatch
A25_nested A23_offline A23_inference A23_reordered A23_back_edge A22_borrows A24_history
A24_pages A24_budget A24_analysis_cap A24_conflict_pages
A25_integer A25_byte A25_rejected A25_stdout A25_snapshot A25_loop_behavior A26_no_guess
A26_capture A26_ambiguous A26_stale A26_project A26_fix A26_hardlinks A26_locked A26_paged_plan
A26_rollback
""".split()


def history(r):
    base = r.root / "client"
    report = r.folder / "legacy.json"
    args = [sys.executable, "-I", "-B", str(base / "tools/query_trials_v05.py"),
            "--lite", str(r.lite), "--out", str(report)]
    r.n += 1
    step = dict(argv=args, cwd=base, report=report)
    r.log["legacy"] = step
    result = subprocess.run(args, cwd=base, capture_output=True, stdin=subprocess.DEVNULL, env=r.env,
                            timeout=r.args.timeout * 8)
    step.update(exit=result.returncode)
    for key in ("stdout", "stderr"):
        (r.folder / key).write_bytes(getattr(result, key))
    data = load(report)
    same(digest(r.lite), data["sha256"])
    same(EXPECTED, [row["case"] for row in data["results"]])
    step["commands"] = data["commands"]
    step["differences"] = {row["case"]: row["difference"] for row in data["results"] if "difference" in row}
    need(data["stable_binary"] and data["ok"] and not step["differences"], str(step["differences"]))
    same(0, result.returncode)
    for row in data["results"]:
        need(row["commands"], f"empty trial {row['case']}")
        for call in row["commands"]:
            same(call["expected"], call["status"], row["case"])
