"""Independent A32 observer self-tests. All file changes stay in a new test directory."""
from pathlib import Path
import shutil
import sys
import tempfile
from types import SimpleNamespace
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
from v06_bootstrap import corpus, evidence, isolation, wintrace


def fresh():
    parent = ROOT / "target/v06/isolation"
    parent.mkdir(parents=True, exist_ok=True)
    return Path(tempfile.mkdtemp(dir=parent, prefix="test-"))


class Controls(unittest.TestCase):
    def test_variants(self):
        original = list(corpus.variants("original"))
        self.assertEqual(len(original), 10)
        self.assertEqual(original[0][3], b'{"kind":"Symbol","start":0,"end":2}\n'
                                         b'{"kind":"Eof","start":2,"end":2}\n')
        self.assertIn("中\\u000a".encode(), original[4][3])
        self.assertEqual(original[6][3], b'{"kind":"Error","code":"E0000","start":0,"end":1}\n')
        for change, names in (("arrow", ["arrow"]), ("held", ["range", "hole"]), ("restore", [])):
            self.assertEqual([a[0] for a, b in zip(original, corpus.variants(change)) if a != b], names)
        data = (ROOT / "selfhost" / corpus.SCANNER).read_bytes()
        for label in ("arrow", "held", "invalid"):
            with self.assertRaises(ValueError):
                corpus.mutate(data + data, label)

    def test_wire(self):
        m = corpus.harness()
        data, events = m.sequence([("StringStart", '"'), ("Text", r"\\n\n", "\\n\n"),
                                   ("StringEnd", '"')])
        raw = corpus.wire(events)
        self.assertIn(b'"value":"\\\\n\\u000a"', raw)
        self.assertEqual(m.decode_events(raw, data), events)
        for bad in (raw + raw, raw[:-1], raw[::-1], raw.replace(b"kind", b"kind\":\"x\",\"kind")):
            self.assertIsNotNone(corpus.difference(raw, bad))
            with self.assertRaises(ValueError):
                m.decode_events(bad, data)
        with self.assertRaises(isolation.Violation):
            evidence.decode(b'{"ok":false,"ok":true}')

    def test_lock(self):
        fields = {**isolation.FIXED, **dict.fromkeys(isolation.REQUIRED | isolation.LIBS, "a" * 64)}
        raw = "".join(f"{k}={v}\n" for k, v in fields.items()).encode()
        self.assertEqual(isolation.lock_fields(raw), fields)
        for bad in (raw + raw, raw[:-1], raw.replace(b"native=", b"fake="),
                    raw.replace(b"abi=lite", b"abi=bad"), raw + b"dep.link.../a.dll=" + b"a"*64 + b"\n"):
            with self.assertRaises(isolation.Violation):
                isolation.lock_fields(bad)

    def test_publication(self):
        work = fresh()
        path = work / ".lite/current.json"
        path.parent.mkdir()
        path.write_bytes(b"previous")
        old = evidence.inventory(work)
        reject = dict(ok=False, status="source_error", publication="not_published",
                      diagnostics=[dict(code="E0103", primary=dict(file="scan.lite", start=7, end=20))])
        evidence.rejected_build(work, old, reject, 7)
        for bad in (dict(ok=True), dict(output="old.exe"), dict(diagnostics=[])):
            with self.assertRaises(isolation.Violation):
                evidence.rejected_build(work, old, {**reject, **bad}, 7)
        path.write_bytes(b"replaced")
        with self.assertRaises(isolation.Violation):
            evidence.rejected_build(work, old, reject, 7)
        path.write_bytes(b"previous")
        (path.parent / "fake.exe").write_bytes(b"old")
        with self.assertRaises(isolation.Violation):
            evidence.rejected_build(work, old, reject, 7)
        with self.assertRaises(isolation.Violation):
            evidence.result_path(work, str(path.parent / ".." / ".lite" / path.name))

    def test_trace_semantics(self):
        driver, source = Path("native.exe"), Path("lexer.lite")
        tools = SimpleNamespace(tools={x: Path(x + ".exe") for x in ["opt", "llc", "link"]},
                                runtime=Path("lite_rt.lib"))
        events = []

        def step(pid, exe, argv, reads, writes):
            events.append(dict(kind="start", pid=pid, parent=1, path=str(exe), argv=[str(exe), *argv]))
            for paths, mask in [(reads, 1), (writes, 2)]:
                for p in paths:
                    events.append(dict(kind="open", path=str(p), file_id=str(p), pid=pid, access=mask))

        step(1, driver, [], [source], ["program.ll"])
        step(2, "opt.exe", ["-passes=verify,default<O2>,verify"], ["program.ll"], ["verified.ll"])
        step(3, "llc.exe", ["-O=2", "-filetype=obj", "-mcpu=x86-64"], ["verified.ll"], ["program.obj"])
        step(4, "link.exe", ["/Brepro"], ["program.obj", tools.runtime], ["program.exe", "program.map"])
        events.extend(dict(kind="exit", pid=i, code=0) for i in (2, 3, 4, 1))

        def audit(rows, profile="release"):
            isolation.audit(rows, driver, tools, [source], profile, False)

        audit(events)
        renamed = list(events)
        renamed[2] = dict(events[2], path=".lite-temporary")
        audit(renamed)
        substituted = list(events)
        substituted[4] = dict(events[4], file_id="old-program.ll")
        with self.assertRaises(isolation.Violation):
            audit(substituted)
        for i in range(len(events)):
            with self.assertRaises(isolation.Violation):
                audit(events[:i] + events[i+1:])
        for rows in (events[::-1], events * 2, events[:-1] + [dict(events[-1], code=1)]):
            with self.assertRaises(isolation.Violation):
                audit(rows)
        with self.assertRaises(isolation.Violation):
            audit(events, "size")

    def test_mir_and_instances(self):
        names = sorted(evidence.LEXER)
        doc = dict(version=2, backend="selfhost", target="lexer", abi="lite-win64-6",
                   mir=dict(verified=True, bodies=5, blocks=5, locals=0, instructions=0),
                   instances=[dict(id=i, name=name) for i, name in enumerate(names)],
                   edges=[{"from": names.index(a), "to": names.index(b)}
                          for a, b in (("ScanCode", "EmitTokenAndParts"), ("EmitTokenAndParts", "ScanCode"))])
        graph = dict(version=2, command="emit_mir", target="lexer", snapshot="input", layouts=[{}],
                     instances=[dict(identity=dict(instance=i, function=n), abi=dict(external=False))
                                for i, n in enumerate(names)],
                     bodies=[dict(instance=i, stage="concrete", entry=0, code=[], locals=[],
                                  blocks=[dict(block=0, first=0, end=0, term="return")]) for i in range(5)])
        self.assertEqual(evidence.graph_facts(graph), evidence.instance_facts(doc, True))
        with self.assertRaises(isolation.Violation):
            evidence.instance_facts(dict(doc, edges=doc["edges"][:1]), True)
        with self.assertRaises(isolation.Violation):
            evidence.instance_facts(dict(doc, mir=dict(doc["mir"], verified=False)), True)
        with self.assertRaises(isolation.Violation):
            evidence.graph_facts(dict(graph, bodies=graph["bodies"][:-1]))


class Live(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = fresh()
        print("live observations", cls.folder, flush=True)
        cls.driver = cls.folder / "lite.exe"
        seed = next(p for p in (ROOT / "target/v06/seed/lite.exe", ROOT / "target/debug/lite.exe",
                                ROOT / "target/release/lite.exe") if p.exists())
        shutil.copyfile(seed, cls.driver)
        cls.work = cls.folder / "测试 work"
        cls.work.mkdir()
        cls.src = cls.work / "probe.lite"
        cls.src.write_bytes(b"int Main() { return 42; }\n")
        cls.tools = SimpleNamespace(tools={}, root=cls.folder / "tools", files={})
        cls.env = isolation.clean_env(cls.work)

    def test_handles(self):
        gate = isolation.Boundary(self.driver, self.work, self.tools)
        cmd = [self.driver, "check", self.src]
        code, events = wintrace.run(cmd, self.work, self.env, self.folder / "ok", gate.allowed,
                                    policy=gate)
        self.assertEqual(code, 0)
        self.assertEqual(events[0]["argv"], list(map(str, cmd)))
        self.assertTrue(any(e["kind"] == "open" and e["path"] == str(self.src)
                            and e["file_id"] and e["access"] & isolation.READ for e in events))

    def test_forbidden_read(self):
        forbidden = self.folder / "answer.lite"
        forbidden.write_bytes(self.src.read_bytes())
        gate = isolation.Boundary(self.driver, self.work, self.tools)
        with self.assertRaisesRegex(isolation.Violation, "answer.lite"):
            wintrace.run([self.driver, "check", forbidden], self.work, self.env,
                         self.folder / "outside", gate.allowed, policy=gate)

    def test_child(self):
        # Python is the test fixture parent only. It is never on an A32 allowlist.
        exe = Path(sys.executable).resolve()
        cmd = [exe, "-IB", "-c", "import sys,subprocess;sys.exit(subprocess.call(sys.argv[1:]))",
               self.driver, "check", self.src]
        with self.assertRaisesRegex(ValueError, "unexpected process"):
            wintrace.run(cmd, self.work, self.env, self.folder / "denied", [exe])
        code, events = wintrace.run(cmd, self.work, self.env, self.folder / "tree", [exe, self.driver])
        self.assertEqual(code, 0)
        parent, child = [e for e in events if e["kind"] == "start"]
        self.assertEqual(parent["pid"], child["parent"])
        self.assertTrue(any(e["kind"] == "open" and e["path"] == str(self.src)
                            and e["pid"] == child["pid"] for e in events))

    def test_timeout(self):
        exe = Path(sys.executable).resolve()
        with self.assertRaises(TimeoutError):
            wintrace.run([exe, "-IB", "-c", "import time;time.sleep(60)"], self.work, self.env,
                         self.folder / "timeout", [exe], timeout=1)


if __name__ == "__main__":
    unittest.main(verbosity=2)
