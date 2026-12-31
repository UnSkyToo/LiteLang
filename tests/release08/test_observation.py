"""Synthetic ordering tests. No model, participant material, program execution or scoring."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/release08"))
from observation import Host, after_review, attest, digest, envelope, line, parse, persist
from trials_transport import open_trial, exchange


class Observation(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = p = Path(self.tmp.name).resolve()
        self.box = p / "inbox"
        (p / "source").mkdir()
        persist(p / "prompt.txt", b"non-evaluation fixture")
        self.data = "中7\n".encode()
        persist(p / "source/a.txt", self.data)
        self.policy = dict(slot="01a", source="source", prompt="prompt.txt", reviewer="fixture-review",
                           promptSha256=digest(b"non-evaluation fixture"),
                           files={"a.txt": digest(self.data)}, allowed=["a.txt"], tools=["read", "edit", "page"],
                           commands={}, envelopeSource=str(uuid4()))
        self.pin = digest(line(self.policy))
        persist(p / "policy.json", line(self.policy))
        self.session = str(uuid4())
        open_trial(p, self.pin)
        request = {"tool": "edit", "changes": [dict(path="a.txt", start=3, end=4,
                                                    sha256=digest(self.data), text="8")]}
        self.message(0, request)
        self.reply = exchange(p, self.pin, 0, digest((self.box / "0.state").read_bytes()), None)
        before = (self.box / "1.state").read_bytes()
        self.initial = digest(before)
        state = parse(before)
        self.assertEqual((p / "trial/candidates/1/a.txt").read_bytes(), "中8\n".encode())
        self.proof = dict(slot="01a", policy=self.pin, head=state["head"], revision=1,
                          candidate=state["candidate"], reviewer=self.policy["reviewer"],
                          evidence={"control": "fixture only"}, passed=False)

    def message(self, index, output):
        actual = (self.box / f"{index}.input").read_bytes()
        row = dict(thread=self.session, turn=str(uuid4()), model="gpt-6.3-astra", effort="high",
                   opened=1, finished=2, input=envelope(self.policy, actual).decode(),
                   output=json.dumps(output))
        persist(self.box / f"{index}.json", line(row))

    def review(self):
        original = self.path / "control.json"
        raw = line(self.proof)
        persist(original, raw)
        return attest(self.path, self.pin, self.initial, original, digest(raw))

    def test_review_before_delivery_does_not_mutate_message_or_preceding_checkpoint(self):
        registered = self.review()
        self.assertEqual((self.box / "1.input").read_bytes(), self.reply)
        self.assertEqual(digest((self.box / "1.state").read_bytes()), self.initial)
        self.message(1, {"answer": "incomplete", "claim": "incomplete"})
        result = after_review(self.path, self.pin, 1, self.initial, registered["proof"], registered["state"])
        self.assertTrue(result["finished"])
        host = Host(self.path / "trial", self.path / "policy.json", self.pin)
        host.close()
        host.commit()
        self.assertEqual([e["kind"] for e in host.events],
                         ["open", "model", "edit", "tool", "behavior", "model", "close"])
        self.assertFalse(host.events[4]["data"]["passed"])
        self.assertEqual(host.state["returned"], len(envelope(self.policy, self.reply)))

    def test_previously_received_answer_blocks_late_proof(self):
        self.message(1, {"answer": "incomplete"})
        with self.assertRaisesRegex(ValueError, "response already present"):
            self.review()

    def test_wrong_candidate_is_not_the_current_revision(self):
        self.proof["candidate"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "stale-behavior"):
            self.review()

    def test_wrong_reviewer_cannot_transfer_authority(self):
        self.proof["reviewer"] = "wrong"
        with self.assertRaisesRegex(ValueError, "reviewer"):
            self.review()

    def test_unpaired_output_rejected(self):
        reviewed = self.review()
        self.message(1, {"answer": "incomplete"})
        with self.assertRaisesRegex(ValueError, "missing review"):
            after_review(self.path, self.pin, 1, self.initial, "0" * 64, reviewed["state"])


if __name__ == "__main__":
    unittest.main()
