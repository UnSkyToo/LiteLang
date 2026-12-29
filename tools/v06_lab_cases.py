"""Prepare and grade A31 cases 1 and 7. This tool never creates an answer."""
import argparse
import difflib
import json
import os
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from v06_diff.fault import assemble, mutate
from v06_diff.model import Case
from v06_diff.runner import Runner, identity, require, save, sha


ROOT = Path(__file__).resolve().parents[1]
PROBE = ROOT / "tests/v06/maintenance/probe.lite"
GROUPS = ("plain", "why")
ORIGINAL = Case("slt-sle", 60000)


def visible(base, task, common, local):
    for group in GROUPS:
        folder = base / str(task) / group
        folder.mkdir(parents=True)
        data = dict(common, **({"local": local} if group == "why" else {}))
        save(folder / "input.json", data)


def build(runner, folder, text, side, ir=False):
    folder.mkdir(parents=True)
    (folder / "main.lite").write_text(text, "utf8", newline="\n")
    args = [runner.compiler(side), "build", "main.lite", "--profile", "dev", "--no-cache",
            "--no-gc", "--debug", "none", "--json", "--json-version", "2"]
    if ir:
        args.extend(["--emit", "llvm-ir"])
    rc, raw, err = runner.command(folder, args, "build")
    result = json.loads(raw)
    require(rc == 0 and not err and result["ok"] and result["backend"] == side, f"build failed: {folder}")
    path = Path(result["output"])
    require(path.is_file() and any(p.samefile(folder) for p in path.resolve().parents), "non-local output")
    return path


def observe(runner, folder, exe, args, label):
    rc, out, err = runner.command(folder, [exe, *args], label)
    return {"args": args, "exit": rc, "stdout": out.decode(), "stderr": err.decode()}


def prepare(base, runner):
    probe = PROBE.read_text("utf8")
    one = base / "faults" / "1"
    exe = build(runner, one, probe, "selfhost")
    observed = observe(runner, one, exe, [""], "empty")
    require(observed["exit"] == 1 and b"read" in observed["stdout"].encode(), "missing bad read")
    offset = probe.encode().index(b"ByteAt")
    rc, raw, err = runner.command(one, [runner.compiler("selfhost"), "mir", "main.lite",
                                      "--offset", offset, "--why", "--json", "--max-bytes", 4096], "query")
    require(rc == 0 and not err and len(raw) <= 4096, "MIR evidence unavailable")
    visible(base, 1, {
        "intent": "只改 editable 的条件。程序总有一个 UTF-8 参数。空串时只输出 start 和 end。"
                  "非空时二者之间先输出一次 read，首字节为 A 时再输出 match。每次退出 42。"
                  "LiteLang 的 && 从左到右短路，ByteAt 使用从零开始的字节下标。",
        "source": probe, "editable": "Read(text) && text.ByteLength > 0", "observed": observed,
    }, json.loads(raw))
    seven = base / "faults" / "7"
    text = ORIGINAL.source().decode()
    ir = build(runner, seven, text, "seed", True).read_bytes()
    bad, offset = mutate(ir)
    (seven / "faulty.ll").write_bytes(bad)
    program = assemble(runner, seven / "fault", "Fast", bad, probe=False)
    observed = observe(runner, seven, program, [], "wrong")
    require(observed["exit"] == 42 and observed["stdout"].startswith("visit 0\n"), "missing extra output")
    lines = bad.decode().splitlines()
    row = bad[:offset].count(b"\n")
    visible(base, 7, {
        "intent": "源码是正确的。某一条生成指令在实验副本发生变化。无参数时应只输出 sum 0 并退出 42。"
                  "指出首个差异与证据边界，修复 editable 中的指令。另在 reduced 字段给出保留同一类故障的较短"
                  "独立 LiteLang 源码，使用 int Main(List<string> args)、一个有符号 <、参数数量、"
                  "print 和 return。注入同一变化后无参数时应恰好多一行 visit 0，末行、退出码不变。",
        "source": text, "editable": lines[row], "observed": observed,
    }, {"nearby": lines[row - 3:row + 5], "source_comparison": "x < n", "domain": {"n": 0, "x": 0},
        "difference": {"field": "stdout", "offset": 0, "expected": "sum 0\n", "actual": observed["stdout"]}})
    save(base / "preparation.json", {"tools": runner.tools, "source": identity(PROBE),
                                    "mir_bytes": len(raw), "fault_sha256": sha(bad)})


def patch(folder, record):
    prompt = json.loads((folder / "input.json").read_bytes())
    answer = json.loads((folder / "answer.json").read_bytes())
    require(all(isinstance(answer[k], str) and answer[k].strip() for k in ("diagnosis", "before", "after", "proof")),
            "missing diagnosis, edit or justification")
    source = prompt["editable"]
    require(source.count(answer["before"]) == 1, "edit must match exactly once")
    changed = source.replace(answer["before"], answer["after"])
    require(source != changed, "unchanged")
    record["input"] = identity(folder / "input.json")
    record["answer"] = identity(folder / "answer.json")
    record["patch"] = list(difflib.unified_diff([source + "\n"], [changed + "\n"], "before", "after"))
    return source, changed, answer


def first(runner, work, old, new):
    require(re.fullmatch(r"[A-Za-z0-9()&. >]+", new) and len(new) < 128, "invalid conditional expression")
    source = PROBE.read_text("utf8").replace(old, new)
    for side in ("seed", "selfhost"):
        directory = work / side
        program = build(runner, directory, source, side)
        for i, arg in enumerate(["", "A", "B", "AB", "雪", "𐐀A"]):
            result = observe(runner, directory, program, [arg], f"run{i}")
            expected = "start\n" + ("read\n" if arg else "") + ("match\n" if arg.startswith("A") else "") + "end\n"
            require(result == dict(args=[arg], exit=42, stdout=expected, stderr=""), "wrong read or output order")


def seventh(runner, work, old, new, reduced):
    require(reduced and len(reduced.encode()) < len(ORIGINAL.source()), "not reduced")
    require(not any(word in reduced for word in ("import", "while", "foreach", "shared")), "unexpected reduction")
    for name, text in [("original", ORIGINAL.source().decode()), ("reduced", reduced)]:
        folder = work / name
        clean = build(runner, folder, text, "seed", True).read_bytes()
        broken, _ = mutate(clean)
        if name == "original":
            require(old.encode() in broken, "different original instruction")
        # Replay the same edit on the equivalent instruction with fresh SSA names.
        require(re.sub(r"%\w+", "%", new) == re.sub(r"%\w+", "%", old.replace(" sle ", " slt ")),
                "changed comparison operands, width or signedness")
        opcode = re.search(r"icmp (\w+) i32", new).group(1).encode()
        repaired = broken.replace(b"icmp sle i32", b"icmp " + opcode + b" i32")
        require(repaired == clean, "unexpected changes in repaired IR")
        for kind, data in [("broken", broken), ("repaired", repaired)]:
            program = assemble(runner, folder / kind, "O2", data, probe=False)
            result = observe(runner, folder, program, [], kind)
            visits = 0 if kind == "repaired" else (2 if name == "original" else 1)
            require(result == dict(args=[], exit=42, stdout="visit 0\n" * visits + "sum 0\n", stderr=""),
                    "reduction or edit changed the witness")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "judge"])
    parser.add_argument("base", type=Path)
    parser.add_argument("--lite", required=True, type=Path)
    parser.add_argument("--native", required=True, type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    os.environ["LITE_VERIFY_SEED"] = str(args.lite.resolve(strict=True))
    os.environ["LITE_VERIFY_NATIVE"] = str(args.native.resolve(strict=True))
    base = args.base.resolve()
    if args.action == "prepare":
        base.mkdir(parents=True, exist_ok=False)
        prepare(base, Runner(base))
        return
    out = args.out.resolve() if args.out else base / "judgement"
    out.mkdir(parents=True, exist_ok=False)
    runner = Runner(out)
    records = []
    for task in (1, 7):
        for group in GROUPS:
            row = dict(task=task, group=group, passed=False)
            records.append(row)
            try:
                old, new, answer = patch(base / str(task) / group, row)
                target = out / str(task) / group
                if task == 1:
                    first(runner, target, old, new)
                else:
                    seventh(runner, target, old, new, answer["reduced"])
                row["passed"] = True
            except Exception as error:
                row["error"] = str(error)
    ok = all(row["passed"] for row in records)
    save(out / "report.json", {"ok": ok, "tools": runner.tools, "results": records})
    print(json.dumps(records, ensure_ascii=False))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
