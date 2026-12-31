"""G-only, independent Windows release measurement. Never called by lite bench."""
import argparse
import ctypes as ct
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import shutil
import struct
import subprocess
import sys
import time
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE))
from archive import experiment, require
from oracle import INPUT_DIGEST, PLAN, FROZEN, order, package, size, summarize, verify_micro, workload

ROOT = HERE.parents[2]
OLD_ZIPS = ("c50b19c3844293471aba67fbb52465d7f761bd7d7ca325560ed539de56abc435",
            "37089588aeae952ec2ca3f0d893b7c138c861fc2f84d2505dbe42bdca2a6e8a7")
FLAGS = ["--profile","release","--optimize","speed","--debug","none","--no-gc",
         "--linker","lld","--locked","--reproducible","--jobs","1","--why"]


def save(path, value):
    with path.open("x", encoding="utf-8", newline="\n") as f:
        json.dump(value, f, indent=2, ensure_ascii=False)
        f.write("\n")


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def image(path):
    data = path.read_bytes()
    pe = struct.unpack_from("<I", data, 60)[0]
    signature, machine, n, optional = struct.unpack_from("<4sHH12xH", data, pe)
    require((signature, machine) == (b"PE\0\0",0x8664) and n, "expected AMD64 image")
    sections = []
    for i in range(n):
        name, virt, raw, pos = struct.unpack_from("<8sI4xII", data, pe+24+optional+40*i)
        require(pos+raw <= len(data), "section extent")
        sections.append(dict(name=name.rstrip(b"\0").decode(), raw=raw, virtual=virt))
    return dict(bytes=len(data), sections=sections, sha256=sha256(data).hexdigest())


class Memory(ct.Structure):
    _fields_ = [("cb",ct.c_uint32),("faults",ct.c_uint32),("peak",ct.c_size_t),
                ("rest",ct.c_size_t*7)]


def counters(proc):
    handle = ct.c_void_p(int(proc._handle))
    mem = Memory()
    mem.cb = ct.sizeof(mem)
    io = (ct.c_uint64*6)()
    require(ct.windll.psapi.GetProcessMemoryInfo(handle,ct.byref(mem),mem.cb) and mem.peak,
            "missing peak working set")
    require(ct.windll.kernel32.GetProcessIoCounters(handle,ct.byref(io)), "missing process IO")
    return dict(peak_bytes=mem.peak, read_bytes=io[3], write_bytes=io[4])


def spawn(cwd, argv, name, env, expected=0, timeout=30):
    base = cwd / name
    save(base.with_suffix(".argv"), list(map(str,argv)))
    with base.with_suffix(".out").open("xb") as out, base.with_suffix(".err").open("xb") as err:
        start = time.perf_counter_ns()
        with subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                              stdout=out, stderr=err) as proc:
            try:
                code = proc.wait(timeout)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            elapsed = time.perf_counter_ns() - start
            event = counters(proc)
    output = base.with_suffix(".out").read_bytes()
    event.update(process_ns=elapsed, exit=code, output_bytes=len(output))
    save(base.with_suffix(".json"),event)
    require(code == expected and not base.with_suffix(".err").stat().st_size,
            f"{base}: exit {code}, expected {expected} or stderr")
    return output, event


def trial(folder, kit, source, compiler, sequence):
    folder.mkdir()
    exe = kit / "lite.exe"
    env = dict(SystemRoot=os.environ["SystemRoot"], LIB=os.environ["LIB"],
               TEMP=str(folder), TMP=str(folder), PATH=os.path.join(os.environ["SystemRoot"],"System32"),
               LITE_TOOLCHAIN=str(kit/"toolchain"))
    path = folder / "batch.lite"
    fixed = (1700000000,1700000000)
    path.write_bytes(source)
    os.utime(path,fixed)
    measures = {}

    def cli(name,args, version=True):
        flags = ["--json","--json-version","2"] if version else ["--json"]
        out, event = spawn(folder,[exe,*args,*flags],name,env)
        data = json.loads(out)
        require(data["ok"] and not data.get("diagnostics") and out.endswith(b"\n")
                and (not version or data["version"] == 2), name)
        if "page" in data:
            require(not data["page"].get("truncated") and not data["page"].get("next_cursor")
                    and data["coverage"]["complete"], "incomplete "+name)
        if name != "lock":
            measures[name] = event
        return data

    cli("lock",["toolchain","lock","--linker","lld"],False)
    lock = folder/"lite.toolchain.lock"
    original = lock.read_bytes()
    require(("lite="+digest(exe)).encode() in original.splitlines(),"compiler lock")
    require(cli("check",["check",path.name,"--no-gc"])["result"]["requires_gc"] is False,"unexpected GC")
    for target in PLAN["check_targets"]:
        doc = cli("check-"+target,["check","--project",str(compiler/"lite.toml"),"--target",target,"--no-gc"])
        require(doc["result"]["targets"][0]["target"] == target,"wrong target")
    budget = ["--max-bytes",str(PLAN["max_bytes"])]
    questions = PLAN["questions"]
    save(folder/"questions.json",dict(version=2,entry=path.name,questions=questions))
    groups = ["single","batch"] if sequence % 2 else ["batch","single"]
    for group in groups:
        if group == "batch":
            reply = cli("batch",["query","--batch","questions.json",*budget])
            batch = reply["results"]
            require(reply["work"] == dict(analyses=1,body_checks=4,listings=1,parses=1,reads=1),
                    "changed analysis workload")
            measures["batch"]["work"] = reply["work"]
            require([(r["id"],r["kind"],r["reliability"]) for r in batch] ==
                    [(q["id"],q["kind"],"known") for q in questions],"batch coverage")
        else:
            results = []
            for q in questions:
                select = ["--offset",str(q["offset"])] if "offset" in q else ["--span","596..648","--why"]
                results.append(cli(q["kind"],[q["kind"],path.name,*select,*budget])["result"])
            events = [measures[q["kind"]] for q in questions]
            measures["single"] = {k:sum(e[k] for e in events) for k in
                                  ("process_ns","output_bytes","read_bytes","write_bytes")}
            measures["single"]["peak_bytes"] = max(e["peak_bytes"] for e in events)
    require([r["result"] for r in batch] == results, "batch does not match single")
    require(max(measures[k]["output_bytes"] for k in ("definition","type","ownership","batch")) <=
            PLAN["max_bytes"], "query byte budget")
    symbol = results[0]["symbol"]
    call = results[1]["call"]
    owned = results[2]
    require(symbol["name"] == "ReportTo" and symbol["definition"] ==
            dict(file="batch.lite",start=219,end=227) and call["receiver_type"] == "Batch<int>"
            and call["method_type_arguments"] == ["Total"] and call["owner_type_arguments"] == ["int"]
            and call["site"] == dict(file="batch.lite",start=596,end=648)
            and any(d["implementation"]["definition"]["start"] == 120 for d in results[1]["dispatches"])
            and owned["ownership"]["argument_mode"] == "mut" and
            any(a["path"] == "total" and a["action"] == "borrow_mut" and a["site"]["start"] == 615
                for a in owned["accesses"]), "query oracle")
    impact = cli("impact",["impact",path.name,"--offset","603",*budget])["result"]
    require(impact["actual_calls"][0]["callee"] == "Batch<int>.ReportTo<Total>","impact")
    require(not (folder/".lite").exists(),"nonempty cold cache")
    for step, code in zip(("cold","hot","edit"),PLAN["return_codes"],strict=True):
        if step == "edit":
            a,b = PLAN["edit"]
            require(source.count(a.encode()) == 1 and len(a) == len(b),"edit")
            path.write_bytes(source.replace(a.encode(),b.encode()))
            os.utime(path,fixed)
        build = cli(step,["build",path.name,*FLAGS])
        require(build["publication"] == "published" and build["backend"] == "selfhost"
                and len(build["outputs"]) == 1,step)
        row = build["outputs"][0]
        config = row["config"]
        files = row["toolchain"]["files"]
        require("rt_test" not in files and "gc_test" not in files and
                files["rt"]["sha256"] == digest(kit/"toolchain/lib/lite_rt.lib"),"runtime identity")
        require(config["locked"] and config["reproducible"] and config["no_gc"]
                and not config["gc"] and not config["test_runtime"] and config["mir_opt"] == "on"
                and not config.get("coverage") and [config[k] for k in ("profile","optimize","debug","linker")]
                == ["release","speed","none","lld"],"probe or wrong config")
        state = "hit" if step == "hot" else "rebuilt"
        require([(p["phase"],p["result"]) for p in row["phases"]] ==
                [(k,state) for k in ("emit","object","link")],"cache state")
        program = folder / row["output"]
        require(digest(program) == row["sha256"]["exe"],"wrong executable")
        if step == "cold":
            cold = digest(program)
        else:
            require((digest(program) == cold) == (step=="hot"),"unchanged edit or changed hot")
        measures[step].update(exe_bytes=program.stat().st_size,source_sha256=digest(path))
        if step == "hot":
            instances = folder / row["artifacts"]["instances"]
            require(digest(instances) == row["sha256"]["instances"],"instance table")
            save(folder/"hot-image.json",dict(image=image(program), instance_bytes=instances.stat().st_size,
                                             instance_count=len(json.loads(instances.read_bytes())["instances"]),
                                             instance_digest=digest(instances), phases=row["phases"]))
        for name in (["first","repeat"] if step == "cold" else ["run-"+step]):
            out, event = spawn(folder,[program],name,env,code)
            require(not out,"unexpected output")
            if step == "cold":
                measures[name] = event
    require(original == lock.read_bytes(),"lock changed")
    require(set(measures) == set(PLAN["common"]) | {"check-"+t for t in PLAN["check_targets"]},"workload")
    save(folder/"measurements.json",measures)
    return measures


def compare_kits(kit, zips):
    dev, samples = map(package,zips)
    with ZipFile(zips[0]) as z:
        images = {}
        for name in PLAN["check_targets"]:
            path = kit / (name+".exe")
            images[name] = image(path)
            require(sha256(z.read(path.name)).hexdigest() == images[name]["sha256"],"kit mismatch")
    libs = {f.name:dict(bytes=f.stat().st_size,sha256=digest(f)) for f in (kit/"toolchain/lib").glob("*.lib")}
    require("lite_rt.lib" in libs,"runtime")
    return dict(dev=dev,samples=samples,images=images,libs=libs)


def probes(kit, run_dir, report, env):
    """Separate untimed replay. Never include durations from this build."""
    work = run_dir/"probes"
    work.mkdir()
    generated = run_dir/"build/generated"
    shutil.copytree(generated, work/"suite",ignore=shutil.ignore_patterns(".lite"))
    argv = [kit/"lite.exe","build","--project","lite.toml","--target","suite","--jobs","1",
            "--profile","release","--optimize","speed","--no-gc","--linker","lld","--debug","none",
            "--test-runtime","--no-cache","--json","--json-version","2"]
    build = subprocess.run(argv,env=env,cwd=work/"suite",capture_output=True,timeout=60)
    (work/"build.json").write_bytes(build.stdout)
    (work/"build.err").write_bytes(build.stderr)
    require(build.returncode==0 and not build.stderr,"resource build failed")
    row = json.loads(build.stdout)["outputs"][0]
    require(row["config"]["test_runtime"] is True, "missing resource probe")
    program = work/"suite"/row["output"]
    require(digest(program)==row["sha256"]["exe"]!=report["program"], "probe identity")
    results = {}
    for index, case in enumerate(report["cases"]):
        count = case["lanes"][2]["result"]["operations"]
        run = subprocess.run([program,case["id"],count,PLAN["micro_input"]],cwd=work,
                             env=env|dict(LITE_TEST_COPIES="1",LITE_TEST_LIST="1"),
                             capture_output=True,timeout=30)
        (work/f"{index}.out").write_bytes(run.stdout)
        (work/f"{index}.err").write_bytes(run.stderr)
        require(run.returncode == 0, "probe exit")
        record = json.loads(run.stdout)
        require(record["answer"]==case["answer"] and record["operations"]==int(count),"probe behavior")
        match = re.fullmatch(r"lite:copy bytes=(\d+)\nlite:list copies=(\d+) retains=(\d+) releases=(\d+)\n"
                             r"lite:alloc calls=([1-9]\d*) live=0\n",run.stderr.decode("ascii").replace("\r\n","\n"))
        require(match, "probe counters or live allocations")
        keys = ["text_copy_bytes","list_copies","list_retains","list_releases","allocation_calls"]
        results[case["id"]] = dict(zip(keys,map(int,match.groups()),strict=True),operations=count)
    save(work/"resources.json",dict(scope="whole process including setup and reporting",cases=results))


def run(args):
    base = args.directory
    base.mkdir(parents=True)
    project = ROOT/"tests/v08/bench/project"
    save(base/"workload.json",dict(input=workload(project),sha256=INPUT_DIGEST))
    save(base/"schedule.json",dict(policy=PLAN, digest=FROZEN, host=sha256(platform.node().encode()).hexdigest(),
                                   cpu=platform.processor(), os=platform.platform(),
                                   executor={p.name:digest(p) for p in HERE.glob("*.py")}))
    old = compare_kits(args.old,args.old_zips)
    new = compare_kits(args.new,args.new_zips)
    require(tuple(old[k]["sha256"] for k in ("dev","samples")) == OLD_ZIPS,"old package")
    for name in ("opt.exe","llc.exe","lld-link.exe"):
        require(digest(args.old/"toolchain/bin"/name) == digest(args.new/"toolchain/bin"/name),name)
    sizes = {f"{k}.{field}":size(old[k][field],new[k][field],"package_bytes")
             for k in ("dev","samples") for field in ("package_bytes","expanded")}
    for key in PLAN["check_targets"]:
        sizes[key] = size(old["images"][key]["bytes"],new["images"][key]["bytes"],"exe_bytes")
    save(base/"deployment.json",dict(old=old,new=new,comparisons=sizes))
    source = (args.old/"examples/batch.lite").read_bytes()
    require(len(source)==674 and sha256(source).hexdigest()==PLAN["batch_sha256"] and
            (args.new/"examples/batch.lite").read_bytes()==source,"different source")
    compiler = base/"b0"
    shutil.copytree(args.old/"selfhost",compiler)
    inputs = {p.relative_to(compiler).as_posix():digest(p) for p in compiler.rglob("*") if p.is_file()}
    with ZipFile(args.old_zips[0]) as z:
        require(inputs == {name[9:]:sha256(z.read(name)).hexdigest() for name in z.namelist()
                           if name.startswith("selfhost/") and not name.endswith("/")},"changed B0 inputs")
    save(base/"b0.json",inputs)
    kits = dict(A=args.old,A2=args.old,B=args.new)
    for key, kit in kits.items():
        trial(base/("warm-"+key),kit,source,compiler,0)
    samples, observed = [], []
    for i, seq in enumerate(PLAN["order"],1):
        data = {}
        for lane in seq.split():
            data[lane] = trial(base/f"{i:02d}-{lane}",kits[lane],source,compiler,i)
        observed.append(" ".join(data))
        samples.append(data)
    order(observed)
    require(inputs == {p.relative_to(compiler).as_posix():digest(p)
                       for p in compiler.rglob("*") if p.is_file()},"B0 changed during measurement")
    require(old==compare_kits(args.old,args.old_zips) and new==compare_kits(args.new,args.new_zips),
            "changed kit or package")
    summary = {}
    for name, metrics in samples[0]["A"].items():
        for metric in sorted(metrics.keys() & {"process_ns","peak_bytes","exe_bytes"}):
            series = [[r[lane][name][metric] for r in samples] for lane in kits]
            summary[name+"."+metric] = summarize(*series,metric)
    review = [k for k,v in summary.items() if v["status"] != "within"]
    review += [key for key, item in sizes.items() if item["review"]]
    save(base/"common.json",dict(summary=summary,review=review,
         scope="root-process QPC wall time, peak working set and process IO; child IO and allocation counters unobserved"))
    save(base/"x05.json",experiment(args.new/"toolchain/lib",measure=True))
    fixture = base/"fixture"
    shutil.copytree(project,fixture,ignore=shutil.ignore_patterns(".lite"))
    workload(fixture)
    env = {k:os.environ[k] for k in ("SystemRoot","LIB","COMPUTERNAME","PROCESSOR_IDENTIFIER","TEMP","TMP")}
    env["LITE_TOOLCHAIN"] = str(args.new/"toolchain")
    command = [args.new/"lite.exe","bench","--input",PLAN["micro_input"],"--json"]
    for label in ("baseline","paired"):
        out,_ = spawn(fixture,command,label,env,timeout=1800)
        report = json.loads(out)
        run_dir = fixture/".lite/bench-runs"/report["runId"]
        require(json.loads((run_dir/"result.json").read_bytes()) == report,"archived result")
        verify_micro(report,run_dir)
        if label=="paired":
            require(report["baseline"] == command[-1], "wrong micro baseline")
            probes(args.new,run_dir,report,env)
        command.extend(["--baseline",report["runId"]])
    save(base/"complete.json",dict(common_review=review,new_only="bench; no v0.7.0 ranking",
                                  bootstrap="see G stage records", release_decision=False))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exclusive", action="store_true", required=True, help="G has reserved the host")
    for key in ("old","new","directory"):
        parser.add_argument("--"+key,type=lambda x:Path(x).resolve(),required=True)
    for key in ("old-zips","new-zips"):
        parser.add_argument("--"+key,nargs=2,type=lambda x:Path(x).resolve(),required=True)
    options = parser.parse_args()
    require(os.name=="nt" and not options.directory.exists(),"new Windows measurement directory required")
    try:
        run(options)
    except Exception as error:
        if options.directory.is_dir():
            save(options.directory/"first-difference.json",dict(reason=str(error),kind=type(error).__name__))
        raise
