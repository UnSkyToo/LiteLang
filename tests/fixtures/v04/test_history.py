"""Test the regression comparator in isolation. No checker results are generated or learned."""
from collections import Counter
from pathlib import Path
import runpy
import unittest


history = runpy.run_path(str(Path(__file__).resolve().parents[3] / "tools/history_v04.py"))
rows = history["load_bindings"]()
compare = history["check_events"]
order = "src/semantics/source/order.lite"
targets = ["lexer", "parser", "resolver"]


def projection(case="clean", target=None):
    # Only the fields consumed by the history comparison. Not a complete check event stream.
    events = []
    for row in rows:
        if target and target not in row["targets"]:
            continue
        event = dict(row, event="Binding", status="known", contracts=[], reason="")
        event["declaration"] = event.pop("definition")
        if target:
            event["targets"] = [target]
        if case == "signature" and row["file"] == order and row["start"] in (66, 114, 151, 213):
            event.update(status="blocked", declaration=None, reason="invalid_member")
        events.append(event)
    if target in (None, "resolver"):
        for start, end in [(659, 693), (823, 856)]:
            events.append(dict(event="Call", file=order, start=start, end=end, targets=["resolver"],
                               valid=case != "signature"))
    if case == "other":
        events.append(dict(event="Diagnostic", targets=["resolver"], code="E0104",
                           file="src/cmd/resolver/main.lite", start=1383, end=1387))
    if case == "signature":
        for start, end in [(66, 76), (114, 120), (151, 157), (213, 223), (666, 676), (830, 842)]:
            events.append(dict(event="Diagnostic", targets=["resolver"], file=order, start=start,
                               end=end, code="E0108" if start < 666 else "E0104"))
    counts = Counter(e["event"] for e in events)
    events.append(dict(event="Summary", phase="check", version=1, truncated=False, counts=counts,
                       status="ok" if case == "clean" else "error", errors=counts["Diagnostic"],
                       blocked=4 if case == "signature" else 0, targets=[target] if target else targets))
    return events


class History(unittest.TestCase):
    def test_merged_and_individual(self):
        for case in ("clean", "other", "signature"):
            for target in ([None, *targets] if case == "clean" else [None, "resolver"]):
                compare(projection(case, target), rows, case, target)

    def test_incorrect_definition_role_or_location(self):
        for change in [dict(declaration={"builtin": "string.ByteLength"}), dict(role="write"),
                       dict(start=245), dict(status="blocked")]:
            events = projection()
            events[0].update(change)
            with self.assertRaises(ValueError):
                compare(events, rows, "clean", None)

    def test_substituting_duplicate_or_losing_one_target(self):
        events = projection()
        events[1] = events[0]
        with self.assertRaises(ValueError):
            compare(events, rows, "clean", None)
        events = projection()
        shared = next(e for e in events if len(e["targets"]) > 1)
        shared["targets"] = shared["targets"][:1]
        with self.assertRaises(ValueError):
            compare(events, rows, "clean", None)

    def test_unrelated_error_must_still_fail(self):
        events = projection("other")
        events[-1]["status"] = "ok"
        with self.assertRaises(ValueError):
            compare(events, rows, "other", None)

    def test_signature_invalidates_affected_uses(self):
        events = projection("signature")
        next(e for e in events if e.get("status") == "blocked").update(
            status="known", reason="", declaration={"builtin": "string.ByteLength"})
        with self.assertRaises(ValueError):
            compare(events, rows, "signature", None)


if __name__ == "__main__":
    unittest.main()
