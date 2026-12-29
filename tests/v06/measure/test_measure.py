"""Independent byte fixtures, protocol faults and observation boundaries for A30/A34."""
import json
import os
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools"))
import v06_bench as bench
import v06_repro as repro
from v06_measure import common, images, workload


def symbols():
    guid = bytes(range(16))
    pdb = bytearray(512 * 6)
    pdb[:32] = b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0"
    struct.pack_into("<6I", pdb, 32, 512, 1, 6, 16, 0, 3)
    struct.pack_into("<I", pdb, 1536, 4)
    struct.pack_into("<4I", pdb, 2048, 2, 0, 28, 5)
    struct.pack_into("<III16s", pdb, 2560, 20000404, 0, 3, guid)
    pe = bytearray(1024)
    pe[:2] = b"MZ"
    struct.pack_into("<I", pe, 60, 128)
    struct.pack_into("<4sHHI8xH", pe, 128, b"PE\0\0", 0x8664, 1, 0x76543210, 240)
    struct.pack_into("<H14xI4xQ", pe, 152, 0x20b, 0x1010, 0x140000000)
    struct.pack_into("<I", pe, 260, 16)
    struct.pack_into("<II", pe, 312, 0x1040, 28)
    struct.pack_into("<8s4xIII", pe, 392, b".text", 0x1000, 512, 512)
    struct.pack_into("<III4xI", pe, 584, 0, 2, 30, 640)
    struct.pack_into("<4s16sI6s", pe, 640, b"RSDS", guid, 3, b"x.pdb\0")
    mapping = (b" Timestamp is 76543210 (reproducible build file hash)\r\n"
               b" Preferred load address is 0000000140000000\r\n entry point at 0001:00000010\r\n")
    return dict(exe=pe, pdb=pdb, map=mapping, ir=b"define i32 @f() { ret i32 7 }\n", object=b"obj")


def put(folder, name, data):
    path = folder / name
    path.write_bytes(data)
    return path


def phases(state, reason):
    return [dict(phase=k, result=state, reason=reason, elapsed_us=3)
            for k in ("emit", "object", "link")]


class Check(unittest.TestCase):
    def setUp(self):
        base = common.ROOT / "target/v06/repro"
        base.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=base)
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.report = dict(comparisons=[], matches=[], commands=[], report=str(self.base / "report.json"))

    def pair(self, name, **changes):
        folder = self.base / name
        folder.mkdir()
        paths = {k: put(folder, k, v) for k, v in {**symbols(), **changes}.items()}
        members = {"app": paths}
        return members, repro.archive(folder / "set.zip", members)

    def test_unreferenced_pdb_and_map_header_differences_are_still_reported(self):
        values = symbols()
        values["pdb"][511] = 1
        values["map"] += b"\n"
        repro.inspect_pair(self.report, "seed", self.pair("a"), self.pair("b", **values))
        rows = self.report["comparisons"]
        self.assertEqual([r["layer"] for r in rows if not r["equal"]], ["map", "pdb"])
        self.assertEqual(rows[4]["first_difference"]["offset"], 511)
        self.assertTrue(all(m["pdb_matches"] and m["map"]["matches"] for m in self.report["matches"]))

    def test_mismatched_age_guid_and_map_must_fail(self):
        original = self.pair("a")
        for i, (key, offset) in enumerate((("pdb", 2568), ("pdb", 2572), ("map", 14), ("map", -3))):
            bad = bytearray(symbols()[key])
            bad[offset] ^= 1
            with self.subTest(key=key, offset=offset), self.assertRaises(common.Failure):
                repro.inspect_pair(self.report, "seed", original, self.pair(str(i), **{key: bad}))

    def test_raw_divergence_and_eof(self):
        original = self.pair("a")
        modified = self.pair("b", object=b"obj\0")
        with self.assertRaises(common.Failure) as caught:
            repro.inspect_pair(self.report, "seed", original, modified)
        self.assertEqual((caught.exception.code, caught.exception.status), (1, "diverged"))
        first = self.report["first_difference"]
        self.assertEqual((first["layer"], first["offset"], first["left"], first["right"]),
                         ("object", 3, None, 0))
        self.assertEqual(modified[0]["app"]["object"].read_bytes(), b"obj\0")
        self.assertEqual(repro.reason("exe", symbols()["exe"], 136), "PE timestamp or /Brepro hash")
        self.assertIn("CodeView", repro.reason("exe", symbols()["exe"], 660))
        self.assertIn("stream 1", images.pdb_field(symbols()["pdb"], 2572))

    def test_zip_metadata_and_separate_archive_fault(self):
        a, b = self.pair("a"), self.pair("b")
        self.assertEqual(a[1].read_bytes(), b[1].read_bytes())
        with zipfile.ZipFile(a[1]) as z:
            info = z.getinfo("app.exe")
            self.assertEqual(info.date_time, (2000, 1, 1, 0, 0, 0))
            self.assertEqual((info.create_system, info.external_attr), (0, 32))
            self.assertEqual(z.read("app.exe"), symbols()["exe"])
        with zipfile.ZipFile(b[1], "a") as z:
            z.comment = b"not identical"
        with self.assertRaises(common.Failure):
            repro.inspect_pair(self.report, "seed", a, b)
        self.assertEqual(self.report["first_difference"]["layer"], "archive")

    def test_cache_disabled_requires_evidence(self):
        seed = dict(cache=dict(enabled=False), outputs=[dict(phases=phases("rebuilt", "disabled"))])
        repro.no_cache(self.base, seed, "seed")
        seed["outputs"][0]["phases"][1]["result"] = "hit"
        with self.assertRaises(common.Failure):
            repro.no_cache(self.base, seed, "seed")
        native = dict(cache="disabled", phases=[dict(stage=k, exit=0) for k in ("opt", "llc", "link")])
        repro.no_cache(self.base, native, "selfhost")
        (self.base / ".lite/cache").mkdir(parents=True)
        with self.assertRaises(common.Failure):
            repro.no_cache(self.base, native, "selfhost")

    def test_real_request_shape_and_omitted_target(self):
        project = put(self.base, "lite.toml", b'[project]\nsource="src"\n[targets]\nz="z"\na="a"\n')
        put(self.base, common.LOCK, b"lock")
        (self.base / "src").mkdir()
        put(self.base / "src", "a.lite", b"\xef\xbb\xbf// raw\r\n")
        put(self.base / "src", "z.lite", b"int Main() { return 0; }")
        put(self.base / "src", "stale.exe", b"stale")
        files, targets = repro.snapshot(project)
        self.assertNotIn("src/stale.exe", files)
        calls = []

        def mock_run(report, folder, args, **kwargs):
            calls.append((folder, args, kwargs["creation_order"]))
            self.assertFalse((folder / ".lite").exists())
            self.assertEqual((folder / "src/a.lite").read_bytes(), b"\xef\xbb\xbf// raw\r\n")
            config = dict(profile="release", platform="windows-x64", debug="lines", linker="msvc",
                          reproducible=True, no_gc=False, test_runtime=False)
            rows = []
            for target in ["a", "z"]:
                root = folder / ".lite" / target
                root.mkdir(parents=True)
                paths = {k: str(put(root, k, v)) for k, v in symbols().items()}
                rows.append(dict(target=target, output=paths["exe"], artifacts=paths,
                                 phases=phases("rebuilt", "disabled")))
            side = kwargs["side"]
            return dict(configuration=config, locked=True, cache=dict(enabled=False),
                        jobs=side, timings=dict(workers=side), outputs=rows if len(calls) < 3 else rows[:1])

        def invoke(base, side):
            return repro.build(self.report, base, project.name, "seed", "lite.exe",
                               files, sorted(targets), side, False)

        with patch.object(repro, "run", mock_run), patch.object(repro, "locked_inputs", return_value={}), \
                patch.object(repro, "result", lambda data, _: data):
            repro.inspect_pair(self.report, "seed", invoke(self.base, 1), invoke(self.base, 2))
            with self.assertRaisesRegex(common.Failure, "missing"):
                invoke(self.base / "omitted", 1)
        self.assertNotEqual(calls[0][0], calls[1][0])
        self.assertEqual(calls[0][2], list(reversed(calls[1][2])))
        for i, (_, args, _) in enumerate(calls[:2], start=1):
            self.assertEqual(args[args.index("--jobs")+1], str(i))
            for flag in ("--reproducible", "--no-cache", "--all-targets", "--locked"):
                self.assertIn(flag, args)

    def test_lock_rejects_changed_precompiled_input(self):
        exe = put(self.base, "lite.exe", b"compiler")
        lib = self.base / "lib"
        lib.mkdir()
        rt = put(lib, "lite_rt.lib", b"prebuilt runtime")
        lock = ("seed=" + common.file_info(exe)["sha256"] + "\nrt=" + common.file_info(rt)["sha256"]).encode()
        with patch.dict(os.environ, LITE_TOOLCHAIN=str(self.base)):
            repro.locked_inputs(exe, "seed", lock)
            rt.write_bytes(b"changed")
            with self.assertRaisesRegex(common.Failure, "runtime identity"):
                repro.locked_inputs(exe, "seed", lock)

    def test_wrong_compiler_is_rejected_before_version_probe(self):
        path = put(self.base, "native.exe", b"unlocked")
        with patch.dict(os.environ, LITE_VERIFY_NATIVE=str(path)), patch.object(common, "run") as run:
            with self.assertRaisesRegex(common.Failure, "native identity"):
                common.compiler(self.report, "selfhost", b"native=wrong\n")
            run.assert_not_called()

    def test_package_size_requires_matching_compilers(self):
        path = self.base / "candidate.zip"
        with zipfile.ZipFile(path, "x") as bundle:
            bundle.writestr("lite.exe", b"seed")
            bundle.writestr("native.exe", b"selfhost")
        ids = {"lite.exe": common.describe(b"seed"), "native.exe": common.describe(b"selfhost")}
        self.assertEqual(bench.package_info(path, ids)["uncompressed_bytes"], 12)
        ids["native.exe"] = common.describe(b"old")
        with self.assertRaises(common.Failure):
            bench.package_info(path, ids)

    def test_invalid_headers_and_cross_root_artifacts(self):
        for raw in (b"", bytes(1024), symbols()["pdb"][:-1]):
            with self.assertRaises(common.Failure):
                images.pdb_info(raw)
        with self.assertRaises(common.Failure):
            images.pe_info(bytes(1024))
        item = dict(artifacts=dict(exe=str(put(self.base, "old.exe", b"a"))))
        (self.base / "other").mkdir()
        with self.assertRaises(common.Failure):
            common.artifacts(self.base / "other", item, ["exe"])

    def test_status_and_backend(self):
        path = put(self.base, "stdout", b'{"status":"unsupported"}')
        row = dict(index=0, exit=2, stdout=path, stderr=put(self.base, "stderr", b""))
        with self.assertRaises(common.Failure) as error:
            common.result(row, "selfhost")
        self.assertEqual(error.exception.status, "unsupported")
        row["exit"] = 0
        path.write_bytes(json.dumps(dict(ok=True, version=2, backend="seed")).encode())
        with self.assertRaisesRegex(common.Failure, "backend"):
            common.result(row, "selfhost")

    def test_unchanged_metadata_cannot_hide_old_behavior(self):
        path = put(self.base, "scan.lite", b"// x\n" + workload.RULE)
        before = path.stat()
        record = workload.edit(path)
        self.assertEqual(path.stat().st_mtime_ns, before.st_mtime_ns)
        self.assertEqual(record["before"]["bytes"], record["after"]["bytes"])
        row = dict(index=0, probe=False, exit=0)
        with self.assertRaisesRegex(common.Failure, "wrong stdout"):
            workload.check(row, workload.expected(1), b"", workload.expected(1, True))
        self.assertFalse(row["valid"])
        self.assertGreater(row["first_difference"]["offset"], 0)
        self.assertEqual(workload.expected(0), b'{"kind":"Eof","start":0,"end":0}\n')

    def test_extra_output_and_probe_leaks(self):
        row = dict(index=0, probe=True, exit=0)
        log = b"lite:copy bytes=8\nlite:list copies=0 retains=0 releases=0\nlite:alloc calls=1 live=0\n"
        workload.check(row, b"", log, b"")
        self.assertEqual(row["counters"]["text_copy_bytes"], 8)
        for bad in (log+b"\n", log.replace(b"live=0", b"live=1"), b""):
            with self.assertRaises(common.Failure):
                workload.check(row, b"", bad, b"")
        row["probe"] = False
        with self.assertRaises(common.Failure):
            workload.check(row, b"", log, b"")

    def test_cache_and_statistics_separate_warmups_and_probes(self):
        hit = dict(cache=dict(enabled=True), phases=phases("hit", "unchanged_inputs"))
        bench.stages(hit, "seed", "repeat")
        with self.assertRaises(common.Failure):
            bench.stages(hit, "seed", "incremental")
        rows = [dict(index=i, engine="old", phase="run", iteration=i, wall_ns=t, peak_working_set_bytes=4)
                for i, t in enumerate([5000, 200, 100, 1000])]
        rows.append(dict(phase="probe", iteration=1))
        stats = bench.summarize(rows)["old.run"]["wall_ns"]
        self.assertEqual(stats, dict(n=3, median=200, min=100, max=1000, mad=100, samples=[200, 100, 1000]))
        self.assertEqual(bench.rotate(["a", "b", "c"], 2), ["c", "a", "b"])


if __name__ == "__main__":
    unittest.main()
