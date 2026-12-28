"""Replay the two recorded AST edits on disposable copies of the frozen v0.3 sources."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
EDITS = ROOT / "tests/ai_v03/actual"
TASKS = {
    "group": "语法树实际新增显式括号节点 GroupNode。它属于表达式表，协议名称为 Group。只修复两处穷尽匹配，不改其他标签、位置或错误路径。",
    "links": "实际的独占 AST 建树器新增 Links 字段，类型 ListBuilder<Link>。Tree 最后新增的字段为 List<Link>。请在 Finish 中完整移交这些诊断关联，保持顺序、已有数据和清理路径，禁止忽略、快照或重建。",
}


def functions(source, names):
    return "\n\n".join(re.search(r"(?ms)^(?:pub )?\w+ " + name + r"\(.*?^\}", source)[0] for name in names)


def invoke(lite, cwd, *args, code=0):
    p = subprocess.run([lite, *args, "--no-gc", "--json"], cwd=cwd, capture_output=True, timeout=40)
    assert p.returncode == code, (args, p.stderr, p.stdout[:1600])
    return json.loads(p.stdout)


def mutate(source, key):
    if key == "group":
        return source.replace("    ClientLabel(string)", "    GroupNode,\n    ClientLabel(string)")
    # Remove the recorded fix to replay the initial, intentionally invalid state.
    if (EDITS / "links.json").exists():
        record = json.loads((EDITS / "links.json").read_bytes())
        for edit in reversed(record["edits"]):
            assert source.count(edit["after"]) == 1, edit
            source = source.replace(edit["after"], edit["before"])
    return source


def run(lite, folder, key, prepare, reference=None):
    folder.mkdir(exist_ok=True, parents=True)
    for f in (ROOT / "tests/fixtures/v03/selfhost").glob("*.lite"):
        if f.is_file():
            shutil.copyfile(f, folder / f.name)
    ast = folder / "ast.lite"
    source = mutate(ast.read_text(encoding="utf8"), key)
    ast.write_bytes(source.encode())
    result = invoke(lite, folder, "api", "ast.lite", code=1)
    errors = result["diagnostics"]
    names = ["TableOf", "Spelling"] if key == "group" else ["Finish"]
    if key == "group":
        assert len(errors) == 2 and all(d["missing_variants"] == ["GroupNode"] for d in errors)
    else:
        assert len(errors) == 1 and errors[0]["missing_fields"] == ["Links"]
    original = functions(source, names)
    context = dict(task=TASKS[key], functions=original, diagnostics=errors)
    prompt = json.dumps(context, ensure_ascii=False)
    if prepare:
        (folder / "context.json").write_bytes(prompt.encode())
        print(key, [d["code"] for d in errors])
        return
    answer = json.loads((EDITS / (key + ".json")).read_bytes())
    for edit in answer["edits"]:
        assert source.count(edit["before"]) == 1
        source = source.replace(edit["before"], edit["after"])
    ast.write_bytes(source.encode())
    if key == "group":
        path = folder / "parse.lite"
        parser = path.read_text(encoding="utf8")
        old = "return p.Tree.AddSyntax(inner with { Location = location });"
        new = 'return p.Tree.AddSyntax(ast.Syntax(ast.NodeKind.GroupNode, location, [ast.Edge("operand", id)], "", ""));'
        assert parser.count(old) == 1
        path.write_bytes(parser.replace(old, new).encode())
        (folder/"classify.lite").write_text(
            'import ast; import scanner; int Main(){ var s = ast.NewSession(); var b = ast.Start(mut s); '
            'let id = b.AddSyntax(ast.Syntax(ast.NodeKind.GroupNode, scanner.Span(2,5), [], "", "")); '
            'if (let x = id.AsExpr()){ return 0; } return 1; }', encoding="utf8")
        invoke(lite, folder, "build", "classify.lite")
        subprocess.run([folder/"classify.exe"], cwd=folder, timeout=10, check=True)
    invoke(lite, folder, "build", "parser.lite", "--test-runtime")
    observations = []
    for text, code in ([("int F(){return (1+2);}", 0), ("int F(){return (1+);}", 1)] if key == "group" else
                       [("type T { pub constructor; pub constructor; }", 1),
                        ("int F() throws E, G {} int Next(){return 4;}", 1)]):
        proc = subprocess.run([folder / "parser.exe"], input=text.encode(), cwd=folder, capture_output=True,
                              timeout=10, env={**os.environ, "LITE_TEST_LIST":"1"})
        assert proc.returncode == code and b"live=0" in proc.stderr, proc
        events = [json.loads(line) for line in proc.stdout.splitlines()]
        assert events[-1]["event"] == "Summary" and events[-1]["version"] == 1
        if key == "group":
            group = next(e for e in events if e.get("kind") == "Group")
            assert (group["start"],group["end"],group["children"]) == (text.index("(1"),text.rindex(")")+1,1)
            assert any(e.get("kind") == "Binary" and e["role"] == "operand" for e in events)
            assert events[-1]["errors"] == code
        else:
            if reference:
                rust = subprocess.run([reference], input=text.encode(), capture_output=True, timeout=10)
                # The frozen encoder still emits v1. These two inputs use only
                # v1 syntax, so every field except Summary.version must agree.
                actual = [json.loads(line) for line in rust.stdout.splitlines()]
                assert rust.returncode == code and not rust.stderr
                assert type(actual[-1]["version"]) is int and actual[-1]["version"] in (1, 2, 3)
                assert actual == [*events[:-1], dict(events[-1], version=actual[-1]["version"])]
            diag = next(e for e in events if e["event"] == "Diagnostic")
            previous = diag["related"][0]
            expected = "pub constructor;" if text.startswith("type") else "E"
            assert text[previous["start"]:previous["end"]] == expected, diag
        observations.append({"text":text, "exit":code, "result":events[-1]})
    return dict(task=key, context_bytes=len(prompt.encode()), errors=errors, observations=observations,
                extra_reads=answer["extra_reads"], edits=answer["edits"])


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("verification requires assertions")
    cli = argparse.ArgumentParser()
    cli.add_argument("--lite", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--prepare", action="store_true")
    cli.add_argument("--reference", type=lambda value:Path(value).resolve())
    a = cli.parse_args()
    if a.prepare:
        for k in TASKS:
            run(a.lite.resolve(), a.out.resolve() / k, k, True)
    else:
        a.out.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=a.out.resolve().parent, prefix="real-ast-") as work:
            records = [run(a.lite.resolve(), Path(work)/k, k, False, a.reference) for k in TASKS]
        a.out.write_text(json.dumps(records, ensure_ascii=False, indent=2)+"\n", encoding="utf8")
        print("Real AST trial replays passed")
