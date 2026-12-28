"""Isolated v0.3 repair trials. Preparing a trial never reveals its harness to the editor."""
import argparse
import difflib
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CASES = ROOT / "tests/ai_v03"
TASKS = {
    "nodes": "新增一个 AST 节点 OptionalMember，按接收者到成员名的完整范围报告字节位置，显示名为 OptionalMember。保留其他分支和错误路径。",
    "delivery": "Builder 增加诊断列表。完成树时按原顺序完整交付全部节点与诊断，移交已有存储，不可丢弃、重建或快照。",
    "borrow": "修复同根借用冲突。Mark 必须只在调用 Next 前执行一次，Next 不论成功或失败都要直接更新原游标。禁止复制表或游标、引入共享对象或重试。",
    "multiple": "工具已经补上唯一确定的分号。Score 的规则是 total 平均分给 groups 个组，做整数除法，再加 Bonus() 返回的固定 3 分。恢复正确的值，保留对模块函数的调用。",
    "migrate": "迁移旧的传播后取成员语法，通过公开工厂取得不可伪造的 Id。Load 只调用一次，保留原错误和计数，负值遵循工厂默认策略。不可扩大公开权限。",
}
EXPECTED = {
    "nodes": (0, "OptionalMember 5 14\nError 17 17\nNumber 20 23\n"),
    "delivery": (0, "0\n9\nE0005\n缺少右操作数\n"),
    "borrow": (0, "ok 42\n1 1\nbad 1\n2 2\nok 7\n3 3\nbad 3\n4 4\n"),
    "multiple": (0, "12 3 1\n"),
    "migrate": (3, "id 42\nmiss 2\nid 0\n"),
}


def compiler(lite, cwd, *args, expected):
    p = subprocess.run([lite, *args, "--json", "--no-gc"], cwd=cwd, capture_output=True, timeout=60)
    assert p.returncode == expected, (args, p.returncode, p.stdout[:1800], p.stderr)
    return json.loads(p.stdout)


def trial(lite, work, key, prepare):
    folder = CASES / key
    target = work / key
    target.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(folder / "module.lite", target / "module.lite")
    code = (folder / "edit.lite").read_text(encoding="utf8")
    hidden = (folder / "hidden.lite").read_text(encoding="utf8")
    file = target / "main.lite"
    prefix, suffix = "import module;\n\n", "\n" + hidden
    file.write_bytes((prefix + code + suffix).encode())
    api = compiler(lite, target, "api", "module.lite", expected=0)
    before = compiler(lite, target, "check", "main.lite", expected=1)
    current = before
    automatic = 0
    if key == "multiple":
        original = file.read_bytes()
        preview = compiler(lite, target, "fix", "main.lite", expected=1)
        assert file.read_bytes() == original and not preview["applied"]
        # A separate editor holding a stale preview must reject it before
        # submitting any command, even if only a dependency changed.
        dep = target / "module.lite"
        saved = dep.read_bytes()
        dep.write_bytes(saved + b"// external change\n")
        fingerprints = {item["file"]:item["fingerprint"] for item in preview["inputs"] if not item["embedded"]}
        changed = [name for name, digest in fingerprints.items()
                   if digest != "sha256:" + hashlib.sha256((target / name).read_bytes()).hexdigest()]
        assert changed == ["module.lite"] and file.read_bytes() == original
        assert dep.read_bytes() == saved + b"// external change\n"
        dep.write_bytes(saved)
        current = compiler(lite, target, "fix", "main.lite", "--apply", expected=1)
        assert current["applied"] and file.read_bytes() == original.replace(b"groups = 4\n", b"groups = 4;\n")
        automatic = 1
        code = file.read_text(encoding="utf8")[len(prefix):-len(suffix)]
    diagnostics = current["diagnostics"]
    if key == "nodes":
        assert len(diagnostics) == 2 and all(d["missing_variants"] == ["OptionalMember"] for d in diagnostics)
    context = json.dumps({"task": TASKS[key], "api": api, "diagnostics": diagnostics,
                          "function": code}, ensure_ascii=False, indent=2)
    if prepare:
        (target / "context.json").write_text(context, encoding="utf8")
        print(key, [d["code"] for d in before["diagnostics"]], [d["code"] for d in diagnostics])
        return
    reply = json.loads((folder / "result.json").read_text(encoding="utf8"))
    updated = code
    attempts = []
    for edit in reply["edits"]:
        assert edit["before"] and updated.count(edit["before"]) == 1
        updated = updated.replace(edit["before"], edit["after"])
    assert "pub " not in updated
    file.write_bytes((prefix + updated + suffix).encode())
    if (folder / "retry.json").exists():
        retry = json.loads((folder / "retry.json").read_text(encoding="utf8"))
        failure = compiler(lite, target, "check", "main.lite", expected=1)
        assert any(d["code"] == "E0005" for d in failure["diagnostics"])
        attempts.append(failure["diagnostics"])
        context += json.dumps({"task": TASKS[key], "api": api, "function": updated,
                               "diagnostics": failure["diagnostics"]}, ensure_ascii=False)
        for edit in retry["edits"]:
            assert edit["before"] and updated.count(edit["before"]) == 1
            updated = updated.replace(edit["before"], edit["after"])
        file.write_bytes((prefix + updated + suffix).encode())
    compiler(lite, target, "check", "main.lite", expected=0)
    compiler(lite, target, "build", "main.lite", "--test-runtime", expected=0)
    p = subprocess.run([target / "main.exe"], cwd=target, capture_output=True, timeout=10,
                       env={**os.environ, "LITE_TEST_LIST": "1"})
    code_out, output = EXPECTED[key]
    assert (p.returncode, p.stdout) == (code_out, output.encode()), (key, p.returncode, p.stdout, p.stderr)
    assert b"live=0" in p.stderr and b"lite:gc" not in p.stderr
    if key in ("borrow", "delivery"):
        assert b"lite:list copies=0 retains=0 " in p.stderr, p.stderr
    lines = list(difflib.SequenceMatcher(None, code.splitlines(), updated.splitlines()).get_opcodes())
    changed = sum(max(b-a, d-c) for op, a, b, c, d in lines if op != "equal")
    bytes_changed = sum(max(b-a, d-c) for op, a, b, c, d in
                        difflib.SequenceMatcher(None, code.encode(), updated.encode(), autojunk=False).get_opcodes()
                        if op != "equal")
    return {"task": key, "initial": before["diagnostics"], "after_tool": diagnostics, "automatic": automatic,
            "stale_preview_rejected": True if key == "multiple" else None,
            "context_bytes": len(context.encode()), "extra_reads": reply["extra_reads"],
            "edit_bytes": bytes_changed, "edit_lines": changed, "rounds": 1 + len(attempts),
            "failed_checks": attempts, "native_exit": p.returncode,
            "stdout": p.stdout.decode(), "probes": p.stderr.decode().splitlines()}


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    parser = argparse.ArgumentParser()
    parser.add_argument("--lite", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--prepare", action="store_true")
    args = parser.parse_args()
    if args.prepare:
        for task in TASKS:
            trial(args.lite.resolve(), args.out.resolve(), task, True)
    else:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.out.resolve().parent, prefix="edits-") as tmp:
            report = [trial(args.lite.resolve(), Path(tmp), task, False) for task in TASKS]
        args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
        print("Five recorded v0.3 edits replayed")
