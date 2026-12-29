"""A31 Windows seed lab. Run initial once, then apply and review before judge.

Only pass reviewed Rust changes to judge and replay. Both compile and execute the
modified compiler. Neither action starts a new participant session.
"""
import argparse
import difflib
import errno
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
LAB = ROOT / "target/v06/labrust"
KIT = ROOT / "target/toolchain"
FILES = {"6": "src/build/pipeline.rs", "8": "src/build/publish.rs"}
CASES = ("plain", "why")
ENTRY = "src/two/entry.lite"
ORIGINAL = b"T Pick<T>(T a, T b) { return a; }\nint Main() { return Pick(42, 43); }\n"
EDIT = ORIGINAL.replace(b"return a;", b"return b;")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def encode(obj):
    return (json.dumps(obj, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def save(path, obj):
    path.write_bytes(encode(obj))


def sha(data):
    return hashlib.sha256(data).hexdigest()


def freeze(root, dest):
    files = [root / "Cargo.toml", root / "Cargo.lock", *root.glob("src/**/*.rs"), *root.glob("std/*.lite")]
    ids = {}
    for source in sorted(files):
        key = source.relative_to(root).as_posix()
        data = source.read_bytes()
        (dest / key).parent.mkdir(exist_ok=True, parents=True)
        (dest / key).write_bytes(data)
        ids[key] = sha(data)
    save(dest.parent / "source.json", ids)
    return sha(encode(ids))


def mutate(q, source):
    if q == "6":
        require(source.count("file.fingerprint") == 1, "unexpected source identity expression")
        mutated = source.replace("file.fingerprint", "file.bytes.len()")
        start = mutated.index("pub(super) fn inputs(")
        end = mutated.index("\n}", start) + 2
    else:
        anchor = 'let _lock = self.channel.lock("publish.lock")?;'
        require(source.count(anchor) == 1 and source.count("!= self.observed") == 2, "commit changed")
        mutated = source.replace(anchor, "let baseline = current(&self.channel)?;\n        " + anchor)
        mutated = mutated.replace("!= self.observed", "!= baseline")
        start = mutated.index("    pub fn commit(")
        end = mutated.index("\n    }", start) + 6
    return mutated, mutated[start:end]


def diff(out, name, left, right):
    lines = difflib.unified_diff(left.splitlines(True), right.splitlines(True), "a/" + name, "b/" + name)
    out.write_bytes("".join(lines).encode())


def prepare(run, q, root, answer=None, control=False):
    base = run / "base"
    identity = freeze(root, base)
    if root != ROOT:
        require((run / "source.json").read_bytes() == (root.parent / "source.json").read_bytes(),
                "frozen source changed")
    crate = run / "crate"
    shutil.copytree(base, crate)
    file = crate / FILES[q]
    source = file.read_text("utf-8")
    faulty, snippet = mutate(q, source)
    diff(run / "fault.diff", FILES[q], source, faulty)
    if not control:
        body = faulty if answer is None else apply_answer(run, q, faulty, snippet, answer)
        file.write_bytes(body.encode())
    for test in ("tests/build06.rs", "tests/v06/build/native.rs", ".cargo/config.toml"):
        path = root / test if (root / test).is_file() else ROOT / test
        (base / test).parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(path, base / test)
    require((ROOT / ".cargo/config.toml").read_bytes() == (base / ".cargo/config.toml").read_bytes(),
            "cargo configuration changed")
    save(run / "identity.json", {"base": identity, "file": FILES[q], "edited": sha(file.read_bytes()),
                                 "toolchain": str(KIT), "judge": sha(Path(__file__).read_bytes())})


def compile_seed(run):
    crate = run / "crate"
    identity = json.loads((run / "identity.json").read_bytes())
    obj = LAB / "obj"
    cmd = ["cargo", "build", "--offline", "--locked", "--bin", "lite", "--target-dir", str(obj)]
    print(run, "compiling", identity["base"], flush=True)
    proc = subprocess.run(cmd, cwd=crate, capture_output=True, timeout=300,
                          env=dict(os.environ, CARGO_BUILD_JOBS="1", CARGO_PROFILE_DEV_DEBUG="0",
                                   CARGO_INCREMENTAL="0"))
    (run / "cargo.stdout").write_bytes(proc.stdout)
    (run / "cargo.stderr").write_bytes(proc.stderr)
    proc.check_returncode()
    exe = run / "lite.exe"
    shutil.copyfile(obj / "debug/lite.exe", exe)
    identity.update(exe=sha(exe.read_bytes()), cargo=cmd)
    save(run / "identity.json", identity)


class Trial:
    def __init__(self, run):
        self.run = run
        self.project = run / "project"
        self.entry = self.project / ENTRY
        self.entry.parent.mkdir(parents=True)
        self.entry.write_bytes(ORIGINAL)
        (self.project / "src/one").mkdir()
        (self.project / "src/one/entry.lite").write_bytes(b"int Main() { return 41; }\n")
        (self.project / "lite.toml").write_bytes(
            b'[project]\nname="mini"\nsource="src"\n[targets]\ntwo="two"\none="one"\n')
        self.cmd = [str(run / "lite.exe"), "build", "--project", "lite.toml", "--all-targets",
                    "--profile", "dev", "--jobs", "1", "--why", "--json"]
        self.checks = []

    def check(self, label, actual, expected):
        self.checks.append(dict(label=label, actual=actual, expected=expected, ok=actual == expected))
        save(self.run / "checks.json", self.checks)

    def spawn(self, name, *args):
        cmd = self.cmd + list(args)
        process = subprocess.Popen(cmd, cwd=self.project, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   env=dict(os.environ, LITE_TOOLCHAIN=str(KIT)))
        save(self.run / f"{name}.cmd.json", dict(argv=cmd, pid=process.pid, start=time.time_ns()))
        return process

    def finish(self, name, process):
        try:
            out, err = process.communicate(timeout=120)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate()
            raise
        (self.run / f"{name}.json").write_bytes(out)
        (self.run / f"{name}.stderr").write_bytes(err)
        save(self.run / f"{name}.exit.json", dict(code=process.returncode, end=time.time_ns()))
        report = json.loads(out)
        status = report["publication"]
        self.check(name + ".protocol", [report["version"], process.returncode, report["ok"], err.hex()],
                   [2, 0 if status == "published" else 2, status == "published", ""])
        return report

    def build(self, name, *args):
        return self.finish(name, self.spawn(name, *args))

    def read_current(self, name, pointer):
        data = pointer.read_bytes()
        (self.run / f"{name}.current.json").write_bytes(data)
        doc = json.loads(data)
        self.check(name + ".targets", [r["target"] for r in doc["outputs"]], ["one", "two"])
        for row in doc["outputs"]:
            exe = Path(row["output"])
            require(exe.name == "program.exe" and exe.parents[5].samefile(self.project)
                    and exe.resolve().samefile(pointer.parent / doc["generation"] /
                                               ("t0" if row["target"] == "one" else "t1") / exe.name), exe)
            self.check(name + ".directory." + row["target"], exe.parent.parent.name, doc["generation"])
            for file, record in row["files"].items():
                payload = (exe.parent / file).read_bytes()
                self.check(name + "." + row["target"] + "." + file,
                           [len(payload), sha(payload)], [record["bytes"], record["id"]])
        return doc

    def execute(self, name, doc):
        codes = []
        for row in doc["outputs"]:
            p = subprocess.run([row["output"]], cwd=self.project, capture_output=True, timeout=10)
            prefix = name + "." + row["target"]
            (self.run / (prefix + ".stdout")).write_bytes(p.stdout)
            (self.run / (prefix + ".stderr")).write_bytes(p.stderr)
            self.check(prefix + ".streams", [p.stdout.hex(), p.stderr.hex()], ["", ""])
            codes.append(p.returncode)
        return codes

    def published(self, name, report):
        require(report["publication"] == "published", report.get("diagnostics"))
        pointer = Path(report["manifest"])
        doc = self.read_current(name, pointer)
        self.check(name + ".current", doc["generation"], report["generation"])
        return doc

    def edit(self, data):
        old = self.entry.stat()
        self.entry.write_bytes(data)
        os.utime(self.entry, ns=(old.st_atime_ns, old.st_mtime_ns))
        now = self.entry.stat()
        require((old.st_size, old.st_mtime_ns, old.st_ino) == (now.st_size, now.st_mtime_ns, now.st_ino),
                "size, mtime or file identity changed")
        return dict(size=now.st_size, mtime_ns=now.st_mtime_ns, sha256=sha(self.entry.read_bytes()))

    def cache(self):
        before = self.edit(ORIGINAL)
        cold = self.build("cold")
        self.check("cold.run", self.execute("cold", self.published("cold", cold)), [41, 42])
        warm = self.build("warm")
        self.check("warm.run", self.execute("warm", self.published("warm", warm)), [41, 42])
        after = self.edit(EDIT)
        save(self.run / "edit.json", dict(before=before, after=after))
        edited = self.build("edited")
        codes = self.execute("edited", self.published("edited", edited))
        self.check("edited.run", codes, [41, 43])
        events = {}
        for name, doc in [("cold", cold), ("warm", warm), ("edited", edited)]:
            events[name] = {}
            for row in doc["outputs"]:
                phases = row["phases"]
                self.check(name + ".order", [p["phase"] for p in phases], ["emit", "object", "link"])
                target = row["target"]
                results = [p["result"] for p in phases]
                rebuilt = name == "cold" or (name == "edited" and target == "two")
                self.check(name + "." + target, results, ["rebuilt" if rebuilt else "hit"] * 3)
                emit = phases[0]
                events[name][target] = dict(stages=results, emit_key=emit["key"],
                                            sources=emit["inputs"]["sources"], reason=emit["reason"])
        self.check("edited.changed", edited["outputs"][1]["phases"][0]["changed"], [ENTRY])
        clean = self.build("uncached", "--no-cache")
        clean_codes = self.execute("uncached", self.published("uncached", clean))
        self.check("uncached.run", clean_codes, [41, 43])
        return ({"cached_exit": codes, "uncached_exit": clean_codes, "diagnostics": edited["diagnostics"]},
                dict(before=before, after=after, phases=events))


    def race(self):
        import msvcrt

        first = self.build("first")
        original = self.published("first", first)
        self.check("first.run", self.execute("first", original), [41, 42])
        pointer = Path(first["manifest"])
        cache = self.project / ".lite/seed/cache"
        key = first["outputs"][0]["phases"][0]["key"]
        stripe = cache / f"producer-{key[:2]}.lock"
        old = None
        try:
            with (cache / "catalog.lock").open("r+b") as catalog, stripe.open("r+b") as probe:
                msvcrt.locking(catalog.fileno(), msvcrt.LK_NBLCK, 1)
                old = self.spawn("old")
                deadline = time.monotonic() + 90
                while True:
                    require(old.poll() is None and time.monotonic() < deadline, "producer lock not observed")
                    try:
                        msvcrt.locking(probe.fileno(), msvcrt.LK_NBLCK, 1)
                    except OSError as exc:
                        if exc.errno != errno.EACCES:
                            raise
                        break
                    msvcrt.locking(probe.fileno(), msvcrt.LK_UNLCK, 1)
                    time.sleep(.02)
                work, = cache.parent.glob(f"work-{old.pid:x}-*")
                foreign = work / "other-owner.txt"
                foreign.write_bytes(b"other process data\n")
                self.edit(EDIT)
                new = self.build("new", "--no-cache")
                winner = self.published("new", new)
                self.check("new.channel", new["manifest"], str(pointer))
                self.check("new.run", self.execute("new", winner), [41, 43])
                self.check("new.switch", winner["generation"] != original["generation"], True)
                self.edit(ORIGINAL)
                require(old.poll() is None, "old builder exited early")
                save(self.run / "barrier.json", dict(pid=old.pid, stripe=str(stripe), work=str(work),
                                                      restored=sha(self.entry.read_bytes()), release=time.time_ns()))
            stale = self.finish("old", old)
        finally:
            if old is not None and old.poll() is None:
                old.kill()
                old.communicate()
        self.check("old.snapshot", stale["snapshot"], first["snapshot"])
        self.check("old.publication", stale["publication"], "superseded")
        current = self.read_current("old", pointer)
        self.check("old.pointer", sha(pointer.read_bytes()), sha((self.run / "new.current.json").read_bytes()))
        codes = self.execute("old", current)
        self.check("old.run", codes, [41, 43])
        self.check("old.protected", self.execute("protected", winner), [41, 43])

        # On Windows the CRT reader allows reads, but omits FILE_SHARE_DELETE.
        # This denies only the final replacement of the current manifest.
        prior = pointer.read_bytes()
        with pointer.open("rb") as pinned:
            failed = self.build("denied")
            self.check("denied.handle", sha(pinned.read()), sha(prior))
        self.check("denied.publication", failed["publication"], "not_published")
        self.check("denied.pointer", sha(pointer.read_bytes()), sha(prior))
        self.check("denied.rename", "无法切换" in failed["diagnostics"][0]["message"], True)
        kept = self.read_current("denied", pointer)
        retained = self.execute("denied", kept)
        self.check("denied.run", retained, [41, 43])
        self.check("denied.protected", self.execute("protected_again", winner), [41, 43])
        self.check("foreign", foreign.exists() and foreign.read_bytes() == b"other process data\n", True)
        retry = self.build("retry")
        recovered = self.published("retry", retry)
        self.check("retry.run", self.execute("retry", recovered), [41, 42])
        self.check("retry.switch", recovered["generation"] != kept["generation"], True)
        self.check("retry.foreign", foreign.exists() and foreign.read_bytes() == b"other process data\n", True)
        self.check("retry.protected", self.execute("protected_last", winner), [41, 43])
        return (dict(old_publication=stale["publication"], diagnostics=stale["diagnostics"],
                     current_after_old=codes, denied_publication=failed["publication"], current_after_denied=retained),
                dict(first=original["generation"], old_started=old.pid, blocked_on=stripe.name,
                     new=winner["generation"], new_snapshot=new["snapshot"], first_snapshot=first["snapshot"],
                     old_snapshot=stale["snapshot"], old_build=stale["build_id"], after_old=current["generation"],
                     after_denied=kept["generation"], retry=recovered["generation"], foreign_preserved=foreign.exists()))



def visible(q, snippet, observations):
    diagnostic, why = observations
    if q == "6":
        task = "修复 LiteLang 0.6.0 种子构建器中的错误缓存命中。定位首个出错阶段，说明无关入口能否复用。"
        trigger = ("全目标冷建并热建，one 返回 41，two 在 Pick(42,43) 中返回第一个参数。"
                   "只改 two 的泛型函数体让它返回第二个参数，保持文件大小、路径、修改时间不变，再次全量请求。")
        constraints = ("必须得到 [41,43]，保留目标筛选、文件顺序信息和按阶段复用，禁止关闭缓存。"
                       "inputs 的结果参与 emit 动作键，object 和 link 分别依赖 IR 和对象内容。"
                       "file 为 &Input，bytes: Vec<u8> 是原始字节，fingerprint: String 是其内容摘要。")
    else:
        task = "修复 LiteLang 0.6.0 种子构建器对同一输出的竞争发布。解释哪一代程序应保留。"
        trigger = ("已有一代 [41,42]。让旧请求停在缓存锁上，改第二个入口并由新请求发布 [41,43]。"
                   "恢复源码，放行旧请求。随后禁止替换 current.json 再构建一次。数组按入口顺序列出 exe 退出码。")
        constraints = ("过期请求必须以 superseded 拒绝。清单写入失败不得切换版本或误删他人文件。"
                       "保留排他锁、输入复核、复核前后的代次检查和发布后确认。"
                       "self.observed: Option<Vec<u8>> 在请求开始时读取，current(&self.channel)? 返回同类型清单原始字节，"
                       "None 表示尚无发布。check() 只复核源码和工具，store::replace 原子替换。")
    plain = dict(task=task, trigger=trigger, constraints=constraints, diagnostics=diagnostic,
                 file=FILES[q], editable=snippet,
                 response="只交单个 answer.json 对象，四项均为字符串。diagnosis 写原因，before 写 editable 内唯一连续原文，"
                          "after 写一次替换的 Rust 代码，proof 解释各路径和验证办法。禁止修改其他位置、绕过检查或特判样例。")
    return {"plain": encode(plain), "why": encode(dict(plain, why=why))}


def export(q, run):
    obs = json.loads((run / "observations.json").read_bytes())
    _, snippet = mutate(q, (run / "base" / FILES[q]).read_text("utf-8"))
    sizes = {}
    why = encode(obs[1])
    require(len(why) <= 4096, "why exceeds budget")
    (run / "why.json").write_bytes(why)
    for case, data in visible(q, snippet, obs).items():
        path = run.parent / case / "input.json"
        path.parent.mkdir(exist_ok=True)
        with path.open("xb") as out:
            out.write(data)
        sizes[case] = dict(bytes=len(data), sha256=sha(data))
    sizes["why_only"] = dict(bytes=len(why), sha256=sha(why))
    save(run / "inputs.json", sizes)
    print(q, sizes, flush=True)



def unique_fields(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate answer field")
    return obj


def patch(snippet, answer):
    require(isinstance(answer, dict) and set(answer) == {"diagnosis", "before", "after", "proof"},
            "answer must contain exactly diagnosis, before, after, proof")
    require(all(isinstance(x, str) for x in answer.values()), "answer fields must be strings")
    for field in ("diagnosis", "proof"):
        require(answer[field].strip(), f"empty {field}")
    before, after = answer["before"], answer["after"]
    require(before and snippet.find(before) >= 0 and snippet.find(before) == snippet.rfind(before),
            "before must occur exactly once within editable")
    require(before != after, "empty change")
    return snippet.replace(before, after, 1)


def apply_answer(run, q, faulty, snippet, directory):
    initial = directory.parent / "initial"
    data = (directory / "input.json").read_bytes()
    response = (directory / "answer.json").read_bytes()
    (run / "input.json").write_bytes(data)
    (run / "answer.json").write_bytes(response)
    info = json.loads((initial / "inputs.json").read_bytes())[directory.name]
    require(info == dict(bytes=len(data), sha256=sha(data)), "input identity changed")
    require(json.loads(data)["editable"] == snippet and faulty.count(snippet) == 1, "stale editable")
    answer = json.loads(response.decode("utf-8-sig"), object_pairs_hook=unique_fields)
    fixed = faulty.replace(snippet, patch(snippet, answer), 1)
    diff(run / "answer.diff", FILES[q], faulty, fixed)
    save(run / "answer.meta.json", dict(bytes=len(response), sha256=sha(response), input=info))
    return fixed


def verdict(q, run, initial):
    checks = json.loads((run / "checks.json").read_bytes())
    failures = [c for c in checks if not c["ok"]]
    result = dict(checks=len(checks), failures=failures, first=next(iter(failures), None))
    if initial:
        expected = {"6": ["edited.run", "edited.two", "edited.changed"],
                    "8": ["old.publication", "old.pointer", "old.run", "denied.run"]}
        require([c["label"] for c in failures] == expected[q], result)
        actual = {c["label"]: c["actual"] for c in failures}
        if q == "6":
            require(actual["edited.run"] == [41, 42] and actual["edited.two"] == ["hit"] * 3
                    and actual["edited.changed"] == [], result)
        else:
            require(actual["old.publication"] == "published" and
                    actual["old.run"] == actual["denied.run"] == [41, 42], result)
        result["status"] = "fault_reproduced"
    else:
        result["status"] = "failed" if failures else "passed"
    save(run / "result.json", result)
    print(run, result["status"], len(checks), result["first"], flush=True)
    return not failures or initial


def run_trial(q, run, initial):
    trial = Trial(run)
    obs = trial.cache() if q == "6" else trial.race()
    save(run / "observations.json", obs)
    return verdict(q, run, initial)


def attempt(mode, q, case, work, answers):
    initial = work / q / "initial"
    directory = answers / q / case if case else None
    if mode == "initial":
        run = initial
        require(not run.exists() and not any((run.parent / c / "input.json").exists() for c in CASES),
                "initial is immutable; use refault for fresh evidence")
    else:
        run = (initial.parent / case if case else initial.parent) / f"{mode}-{time.time_ns():x}"
    run.mkdir(parents=True)
    try:
        source = initial / "base" if mode in ("judge", "apply") else ROOT
        prepare(run, q, source, directory, mode == "control")
        if mode == "apply":
            print(run / "answer.diff", flush=True)
            return True
        compile_seed(run)
        ok = run_trial(q, run, mode in ("initial", "refault"))
        if mode == "initial":
            export(q, run)
        return ok
    except Exception as exc:
        save(run / "error.json", dict(status="incomplete", error=str(exc)))
        print(run, type(exc).__name__, exc, flush=True)
        return False


def main():
    global KIT
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["initial", "apply", "judge", "control", "refault", "replay"])
    parser.add_argument("question", nargs="?", choices=list(FILES))
    parser.add_argument("condition", nargs="?", choices=CASES)
    parser.add_argument("--work", type=Path, default=LAB, help="output directory inside target/v06/labrust")
    parser.add_argument("--answers", type=Path, help="original input and answer tree, defaults to --work")
    parser.add_argument("--toolchain", type=Path, default=KIT)
    args = parser.parse_args()
    work = args.work.resolve()
    if not work.is_relative_to(LAB.resolve()):
        parser.error("--work must be inside target/v06/labrust")
    answers = args.answers.resolve() if args.answers else work
    KIT = args.toolchain.resolve()
    needs_answer = args.mode in ("apply", "judge", "replay")
    if args.condition and not needs_answer:
        parser.error("condition only supported by apply/judge/replay")
    questions = [args.question] if args.question else FILES
    cases = [args.condition] if args.condition or not needs_answer else CASES
    results = [attempt(args.mode, q, case, work, answers) for q in questions for case in cases]
    return 0 if all(results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
