"""Validate two development calibration archives. Produces no speed ranking."""
from hashlib import sha256
from pathlib import Path
import argparse
import json
import os
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from archive import require
from oracle import INPUT_DIGEST, FROZEN, answers, verify_micro, workload


def calibrations(root):
    report = json.loads((root/"result.json").read_bytes())
    verify_micro(report,root)
    require(report["runId"]==root.name,"run name")
    rows = {}
    for i, case in enumerate(report["cases"]):
        n = int(case["lanes"][0]["result"]["operations"])
        precheck = [json.loads((root/f"{i}-precheck-{k}/stdout").read_bytes())["answer"] for k in range(3)]
        final = json.loads((root/f"{i}-calibrate-{n}-0/stdout").read_bytes())
        rows[case["id"]] = dict(answers=precheck,operations=n,threshold_ns=int(final["ns"]))
    return {k:report[k] for k in ("runId","key","snapshot","program","baseProgram","baseline")} | dict(rows=rows)


def challenges(root, output):
    spec = workload(root/"build/inputs")
    exe = root/"program.exe"
    cases = [("Boundary","a"*int(n),i) for n,i in spec["boundary"]["byteLengthToFirstIndex"].items()]
    # 15 UTF-8 bytes, 5 scalars. Distinguish the byte-length query from a scalar count.
    cases.append(("Boundary","文"*5,4))
    for text in ("x","bca012","中文","1234567890123456"):
        for name, value in answers(text).items():
            cases.append((name,text,value))
    for i,(name,text,value) in enumerate(cases):
        # Both scan variants wrap their starting index at least once.
        iterations = 32
        args = [exe,"perf/loads/"+name,str(iterations),text]
        env = dict(SystemRoot=os.environ["SystemRoot"],TMP=str(output),TEMP=str(output))
        result = subprocess.run(args,cwd=output,env=env,capture_output=True,timeout=30)
        (output/f"{i}.out").write_bytes(result.stdout)
        (output/f"{i}.err").write_bytes(result.stderr)
        require(result.returncode==0 and not result.stderr,"dynamic challenge "+name)
        row = json.loads(result.stdout)
        require(row["answer"]==value and row["operations"]==iterations,"dynamic answer "+name)
    return [{"id":name,"inputLength":len(text.encode()),"inputDigest":sha256(text.encode()).hexdigest(),
             "answer":value} for name,text,value in cases]


def main(first, second, output):
    output.mkdir(parents=True)
    a = calibrations(first)
    b = calibrations(second)
    require(a["runId"]!=b["runId"] and not a["baseline"] and b["baseline"]==a["runId"] and
            b["baseProgram"]==a["program"] and a["key"]==b["key"] and a["snapshot"]==b["snapshot"],
            "incomparable calibration archives")
    results = challenges(second,output)
    summary = dict(policy=FROZEN,input=INPUT_DIGEST,first=a,second=b,dynamic=results,
                   scope="functional calibration only; no ranking")
    (output/"calibration.json").write_text(json.dumps(summary,indent=2)+"\n",encoding="utf-8")
    print("PASS two calibrations, five workloads,",len(results),"dynamic challenges")


if __name__=="__main__":
    parser = argparse.ArgumentParser(description="Replays trusted local benchmark programs only")
    for name in ("first","second","output"):
        parser.add_argument(name,type=lambda p:Path(p).resolve())
    args = parser.parse_args()
    main(args.first,args.second,args.output)
