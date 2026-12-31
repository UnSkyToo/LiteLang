"""Run with python -I. Independent controls, never a source of compiler facts."""
from pathlib import Path
import argparse
from copy import deepcopy
import json
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0,str(Path(__file__).resolve().parents[3]/"tools/v08/bench"))
from archive import experiment, require
from oracle import PLAN, POLICY, answers, compare, order, policy, size, summarize, verify_micro
from oracle import bodies, program_evidence, workload
from release import image


def reject(reason, fn, *args):
    try:
        fn(*args)
    except ValueError as error:
        require(reason in str(error), f"wrong failure {error}")
        return
    raise ValueError("accepted "+reason)


def controls():
    workload(Path(__file__).resolve().parent/"project")
    order(PLAN["order"])
    reject("wrong order", order, PLAN["order"][::-1])
    reject("wrong order", order, PLAN["order"][:-1])
    raw = POLICY.read_bytes()
    reject("policy changed",policy,raw.replace(b"5000000,",b"9000000,"))
    a = [8_000_000]*12
    high = [10_000_001]*12
    for bad, expected in ((0,"within"),(1,"within"),(2,"within"),(3,"uncertain"),
                          (9,"uncertain"),(10,"excess"),(12,"excess")):
        b = high[:bad]+[10_000_000]*(12-bad)
        result = summarize(a,a,b,"batch_ns")
        require(result["status"]==expected and len(result["differences"])==12,"order statistics")
    require(summarize(a,[6_000_000]*12,high,"batch_ns")["status"]=="unstable_control","reverse noise")
    reject("missing",compare,a,high[1:],"process_ns")
    reject("invalid",compare,a,[0]+high[1:],"process_ns")
    require(compare([8_000_001]*12,[10_000_001]*12,"batch_ns")["interval"]==[[-1,4],[-1,4]],"rounding")
    require(not size(40960,45056,"exe_bytes")["review"] and
            size(40960,45057,"exe_bytes")["review"],"size boundary")
    require(answers(PLAN["micro_input"])==
            {"Scan/ascii":1015,"Scan/mixed":2115,"Text":127,"Collection":14,"Boundary":4},"workload drift")


def smoke(exe):
    require(subprocess.run([exe],timeout=30).returncode==0,"native comparisons")
    for name,n in [("ok","0"),("ok","01"),("ok","1048577"),("skip","2"),("break","2"),
                   ("dirty","2"),("never","2"),("again","2"),("double","2")]:
        p = subprocess.run([exe,name,n,"a"],capture_output=True,timeout=30)
        require((p.returncode,p.stdout,p.stderr)==(1,b"",b""),name+" "+n)
    p = subprocess.run([exe,"ok","2","中文"],capture_output=True,timeout=30,check=True)
    value = json.loads(p.stdout)
    require(not p.stderr and value["answer"]==6 and value["operations"]==2 and
            int(value["frequency"])>0 and int(value["peak"])>0 and int(value["ns"])>=0,"positive")


def evidence(directory):
    original = json.loads((directory/"result.json").read_bytes())
    verify_micro(original,directory)
    ir, table = program_evidence(original,directory)
    reject("missing operation", bodies, ir.replace("@lite_table_put(", "@deleted("), table)
    reject("missing scan rotation", bodies, ir.replace("srem i32", "add i32"), table)
    changed = deepcopy(original)
    changed["cases"][0]["answer"] += 1
    reject("wrong independent answer", verify_micro, changed, directory)
    changed = deepcopy(original)
    changed["cases"][0]["lanes"][2]["result"]["operations"] = "0"
    reject("identity", verify_micro, changed, directory)
    changed = deepcopy(original)
    values = changed["cases"][0]["lanes"][0]["result"]["samplesNs"]
    values.remove(max(values,key=int))
    reject("sample substitution", verify_micro, changed, directory)
    changed = deepcopy(original)
    changed["cases"][0]["batchNs"]["high"] = "9999999999999999999999"
    reject("verdict", verify_micro, changed, directory)


if __name__=="__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--smoke",type=Path)
    parser.add_argument("--kit",type=Path)
    parser.add_argument("--report",type=Path,help="existing five-case .lite/bench-runs/run... directory")
    options = parser.parse_args()
    controls()
    if options.smoke:
        smoke(options.smoke.resolve())
    if options.kit:
        experiment(options.kit/"toolchain/lib")
        for name in PLAN["check_targets"]:
            image(options.kit/(name+".exe"))
    if options.report:
        evidence(options.report)
    print("PASS independent controls", "smoke" if options.smoke else "", "kit" if options.kit else "",
          "report" if options.report else "")
