"""Run all original hand cases and test numeric instance names against the actual call sites.

This second pass retains the original harness, input JSONL, and the raw run
(including its first Rust-specific IR mismatch). No LLVM text is rewritten.
"""
import argparse
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from zipfile import ZipFile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from archives import ROOT, TARGETS, digest, environment, read_json, save, require, unique

GOLD = "58a4998e9bcb2af75ece61b8eb2f533afd798b0b434ceff17eee85648831b821"
# Exact verbal names, caller, lowered return and arguments. Step and Take
# return a status; their first two pointers are result and error slots.
SITES = {
    r"call i8 @[^\n(]*Get[^\n(]*\(": ("Box.Get", "Main", "i8", ("ptr",), ["byte"], []),
    r"call void @[^\n(]*ReportTo[^\n(]*\(": ("Batch.ReportTo", "Main", "void", ("ptr",) * 3, ["int"], ["Total"]),
    r"call void @[^\n(]*Report(?!To)[^\n(]*\(": ("Total.Report", "Batch.ReportTo", "void", ("ptr", "i32"), [], []),
    r"call [^\n@]*@[^\n(]*Step[^\n(]*\(": ("Step", "Run", "i32", ("ptr", "ptr", "i32"), [], []),
    r"call [^\n@]*@[^\n(]*Take[^\n(]*\(": ("Take", "Run", "i32", ("ptr", "ptr", "ptr", "i32", "i32"), [], []),
}


def function(ir, symbol):
    matches = re.findall(r"^define internal (\w+) @" + re.escape(symbol) + r"\((.*?)\) \{\n(.*?)^\}",
                         ir, re.M | re.S)
    require(len(matches) == 1, "missing or duplicated definition " + symbol)
    return matches[0]


def types(args):
    return tuple(a.strip().split()[0] for a in args.split(",") if a.strip())


def calls(case, ir, instances):
    require(len({i["symbol"] for i in instances}) == len(instances), "ambiguous instance map")
    results = []

    def select(name):
        chosen = [i for i in instances if i["declaration"] == name and i["called"]]
        require(len(chosen) == 1 and re.fullmatch(r"F\.\d+", chosen[0]["symbol"]), "ambiguous " + name)
        return chosen[0]

    for pattern in case.info["run"]["ir"]:
        if pattern == r"zext i8 [^\n]+ to i32":
            body = function(ir, select("Main")["symbol"])[2]
            require(results and re.search(pattern, body[results[-1]["offset"]:]), "missing byte promotion after call")
            results.append(dict(pattern=pattern, verified=True))
            continue
        require(pattern in SITES, "unmapped original expectation " + pattern)
        name, origin, returns, operands, owner, method = SITES[pattern]
        callee, caller = select(name), select(origin)
        require(callee["owner_type_arguments"] == owner and callee["function_type_arguments"] == method, name)
        site = callee["site"]
        require(site["file"] == "main.lite" and 0 <= site["start"] < site["end"] <= len(case.src), name)
        text = case.src[site["start"]:site["end"]].decode("utf8")
        require(re.search(r"\b" + name.split(".")[-1] + r"\(", text), "wrong source " + text)
        result, params, _ = function(ir, callee["symbol"])
        require(returns == result and types(params) == operands, "wrong definition signature " + name)
        if name in ("Step", "Take"):
            require(params.startswith("ptr %out, ptr %error,"), "exception slots " + name)
        body = function(ir, caller["symbol"])[2]
        edges = list(re.finditer(r"\bcall " + returns + " @" + re.escape(callee["symbol"]) + r"\(([^)]*)\)", body))
        require(len(edges) == 1 and types(edges[0][1]) == operands, f"missing or mistyped {origin} -> {name}")
        results.append(dict(pattern=pattern, caller=origin, callee=name, symbol=callee["symbol"],
                            offset=edges[0].start(), source=text, signature=[returns, operands]))
    if case.name.startswith("cleanup_"):
        require([r["callee"] for r in results] == ["Step", "Take"] and results[0]["offset"] < results[1]["offset"],
                "argument/callee order")
    return results


def negative(case, ir, instances):
    chosen = next(i for i in instances if i["declaration"] == "Box.Get")
    edge = "call i8 @" + chosen["symbol"]
    require(ir.count(edge) == 1, "invalid positive control")
    probes = [(ir.replace(edge, "call i8 @other"), instances), (ir.replace(edge, "call i32 @" + chosen["symbol"]), instances),
              (ir.replace("zext i8", "sext i8"), instances), (ir, instances + [chosen]),
              (ir, [i | {"owner_type_arguments": ["int"]} if i == chosen else i for i in instances])]
    for text, table in probes:
        try:
            calls(case, text, table)
        except ValueError:
            continue
        raise ValueError("accepted a corrupted IR or instance mapping")
    return len(probes)


def independent(h, case, path, lite):
    report = h.check_cli(case, path, lite, build=True)
    target = case.info["run"]
    obj = path / ".lite/main"
    ir, link = (obj / "program.ll").read_text("utf8"), (obj / "program.map").read_bytes().lower().split()
    # Preserve all the non-symbol assertions of checker_hand.check_codegen.
    gc = case.info.get("gc", False)
    require("define i32 @main(" in ir and b"program.obj" in link, "missing entry or object")
    require(("lite_gc_" in ir) == (b"gc.obj" in link) == gc, "GC linkage")
    if "effects" in target:
        require((b"fs.obj" in link) == ("fs.read" in target["effects"]), "fs linkage")
    table = read_json(obj / "instances.json")
    require(report["instances"] == table, "CLI/sidecar disagreement")
    proof = calls(case, ir, table)
    controls = negative(case, ir, table) if case.name == "box" else 0
    save(path / "call-proof.json", dict(sha256=digest(obj / "program.ll"), calls=proof, controls=controls))
    exe = [path / "main.exe"]
    if "input" in target:
        h.check_runtime(h.run(path, "missing", exe, target["missing_exit"]), target)
        (path / "input.txt").write_bytes(target["input"].encode())
    return h.check_runtime(h.run(path, "program", exe, target["exit"]), target)


def main(chain, stage):
    install = chain / stage / "install"
    before = read_json(chain / stage / "record.json")
    output = ROOT / "target/v07/G/hand" / stage
    output.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(dir=output))
    print(work, flush=True)
    with ZipFile(ROOT / "target/v07/G/baseline/0001/5593cf4.zip") as z:
        require(z.comment.decode() == "5593cf467698a181062b552895796ebcf121ed67", "wrong base")
        for item in z.namelist():
            if item.startswith(("tests/", "selfhost/", "std/", "tools/", "examples/")):
                z.extract(item, work)
    require(digest(work / "tools/checker_hand.py") == GOLD, "wrong hand oracle")
    sys.path.insert(0, str(work / "tools"))
    import checker_hand as h
    catalog = h.lines((h.HAND / "cases.jsonl").read_bytes())
    cases = {item["id"]: h.Case(item) for item in catalog}
    require(len(cases) == len(catalog) == 139 and set(cases) == {d.name for d in h.HAND.iterdir() if d.is_dir()},
            "changed case inventory")
    h.self_test(cases)
    env = environment(work, install)
    os.environ.update(env)
    os.environ["LITE_LINK"] = str(Path(env["LIB"].split(";")[0]).parents[1] / "bin/Hostx64/x64/link.exe")
    lite, native, checker = (install / (n + ".exe") for n in ("lite", "native", "checker"))
    for name in TARGETS:
        require(digest(install / (name + ".exe")) == before["install"][name + ".exe"], "wrong program")
    result = dict(status="incomplete", stage=stage, compiler=digest(lite), source=before["source"], oracle=GOLD,
                  cases={}, mapped=[], allocation_pairs={}, failures={})
    out = work / "report.json"
    save(out, result)
    root = work / "cases"
    h.rejected_builds(root / "independent", native, selfhost=True)
    for case in cases.values():
        path = root / case.name
        case.stage(path)
        row = dict(rejected=case.bad, allocations=None)
        for label in ("check", "build", "events"):
            try:
                if label == "check":
                    h.check_cli(case, path, lite)
                elif label == "events":
                    h.compare(case, path, checker, 0, 2)
                elif case.info.get("run", {}).get("ir"):
                    row["allocations"] = independent(h, case, path, lite)
                    result["mapped"].append(case.name)
                else:
                    row["allocations"] = h.native(case, path, lite)
                row[label] = "passed"
            except Exception as e:
                row[label] = "failed"
                result["failures"][case.name + "/" + label] = str(e)
                print(case.name, label, str(e)[:160], flush=True)
        result["cases"][case.name] = row
        save(out, result)
    require(not result["failures"], "hand differences recorded in " + str(out))
    require(len(result["mapped"]) == 8, "wrong symbol coverage")
    for case in cases.values():
        control = case.info.get("run", {}).get("allocation_control")
        if control:
            left, right = (result["cases"][n]["allocations"] for n in (case.name, control))
            require(left <= right, f"allocation regression {case.name} {left} > {right}")
            result["allocation_pairs"][case.name] = [left, right]
    h.rejected_builds(root / "complete", lite)
    result.update(status="passed", count=len(cases))
    save(out, result)
    print(stage, len(cases), "hand cases passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("chain", type=Path)
    parser.add_argument("stage", choices=["C1", "C2", "C3"])
    options = parser.parse_args()
    main(options.chain.resolve(strict=True), options.stage)
