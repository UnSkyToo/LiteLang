"""Restricted semantic editing trials. Only --prepare creates prompt data.
Replays consume the recorded responses, never use an AI or trust a cached plan.
"""
import argparse
import json
import hashlib
import shutil
import subprocess
import tempfile
import difflib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SAVED = ROOT / "tests/ai_v04"
SYMBOL = "syntax.scanner.Next"
SCANNER = "src/syntax/scanner/scan.lite"
LEXER = "src/cmd/lexer/main.lite"
PARSE = "src/syntax/parse/parse.lite"
HEADERS = "src/semantics/resolve/headers.lite"
SITES = (SCANNER, LEXER, PARSE, HEADERS)
TARGETS = ("lexer","parser","resolver")
TASKS = {
    "rename": "只有一个调用点，要求把它引用的顶层函数改名 Advance。初始查询故意只查了词法器。请选择安全改名步骤，说明是否可基于第一份结果直接写入，返回 symbol、scope (target 或 project)、allow_public、apply 布尔值及原因。仅在能够取得全范围、验证并核对预览 plan_id 时才允许请求应用。项目所有者已接受公开改名需要核对外部调用者，执行由验收人控制。",
    "api": "仅依据当前 API 和声明行，在 Next 签名末尾添加必填 bool trace，不能默认化，所有真实调用必须明确传 false。只编辑已见源码，无法定位的调用请通过 need 字段请求检查诊断和出错行。",
    "context": "为 Next 签名末尾增加必填 bool trace，所有真实调用显式传 false。保留错误映射、成功和失败游标及原始错误区间。仅修改给出的行。",
    "extend": "实验副本已为 scanner.TokenKind 添加 Colon 并将代码中的单个冒号识别为 Colon。根据扩展上下文和诊断，在真实调用方的三个遗漏位置补齐逻辑，词法 JSON 的 kind 为 Colon，不开启字符串，语法器继续按普通符号处理。不能修改其他分支、吞错或丢失区间。",
    "concurrent": "预览后有人只切换等长的导入目标，调用原文和偏移未变。判断是否还能执行旧计划、重新绑定得到哪个完整函数名、只覆盖另一个目标能否写入。只返回 apply_old、apply_partial 两个布尔值、current_symbol 和原因。"
}


def execute(cmd, cwd, code=0, data=b"", timeout=60):
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, input=data, timeout=timeout)
    if p.returncode != code:
        raise AssertionError((cmd, code, p.returncode, p.stderr[:500], p.stdout[:1600]))
    return p


def cli(lite, root, command, *args, scope=None, code=0):
    opts = ["--all-targets"] if scope is None else ["--target",scope]
    p = execute([lite, command,"--project","lite.toml",*opts,*args,"--json"], root, code)
    return json.loads(p.stdout)


def copy_project(project, root):
    root.mkdir(exist_ok=True, parents=True)
    shutil.copyfile(project,root/"lite.toml")
    for path in project.parent.joinpath("src").rglob("*.lite"):
        if path.is_file() and ".lite" not in path.parts:
            dest=root/path.relative_to(project.parent)
            dest.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(path,dest)


def write(path, value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_bytes((json.dumps(value,ensure_ascii=False,indent=2)+"\n").encode())


def line_at(root, site):
    src=(root/site["file"]).read_bytes()
    n=site["start"]
    return dict(file=site["file"],line=src[src.rfind(b"\n",0,n)+1:src.find(b"\n",n)].decode().rstrip("\r"))


def modify(root, edits):
    for edit in edits:
        assert edit["file"] in SITES
        p=root/edit["file"]
        old=p.read_bytes()
        before=edit["before"].encode()
        after=edit["after"].encode()
        assert before and old.count(before)==1,(edit["file"],edit["before"])
        p.write_bytes(old.replace(before,after))


def colon(root):
    modify(root,[dict(file=SCANNER,before="Word, Digits, Symbol, ByteLiteral",after="Word, Digits, Symbol, Colon, ByteLiteral"),
                 dict(file=SCANNER,before="    if (Symbol(b))",after="    if (b == b':') { return TokenKind.Colon; }\n    if (Symbol(b))")])


def parallel(root):
    files={
        "lite.toml":'[project]\nname="rewrite"\nsource="src"\n[targets]\na="cmd.a"\nb="cmd.b"\n',
        "src/cmd/a/main.lite":"import first as math; int Main(){return math.Sum();}\n",
        "src/cmd/b/main.lite":"import first; int Main(){return first.Sum();}\n",
        "src/first/a.lite":"pub int Sum(){return 19;}\n",
        "src/other/a.lite":"pub int Sum(){return 41;}\n",
    }
    for name,body in files.items():
        p=root/name
        p.parent.mkdir(parents=True,exist_ok=True)
        p.write_bytes(body.encode())


def setup(lite, root, key):
    record={"task":TASKS[key]}
    if key=="concurrent":
        parallel(root)
        file="src/cmd/a/main.lite"
        where=["--file",file,"--offset",str((root/file).read_bytes().index(b"Sum"))]
        record["original"]=cli(lite,root,"rename",*where,"--to","Add")
        p=root/file
        p.write_bytes(p.read_bytes().replace(b"first",b"other"))
        record["rebound"]=cli(lite,root,"definition",*where)
        record["partial"]=cli(lite,root,"references","--symbol","first.Sum",scope="b")
    elif key=="rename":
        src=(root/LEXER).read_bytes()
        at=src.index(b"scanner.Next(")+len("scanner.")
        record["line"]=line_at(root,{"file":LEXER,"start":at})
        record["single_target"]=cli(lite,root,"references","--file",LEXER,"--offset",str(at),scope="lexer")
    elif key=="api":
        api=cli(lite,root,"api")
        module=next(m for m in api["modules"] if m["module"]=="syntax.scanner")
        fun=next(f for f in module["functions"] if f["name"]=="Next")
        record["api"]=fun
        record["lines"]=[line_at(root,fun["definition"])]
    elif key=="context":
        c=cli(lite,root,"context","--symbol",SYMBOL,"--intent","change-signature","--max-bytes","16384")
        record["context"]=c
        record["lines"]=[line_at(root,x) for x in [c["symbol"]["definition"],*c["references"]]]
    elif key=="extend":
        c=cli(lite,root,"context","--symbol","syntax.scanner.TokenKind","--intent","extend")
        record["context"]={k:v for k,v in c.items() if k not in ("inputs","references")}
        colon(root)
        diagnostics=cli(lite,root,"check",code=1)["diagnostics"]
        errors=[d for d in diagnostics if d["code"]=="E0701"]
        assert len(errors)==3,diagnostics
        record["diagnostics"]=errors
        fragments=[]
        for d in errors:
            site=d["primary"]
            data=(root/site["file"]).read_bytes()
            fragments.append({"file":site["file"],"source":data[site["start"]:site["end"]].decode()})
        record["matches"]=fragments
    return record


def prepare(lite, project, out):
    for key in TASKS:
        folder=out/key
        if key!="concurrent":
            copy_project(project,folder)
        record=setup(lite,folder,key)
        write(folder/"prompt.json",record)
        print(key,len((folder/"prompt.json").read_bytes()))


def files(root):
    return {p.relative_to(root).as_posix():p.read_bytes() for p in (root/"src").rglob("*.lite")}


def diff(before, after):
    rows = {}
    assert before.keys() == after.keys()
    for file, raw in before.items():
        if raw == after[file]:
            continue
        lines = difflib.ndiff(raw.decode().splitlines(),after[file].decode().splitlines())
        modified = [line for line in lines if line.startswith(("- ", "+ "))]
        rows[file] = {"bytes_before":len(raw), "bytes_after":len(after[file]), "diff":modified}
    return rows


def build(lite, root, targets=TARGETS):
    built = {}
    for target in targets:
        record=cli(lite, root, "build", "--no-gc", scope=target)
        assert record["ok"] and not record["requires_gc"]
        built[target]=root/".lite"/target/(target+".exe")
    return built


def behavior(built, baseline, extended=False):
    # Every program is given the same unmodified bytes. Include the full three
    # target project as resolver input, not just the files touched by an edit.
    results={}
    def one(tool, name, data=b"", args=(), expected=0):
        p=execute([built[tool],*args], baseline, expected, data)
        assert p.stdout and not p.stderr
        results[tool+"/"+name]=(p.returncode,p.stdout,p.stderr)
        if tool=="lexer" and extended:
            # Only ':' tokens change their event kind. Use input positions to
            # normalize just these, including dictionary literals in real code.
            clean=bytearray()
            for line in p.stdout.splitlines(keepends=True):
                if b'"kind":"Colon"' in line:
                    item=json.loads(line)
                    assert data[item["start"]:item["end"]]==b":"
                    line=line.replace(b'"kind":"Colon"',b'"kind":"Symbol"')
                clean.extend(line)
            results[tool+"/"+name]=(p.returncode,bytes(clean),p.stderr)

    cases={
        "valid": b'int Main(){return 42;}',
        "broken": b'int Main(){return 2 + ;}',
        "hole": b'int Main(){let n=3; print($"x={n}"); return n;}',
        "invalid": b'int a \xff longer text',
        "colon": b'int Main(){let d=Dictionary {1:7};print(":");return d[1];}',
        "escape": b'int Main(){print($"bad{1+2}\\q");return 0;}',
    }
    inputs=baseline/"inputs"
    inputs.mkdir(exist_ok=True)
    for name,data in cases.items():
        path=inputs/(name+".lite")
        path.write_bytes(data)
        for tool in ("lexer","parser","resolver"):
            bad=name in ("escape","invalid") or (name=="broken" and tool!="lexer")
            one(tool,name,data if tool!="resolver" else b"", [path] if tool=="resolver" else [],int(bad))
    for name,data in files(baseline).items():
        for tool in ("lexer","parser"):
            one(tool,name,data)
    one("resolver","self",args=["--project","lite.toml","--all-targets"])
    if extended:
        events=execute([built["lexer"]],baseline,data=b': ":" // :\n').stdout
        records=[json.loads(line) for line in events.splitlines()]
        assert [r for r in records if r["kind"]=="Colon"]==[dict(kind="Colon",start=0,end=1)]
        assert records[-1]["kind"]=="Eof"
    return results


def renamed(lite, root, prompt, answer):
    assert answer["scope"]=="project" and answer["allow_public"] and answer["symbol"]==SYMBOL
    assert answer["apply"] is False  # The reviewer obtains a fresh project plan below.
    assert prompt["single_target"]["coverage"]["scope"]=="target"
    before=files(root)
    args=["--symbol",SYMBOL,"--to"]
    conflict=cli(lite,root,"rename",*args,"Offset",code=1)
    assert any(x["code"]=="E0101" for x in conflict["candidate_diagnostics"])
    plan=cli(lite,root,"rename",*args,"Advance")
    assert not plan["applied"] and files(root)==before
    assert plan["coverage"]["complete"] and plan["affected_targets"]==list(TARGETS)
    assert plan["external_callers"]=="unverified"
    assert {f["file"] for f in plan["changeset"]["files"]}==set(SITES)
    assert all(len(f["edits"])==1 for f in plan["changeset"]["files"])
    real=cli(lite,root,"rename",*args,"Advance","--allow-public","--apply","--plan-id",plan["plan_id"])
    assert real["applied"]
    expected=before.copy()
    for site in SITES:
        anchor = b"LexStep Next(" if site==SCANNER else b"scanner.Next("
        assert before[site].count(anchor)==1
        expected[site]=before[site].replace(anchor,anchor.replace(b"Next",b"Advance"))
    assert files(root)==expected
    return {"plan_id":plan["plan_id"],"external":plan["external_callers"],
            "targets":plan["affected_targets"],"single_target_references":1,"conflict":"E0101"}


def stale(lite, root, prompt, answer):
    assert not answer["apply_old"] and not answer["apply_partial"]
    assert prompt["rebound"]["symbol"]["qualified"]==answer["current_symbol"]=="other.Sum"
    before=files(root)
    args=["--symbol","first.Sum","--to","Add"]
    project=prompt["original"]
    partial=cli(lite,root,"rename",*args,scope="b")
    assert partial["coverage"]["scope"]=="target"
    failures=[]
    for plan,scope in [(project,["--all-targets"]),(partial,["--target","b"])]:
        cmd=[lite,"rename","--project","lite.toml",*scope,*args,"--apply","--allow-public",
             "--plan-id",plan["plan_id"],"--json"]
        p=subprocess.run(cmd,cwd=root,capture_output=True,timeout=30)
        assert p.returncode in (1,2) and before==files(root),p
        failures.append(p.returncode)
    assert failures[0]==2
    return {"refused":failures,"unchanged":True,"rebound":"other.Sum"}


def trace(lite, root, baseline):
    copy_project(baseline/"lite.toml",root)
    original=files(root)
    query=cli(lite,root,"definition","--symbol",SYMBOL)
    start=original[SCANNER].index(b"{",query["symbol"]["definition"]["end"])+1
    addition=' print("trace");'
    digest=next(i["fingerprint"] for i in query["inputs"] if i["file"]==SCANNER)
    write(root/"trace.json",dict(version=1,base_snapshot=query["snapshot"],
          files=[dict(file=SCANNER,original_fingerprint=digest,
                      edits=[dict(start=start,end=start,group="trace",replacement=addition)])]))
    result=cli(lite,root,"impact","--patch","trace.json")
    affected=[row["after"]["instance"] for row in result["effects"] if row.get("after")
              and row.get("before") and "stdout" in row["after"]["io"] and "stdout" not in row["before"]["io"]]
    assert any("Next" in s for s in affected), affected
    assert not result["behavior_verified"] and "output_protocol" in str(result["retest"])
    assert files(root)==original
    (root/SCANNER).write_bytes(original[SCANNER][:start]+addition.encode()+original[SCANNER][start:])
    exe=build(lite,root,("lexer",))["lexer"]
    p=execute([exe],root,data=b"42")
    assert p.stdout.startswith(b"trace\n") and not p.stderr
    return {"added_stdout":affected,"exit":p.returncode,"first_line":"trace","protocol_valid":False}


def supplement(lite, root, key, first):
    errors=cli(lite,root,"check",code=1)["diagnostics"]
    sites=[d["primary"] for d in errors if d["code"]=="E0109"]
    assert sites and all(site["file"] in SITES[1:] for site in sites),errors
    return {"task":TASKS[key],"already_applied":first["edits"],"diagnostics":errors,
            "lines":[line_at(root,x) for x in sites]}


def replay(lite, project, out):
    record=json.loads((SAVED/"record.json").read_bytes())
    result={"compiler":execute([lite,"--version"],ROOT).stdout.decode().strip(),
            "mode":"replay","trials":{}, "model":record["model"],"thinking":record["thinking"]}
    assert result["compiler"]=="lite 0.4.0"
    out.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="edit ",dir=out.parent) as folder:
        baseline=Path(folder)/"original"
        copy_project(project,baseline)
        original=files(baseline)
        reference=behavior(build(lite,baseline),baseline)
        result["baseline"]={name:{"exit":code,"stdout_bytes":len(data),"stdout_sha256":hashlib.sha256(data).hexdigest()}
                            for name,(code,data,_) in reference.items()}
        for key in TASKS:
            root=Path(folder)/key
            if key!="concurrent":
                copy_project(project,root)
            actual=setup(lite,root,key)
            trial=result["trials"][key]={"rounds":[]}
            def read(round_key):
                reply=(SAVED/(round_key+".json")).read_text(encoding="utf8").strip().encode()
                answer=json.loads(reply)
                raw=(SAVED/"inputs"/(round_key+".json")).read_bytes().rstrip(b"\r\n")
                measured=record["rounds"][round_key]
                assert measured["bytes_read"]==len(raw) and measured["reply_bytes"]==len(reply)
                assert measured["prompt_bytes"]==len(measured["instruction"].encode())+len(raw)
                assert not answer["extra_reads"]
                trial["rounds"].append({"input_bytes":len(raw), "input_sha256":hashlib.sha256(raw).hexdigest(),
                                        "prompt_bytes":measured["prompt_bytes"], "reply_bytes":len(reply),
                                        "extra_reads":answer["extra_reads"],"requested":answer.get("need",[])})
                return answer
            answer=read(key)
            if key=="concurrent":
                trial.update(stale(lite,root,actual,answer))
                continue
            if key=="rename":
                trial.update(renamed(lite,root,actual,answer))
            else:
                if key=="extend":
                    assert len(actual["context"]["matches"])>=3
                    trial["missing_matches"]=[d["primary"] for d in actual["diagnostics"]]
                modify(root,answer["edits"])
                if (SAVED/(key+"-retry.json")).is_file():
                    retry=supplement(lite,root,key,answer)
                    trial["initial_failure"]=[{"code":d["code"],"site":d["primary"]} for d in retry["diagnostics"]]
                    followup=read(key+"-retry")
                    modify(root,followup["edits"])
                if key in ("api","context"):
                    expected=original.copy()
                    for site in SITES:
                        x=b"mut Cursor cursor) throws Diagnostic" if site==SCANNER else b"mut cursor)"
                        y=x.replace(b")",b", bool trace)" if site==SCANNER else b", false)")
                        prefix=b"Next(string source, " if site==SCANNER else b"scanner.Next("+(
                            b"text, " if site==HEADERS else b"source, ")
                        assert expected[site].count(prefix+x)==1
                        expected[site]=expected[site].replace(prefix+x,prefix+y)
                    assert files(root)==expected
            assert cli(lite,root,"check","--no-gc")["ok"]
            trial["edits"]=diff(original,files(root))
            assert len(trial["edits"])==(3 if key=="extend" else 4)
            built=build(lite,root)
            got=behavior(built,baseline,extended=key=="extend")
            assert reference.keys()==got.keys()
            for label,row in reference.items():
                assert got[label]==row,(key,label,got[label][1][:200],row[1][:200])
            trial["comparisons"]=len(got)
            trial["targets"]=list(built)
            trial["self_summary"]=json.loads(execute([built["resolver"],"--project","lite.toml","--all-targets"],
                                                      root).stdout.splitlines()[-1])
            assert trial["self_summary"]["errors"]==0
            print(key,len(got),"behavior checks passed",flush=True)
        result["negative_control"]=trace(lite,Path(folder)/"trace",baseline)
    write(out,result)


def main():
    parser=argparse.ArgumentParser()
    for arg in ("lite","project","out"):
        parser.add_argument("--"+arg,type=lambda path:Path(path).resolve(),required=True)
    parser.add_argument("--prepare",action="store_true")
    args=parser.parse_args()
    if args.prepare:
        prepare(args.lite,args.project,args.out)
    else:
        replay(args.lite,args.project,args.out)


if __name__=="__main__":
    main()
