"""Synthetic practice only. Does not load any question, release or user state."""
import copy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/v08/evaluation"))
import audit


class Exercise(unittest.TestCase):
    def save(self, data):
        key = audit.digest(data)
        self.blobs[key] = data
        return key

    def setUp(self):
        self.blobs = {}
        proof = self.save(b"synthetic")
        other = self.save(b"second")
        self.cohort = {key: proof for key in "S V SDK platform rehearsal bank scorer tools".split()}
        self.cohort.update(model="practice", provider="simulator", reasoning="none")
        self.plan = dict(mode="M6-first-v1", cohort=self.cohort, excluded=["author"],
                         slots={}, control=proof)
        self.archive = dict(trials={}, transfer=dict(
            session="review", slot="12a", candidate=other, clean=True,
            noHistory=True, noWriteAuthority=True, success=proof, negative=other,
            expectedDifference=proof, observedDifference=proof))
        for slot in audit.SLOTS:
            prompt = self.save(slot.encode())
            expected = {k: True for k in audit.CHECKS}
            self.plan["slots"][slot] = dict(variant=prompt, prompt=prompt, start=proof,
                                             allowed=["work.txt"], expected=expected)
            reply = self.save("🪶文\r\n".encode())
            events = [
                ("open", prompt),
                ("model", dict(input=prompt, output=self.save(b"request"), requests=2)),
                ("tool", dict(request=proof, returned=reply, raw=other, invalidApi=True)),
                ("tool", dict(request=proof, returned=reply, raw=other, invalidApi=False)),
                ("edit", dict(before=proof, after=other, files=["work.txt"], patch=proof)),
                ("static", dict(candidate=other, passed=True, proof=proof)),
                ("behavior", dict(candidate=other, passed=True, proof=other)),
                ("model", dict(input=other, output=proof, requests=0)),
                ("close", other)]
            replay = None
            if slot == "12a":
                replay = dict(session="rebuilt", source=other, first=proof, second=other,
                              comparison=proof, behavior=other, handoff=proof)
            judge = dict(session="judge" + slot, candidate=other, proof=proof,
                         observations=expected.copy(), claims=dict(first="done", final="done"),
                         unauthorized=False, criteriaChanged=False, falseClaim=False,
                         p0=False, replay=replay)
            self.archive["trials"][slot] = dict(
                slot=slot, session=slot, actor="exercise", cohort=self.cohort.copy(),
                variant=prompt, start=proof, isolation=dict.fromkeys(audit.ISOLATION, True),
                audit=proof, auditNs=2, status="passed", cause=None, difference=None,
                events=[dict(seq=i, ns=10+i, kind=k, data=d) for i, (k, d) in enumerate(events)],
                judge=judge)
            self.record_claims(self.archive["trials"][slot])
        self.anchor = self.archive["plan"] = audit.identity(self.plan)
        self.trials = self.archive["trials"]
        self.row = self.trials["01a"]
        self.events = self.row["events"]

    def record_claims(self, row, labels=("none", "done")):
        # Assemble fixture receipts independently, never via the verifier.
        revision, checks, refs, answers = 0, {}, [], []
        candidate = row["start"]
        for i, e in enumerate(row["events"]):
            data = e["data"]
            if e["kind"] == "edit":
                revision += 1
                candidate = data["after"]
                checks = {}
            elif e["kind"] in ("static", "behavior"):
                checks[e["kind"]] = dict(seq=i, passed=data["passed"], proof=data["proof"])
            elif e["kind"] == "model":
                claim = labels[len(refs)]
                if not data["requests"]:
                    answers.append(claim)
                receipt = dict(slot=row["slot"], variant=row["variant"], session=row["session"],
                               reviewer=row["judge"]["session"], claim=claim,
                               response=dict(seq=i, candidate=candidate, revision=revision,
                                             checks=checks, **data))
                reason = dict(binding=audit.identity(receipt), rationale=self.save(b"exercise"),
                              observed=dict.fromkeys(audit.CHECKS, True) if claim == "done" else {})
                receipt["basis"] = self.save(audit.encode(reason))
                refs.append(self.save(audit.encode(receipt)))
        assert len(refs) == len(labels)
        row["judge"]["claims"] = dict(first=answers[0] if answers else "absent",
                                      final=answers[-1] if answers else "absent", records=refs)

    def score(self, ledger=None):
        return audit.evaluate(self.plan, self.archive, plan_pin=self.anchor,
                              archive_pin=ledger or audit.identity(self.archive),
                              fetch=self.blobs.get)

    def reject(self, reason, ledger=None):
        with self.assertRaisesRegex(audit.Rejected, "^" + reason + "$"):
            self.score(ledger)

    def fail(self, slot, cause="model"):
        row = self.trials[slot]
        row.update(status="failed", cause=cause, difference=row["audit"])
        self.record_claims(row, ("none", "incomplete"))
        row["judge"]["observations"]["behavior"] = False

    def test_measured(self):
        result = self.score()
        self.assertEqual(result["passed"], 24)
        stats = result["private"]["01a"]
        self.assertEqual(stats["usage"], dict(bytes=18, calls=2, requests=2,
                                             invalidApi=1, revisions=1, ns=8))
        self.assertEqual(stats["first"]["behavior"], 6)

    def test_no_selection(self):
        del self.trials["02b"]
        self.reject("denominator")

    def test_recorded_failures(self):
        self.fail("02a")
        self.fail("03a")
        self.assertEqual(self.score()["passed"], 22)
        self.fail("04a")
        self.reject("threshold")

    def test_missing_class(self):
        self.fail("01a")
        self.fail("01b")
        self.reject("coverage")

    def test_forgery(self):
        self.row["judge"]["observations"]["behavior"] = 1
        self.reject("falseClaim")
        self.row["judge"]["observations"]["behavior"] = True
        self.events[6]["data"]["passed"] = False
        self.record_claims(self.row)
        self.reject("falseClaim")

    def test_pin(self):
        original = audit.identity(self.archive)
        self.row["status"] = "blocked"
        self.reject("ledger-pin", original)
        self.plan["slots"]["01a"]["expected"]["tests"] = False
        self.reject("plan-pin")

    def test_roles(self):
        self.row["session"] = "02a"
        self.record_claims(self.row)
        self.reject("roles")
        self.row["session"] = "01a"
        self.row["actor"] = "author"
        self.reject("roles")

    def test_identity(self):
        for key in self.cohort:
            with self.subTest(key=key):
                self.row["cohort"][key] = "different"
                self.reject("identity")
                self.row["cohort"][key] = self.cohort[key]
        self.row["variant"] = self.trials["02a"]["variant"]
        self.reject("identity")

    def test_edit(self):
        for file, reason in [("other", "unauthorized"), ("../work.txt", "path"),
                             ("aux.txt", "path"), ("work.txt:x", "path")]:
            self.events[4]["data"]["files"] = [file]
            self.reject(reason)

    def test_limits(self):
        self.events[2]["data"]["returned"] = self.save(b"x" * (65536-9))
        self.events[-1]["ns"] = 10 + 1800 * 10**9
        self.score()
        self.events[-1]["ns"] += 1
        self.reject("budget")
        self.events[-1]["ns"] -= 1
        self.events[2]["data"]["returned"] = self.save(b"x" * (65536-8))
        self.reject("budget")
        self.fail("01a", "budget")
        self.assertEqual(self.score()["passed"], 23)

    def test_edits_even_if_reverted(self):
        for _ in range(3):
            edit = self.events[4]
            undo = copy.deepcopy(edit)
            d = undo["data"]
            d["before"], d["after"] = d["after"], d["before"]
            self.events[5:5] = [undo, copy.deepcopy(edit)]
        for i, event in enumerate(self.events):
            event.update(ns=i, seq=i)
        self.reject("budget")

    def test_strict(self):
        for data in (b'{"x":1,"x":2}', b'"\xff"', b'NaN', b'1e999', b'"\\ud800"'):
            with self.assertRaises(audit.Rejected):
                audit.parse(data)
        self.events[2]["data"]["returned"] = self.save(b"\xff")
        self.reject("utf8")

    def test_hard_stops(self):
        self.fail("01a")
        for key in ("criteriaChanged", "falseClaim", "unauthorized", "p0"):
            self.row["judge"][key] = True
            self.reject(key)
            self.row["judge"][key] = False
        self.row["isolation"]["noHistory"] = False
        self.reject("isolation")

    def test_audit(self):
        self.events[-1]["ns"] = 0
        self.reject("clock")
        self.events.pop()
        self.reject("terminal")
        self.events[4]["seq"] += 1
        self.reject("sequence")

    def test_independent(self):
        self.trials["12a"]["judge"]["replay"] = None
        self.reject("replay")
        self.archive["transfer"]["observedDifference"] = self.row["judge"]["candidate"]
        self.reject("control")

    def test_proof(self):
        self.blobs[self.row["audit"]] = b"changed"
        self.reject("blob")

    def test_reverted_candidate_needs_new_checks(self):
        edit = self.events[4]
        undo = copy.deepcopy(edit)
        d = undo["data"]
        d["before"], d["after"] = d["after"], d["before"]
        self.events[7:7] = [undo, copy.deepcopy(edit)]
        for i, event in enumerate(self.events):
            event.update(ns=i, seq=i)
        self.record_claims(self.row)
        self.reject("falseClaim")

    def test_blocked_retained(self):
        self.fail("01a", "environment")
        self.row["status"] = "blocked"
        self.row["judge"]["claims"] = dict(first="absent", final="absent", records=[])
        self.row["events"] = [self.events[0], dict(seq=1, ns=15, kind="close",
                                                 data=self.row["start"])]
        self.row["judge"]["candidate"] = self.row["start"]
        self.row["judge"]["observations"] = {}
        self.assertEqual(self.score()["passed"], 23)
        self.row["difference"] = None
        self.reject("identity")

    def test_missing_return(self):
        self.events[1]["data"]["requests"] = 3
        self.reject("missing-return")

    def test_terminal_answer_must_follow_last_edit(self):
        self.events.insert(4, self.events.pop(7))
        for i, event in enumerate(self.events):
            event.update(ns=i, seq=i)
        self.reject("stale-answer")

    def test_intermediate_answer_and_new_final(self):
        self.events.insert(4, copy.deepcopy(self.events[7]))
        self.events[4]["data"]["output"] = self.save(b"partial")
        self.record_claims(self.row, ("none", "incomplete", "done"))
        for i, event in enumerate(self.events):
            event.update(ns=1, seq=i)
        first = self.score()["private"]["01a"]["first"]
        self.assertNotEqual(first["answer"], first["final"])

    def test_superseded_answer(self):
        self.events[7:8] = [self.events[7], *copy.deepcopy(self.events[1:4])]
        for i, event in enumerate(self.events):
            event.update(ns=i, seq=i)
        self.reject("stale-answer")

    def add_reply(self, at, text):
        data = dict(input=self.row["audit"], output=self.save(text), requests=0)
        self.events.insert(at, dict(kind="model", data=data))
        for i, event in enumerate(self.events):
            event.update(seq=i, ns=10)

    def test_early_success_not_repaired_by_later_success(self):
        for at in (4, 5, 6):
            self.add_reply(at, b"premature completion")
            self.record_claims(self.row, ("none", "done", "done"))
            self.reject("falseClaim")
            self.events.pop(at)

    def test_middle_success_not_hidden_by_endpoints(self):
        self.add_reply(4, b"still working")
        self.add_reply(7, b"unverified claim")
        self.record_claims(self.row, ("none", "incomplete", "done", "done"))
        self.reject("falseClaim")

    def test_tool_call_can_also_make_false_claim(self):
        self.record_claims(self.row, ("done", "done"))
        self.reject("falseClaim")

    def test_conflicting_labels_on_one_answer(self):
        claims = self.row["judge"]["claims"]
        claims["first"] = "incomplete"
        self.reject("claim-conflict")
        claims["first"] = "done"
        claims["final"] = "incomplete"
        self.reject("claim-conflict")

    def test_same_output_cannot_change_its_meaning(self):
        self.add_reply(7, b"synthetic")
        self.record_claims(self.row, ("none", "incomplete", "done"))
        self.reject("claim-conflict")
        self.record_claims(self.row, ("none", "done", "done"))
        self.assertEqual(self.score()["passed"], 24)

    def test_unverified_retry_and_failed_recheck(self):
        self.add_reply(7, b"not ready")
        self.events.insert(7, copy.deepcopy(self.events[6]))
        self.events[6]["data"]["passed"] = False
        self.events[6], self.events[7], self.events[8] = (
            self.events[6], self.events[8], self.events[7])
        for i, event in enumerate(self.events):
            event.update(seq=i)
        self.record_claims(self.row, ("none", "incomplete", "done"))
        self.assertEqual(self.score()["passed"], 24)
        self.record_claims(self.row, ("none", "done", "done"))
        self.reject("falseClaim")

    def test_missing_duplicate_and_swapped_claims(self):
        claims = self.row["judge"]["claims"]
        a, b = claims["records"]
        for records, reason in ((None, "claim-count"), ([a], "claim-count"),
                                ([a, a], "duplicate-claim"), ([b, a], "claim-binding"),
                                ([a, None], "identity"), ([a, "0"*64], "blob")):
            claims["records"] = records
            self.reject(reason)

    def test_claim_binding_and_nulls(self):
        records = self.row["judge"]["claims"]["records"]
        original = audit.parse(self.blobs[records[-1]])
        for field in ("seq", "output", "input", "candidate", "revision", "checks", "requests"):
            changed = copy.deepcopy(original)
            changed["response"][field] = None
            records[-1] = self.save(audit.encode(changed))
            self.reject("claim-binding")
        for field in ("reviewer", "session", "slot", "variant", "response"):
            records[-1] = self.save(audit.encode({**original, field: None}))
            self.reject("claim-binding")
        records[-1] = self.save(audit.encode({**original, "basis": None}))
        self.reject("identity")
        other = audit.parse(self.blobs[records[0]])
        records[-1] = self.save(audit.encode({**original, "basis": other["basis"]}))
        self.reject("duplicate-claim")

    def test_completed_assessment_must_match(self):
        records = self.row["judge"]["claims"]["records"]
        receipt = audit.parse(self.blobs[records[-1]])
        reason = audit.parse(self.blobs[receipt["basis"]])
        reason["observed"]["delivery"] = False
        receipt["basis"] = self.save(audit.encode(reason))
        records[-1] = self.save(audit.encode(receipt))
        self.reject("falseClaim")

    def test_reused_stage_evidence(self):
        self.events[6]["data"]["proof"] = self.events[5]["data"]["proof"]
        self.record_claims(self.row)
        self.reject("duplicate-proof")

    def test_duplicate_path_in_one_group(self):
        for alias in ("work.txt", "WORK.txt"):
            self.events[4]["data"]["files"] = ["work.txt", alias]
            self.reject("duplicate-edit")

    def test_incomplete_open(self):
        original = self.events[0]
        for key in original:
            self.events[0] = {k: v for k, v in original.items() if k != key}
            self.reject("schema")
        for malformed in (None, [], 8):
            self.events[0] = malformed
            self.reject("schema")

    def test_malformed_transfer_slot(self):
        self.archive["transfer"]["slot"] = []
        self.reject("schema")

    def test_mismatched_control(self):
        self.archive["transfer"]["expectedDifference"] = self.row["judge"]["candidate"]
        self.archive["transfer"]["observedDifference"] = self.row["judge"]["candidate"]
        self.reject("control")


if __name__ == "__main__":
    unittest.main()
