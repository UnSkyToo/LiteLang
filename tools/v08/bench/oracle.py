"""Independent A06/A31/A61 evidence checks. External verification only."""
from fractions import Fraction
from hashlib import sha256
import json
from pathlib import Path
import re
import struct
from statistics import median
from zipfile import ZipFile

from archive import require

POLICY = Path(__file__).with_name("plan.json")
FROZEN = "47a38162ebbdc2ca35c89a15a588ca32bc86ccc51e9d4adb2581c342086023e6"
LANES = ("A", "A2", "B")


def policy(raw):
    require(sha256(raw.replace(b"\r\n", b"\n")).hexdigest() == FROZEN, "policy changed")
    return json.loads(raw)


PLAN = policy(POLICY.read_bytes())
INPUT = POLICY.with_name("workload.json")
INPUT_DIGEST = "8edbe598d07fee28667da2a6b9c4e1ef7e34bdf6940edb428702ed1fc202af62"


def fraction(number):
    return [number.numerator, number.denominator]


def compare(a, b, metric):
    require(len(a) == len(b) == 12, "missing or extra pair")
    require(all(type(n) is int and n > 0 for n in a + b), "invalid measurement")
    absolute, num, den = PLAN["budgets_absolute_numerator_denominator"][metric]
    deltas = [y - x for x, y in zip(a, b, strict=True)]
    margins = [d - max(absolute, Fraction(x * num, den)) for x, d in zip(a, deltas, strict=True)]
    low, high = (sorted(margins)[k - 1] for k in PLAN["order_statistics"])
    status = "within" if high <= 0 else "excess" if low > 0 else "uncertain"
    return dict(status=status, interval=[fraction(low), fraction(high)], differences=deltas,
                margins=list(map(fraction, margins)))


def summarize(a, control, b, metric):
    paired = compare(a, b, metric)
    forward = compare(a, control, metric)
    reverse = compare(control, a, metric)
    if forward["status"] != "within" or reverse["status"] != "within":
        paired["status"] = "unstable_control"
    return dict(paired, control=forward, reverse=reverse)


def size(a, b, metric):
    absolute, num, den = PLAN["budgets_absolute_numerator_denominator"][metric]
    require(a > 0 and b > 0, "missing artifact")
    return dict(old=a, new=b, delta=b-a, review=(b-a)*den > max(absolute*den, a*num))


def package(path):
    with ZipFile(path) as z:
        names = [s.casefold() for s in z.namelist()]
        require(names and len(set(names)) == len(names) and z.testzip() is None, "broken package")
        return dict(package_bytes=path.stat().st_size, expanded=sum(x.file_size for x in z.infolist()),
                    members=len(names), sha256=sha256(path.read_bytes()).hexdigest())


def answers(text):
    raw = text.encode()
    return {"Scan/ascii": sum(raw), "Scan/mixed": sum(raw + "中文".encode()),
            "Text": 2*len(raw)+raw[0], "Collection": len(set(raw)),
            "Boundary": sum(x < len(raw) for x in boundary())}


def boundary():
    return [1,4,8,12,15,15,17,20,23,30,45,60,72,84,96,100] + list(range(101,4181))


def workload(project):
    raw = INPUT.read_bytes()
    require(sha256(raw).hexdigest()==INPUT_DIGEST,"unapproved workload manifest")
    manifest = json.loads(raw)
    require(manifest["policySha256"]==FROZEN and manifest["input"]==PLAN["micro_input"],"policy mismatch")
    for name, digest in manifest["files"].items():
        require(sha256((project/name).read_bytes()).hexdigest()==digest,"changed workload "+name)
    spec = manifest["boundary"]
    data = boundary()
    require(spec["prefix"]==data[:16] and spec["inclusiveTail"]==[101,4180] and
            spec["items"]==len(data)==4096 and data==sorted(data) and len(set(data))==4095
            and data[3:7]==[12,15,15,17], "unsorted boundary or duplicate changed")
    require(sha256(struct.pack("<4096i",*data)).hexdigest()==spec["i32LeSha256"],"table bytes")
    for length, index in spec["byteLengthToFirstIndex"].items():
        require(sum(v < int(length) for v in data)==index,"wrong partition index")
    require(manifest["answers"]==answers(manifest["input"]) and
            set(manifest["answers"])==set(PLAN["micro"]),"answers")
    for label, suffix in (("Scan/ascii",""),("Scan/mixed","中文")):
        data = (manifest["input"]+suffix).encode()
        for start in range(len(data)):
            rotated = data[start:]+data[:start]
            require(sum(rotated)==manifest["answers"][label],"rotated byte sum")
    return manifest


def order(observed):
    require(observed == PLAN["order"], "wrong order or missing sample")


def bodies(ir, table):
    """Inspect this build's own instance ids, never reuse ids from another build."""
    ops = {"Scan":["lite_byte_at_site"],"Collection":["lite_table_put","lite_table_count"],
           "Text":["lite_builder","lite_append","lite_append","lite_byte_at_site"],
           "Boundary":["lite_list_at"]}
    ids = {}
    for name in [*ops,"Loop","Consume"]:
        matches = [row["id"] for row in table["instances"] if row["name"]==name]
        require(len(matches)==1,"ambiguous instance "+name)
        ids[name] = matches[0]
    edges = {(edge["from"],edge["to"]) for edge in table["edges"] if edge["kind"]=="direct"}
    for name, markers in ops.items():
        require(all((ids[name],ids[dest]) in edges for dest in ("Loop","Consume")),"missing edge "+name)
        match = re.search(r"(?ms)^define internal void @F\."+str(ids[name])+r"\(.*?^}",ir)
        require(match,"missing workload "+name)
        body = match.group()
        if name=="Scan":
            # One variable remainder selects the byte, another advances the
            # start for the next operation. The checksum alone cannot see this.
            before, _, after = body.partition("@lite_byte_at_site(")
            require("srem i32" in before and "srem i32" in after,"missing scan rotation")
        for symbol in [f"F.{ids['Loop']}",*markers,f"F.{ids['Consume']}"]:
            _, found, body = body.partition("@"+symbol+"(")
            require(found,"missing operation "+name+" "+symbol)


def program_evidence(report, root):
    build = json.loads((root/"build/build.json").read_bytes())
    require(build["ok"] and len(build["outputs"])==1,"unknown benchmark build")
    row = build["outputs"][0]
    config = row["config"]
    tools = row["toolchain"]["files"]
    require(config["profile"]=="release" and config["optimize"]=="speed" and config["debug"]=="none"
            and config["no_gc"] and config["mir_opt"]=="on" and not config["test_runtime"]
            and not config.get("coverage") and "rt" in tools and "rt_test" not in tools,"probe build")
    files = {}
    for key in ("instances","ir","exe"):
        path = Path(row["artifacts"][key])
        files[key] = path.read_bytes()
        require(sha256(files[key]).hexdigest()==row["sha256"][key],"artifact changed "+key)
    require(report["program"]==row["sha256"]["exe"] and (root/"program.exe").read_bytes()==files["exe"],
            "program substitution")
    return files["ir"].decode(), json.loads(files["instances"])


def verify_micro(report, root):
    workload(root/"build/inputs")
    bodies(*program_evidence(report,root))
    text = PLAN["micro_input"]
    wanted = {"perf/loads/" + k: v for k, v in answers(text).items()}
    require(report["schema"] == "lite.bench-run/1" and len(report["cases"]) == len(wanted), "scope")
    for number, row in enumerate(report["cases"]):
        expected = wanted.pop(row["id"])
        require(row["answer"] == expected, "wrong independent answer")
        order([" ".join(LANES[int(i)] for i in seq) for seq in row["order"]])
        require([x["lane"] for x in row["lanes"]] == [0, 1, 2], "lane identity")
        batch = int(row["lanes"][0]["result"]["operations"])
        require(0 < batch <= 1048576 and not batch & (batch-1), "invalid calibration")
        hz = row["lanes"][0]["result"]["frequencyHz"]

        def read(label, n):
            folder = root / f"{number}-{label}"
            require((folder / "status").read_text().split() == ["0",str((folder/"stdout").stat().st_size),"0"]
                    and not (folder / "stderr").read_bytes(), "failed process")
            event = json.loads((folder / "stdout").read_bytes())
            require(event["answer"] == expected and event["operations"] == n
                    and event["frequency"] == hz and int(hz) > 0, "work changed")
            return event

        for lane in range(3):
            read(f"precheck-{lane}", 1)
            read(f"warm-{lane}", batch)
        n = 1
        while n <= batch:
            ns = int(read(f"calibrate-{n}-0", n)["ns"])
            require((ns >= 10_000_000) == (n == batch), "calibration threshold")
            n *= 2
        for lane, series in enumerate(row["lanes"]):
            result = series["result"]
            require(result["verified"] and result["input"] == text and result["id"] == row["id"]
                    and result["runId"] == report["runId"] and result["clock"] == "QPC"
                    and result["frequencyHz"] == hz and int(result["operations"]) == batch, "identity")
            records = [read(f"sample-{i}-{seq.index(str(lane))}-{lane}", batch)
                       for i, seq in enumerate(row["order"])]
            require([r["ns"] for r in records] == result["samplesNs"]
                    and [r["peak"] for r in records] == series["peakBytes"], "sample substitution")
            require(int(result["peakBytes"]) == max(map(int, series["peakBytes"])), "peak")
            samples = list(map(Fraction, result["samplesNs"]))
            m = median(samples)
            for key, val in (("medianNs",m), ("madNs", median([abs(x-m) for x in samples]))):
                require(Fraction(*map(int,series["summary"][key])) == val, key)
        for key, metric in (("batchNs","batch_ns"), ("peakBytes","peak_bytes")):
            sequences = [list(map(int, s["result"]["samplesNs"] if key == "batchNs" else s["peakBytes"]))
                         for s in row["lanes"]]
            verdict = summarize(*sequences, metric)
            observed = row[key]
            require(observed["status"] == verdict["status"] and
                    all(observed[k] == verdict[k]["status"] for k in ("control","reverse")) and
                    [Fraction(int(observed[k]),observed["denominator"]) for k in ("low","high")] ==
                    [Fraction(*v) for v in verdict["interval"]], "verdict")
    require(not wanted, "missing required row")
