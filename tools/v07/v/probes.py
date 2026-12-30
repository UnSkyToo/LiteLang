"""Port private fixture access to CoreInput. Preserve graph bodies and independent oracles."""
from pathlib import Path
import re
import runpy
import shutil
import sys

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from evidence import load, require


def replace(text, old, new):
    require(text.count(old) == 1, "fixture adapter requires unique anchor " + old)
    return text.replace(old, new)


def adapt(text):
    for name, mapped in (("Ty", "Ty"), ("Site", "Site"), ("World", "CoreInput"),
                         ("InstSignature", "CoreSignature"), ("InstMap", "CoreMap"),
                         ("Known", "Known"), ("Unknown", "Unknown")):
        text = re.sub(r"\b" + name + r"\b", "check." + mapped, text)
    return "import semantics.check;\n" + text


def abi_source(text):
    text = adapt(text).replace("Display(w, ", "w.Describe(")
    text = text.replace("w.Bodies[w.Instances[i].Body]", "w.BodyAt(w.InstanceAt(i).Body)")
    text = text.replace("w.Instances.Count", "w.InstanceCount()").replace("w.Instances[row]", "w.InstanceAt(row)")
    text = text.replace("w.Bodies[item.Body]", "w.BodyAt(item.Body)")
    text = replace(text, "InstSpecialize(mut w, item)", "w.Specialize(row)")
    text = replace(text, "foreach (let d in w.Decls) {", "while (def < w.DeclCount()) {\n"
                   "                    let d = w.Get(def);")
    start = text.index("    var w = Analyze(")
    end = text.index("    var signatures =", start)
    return text[:start] + """    let analysis = check.Analyze(project, false, false);
    var w = check.CoreTake(move analysis);
    match (check.CoreCheck(w, false)) {
        check.CoreStatus.Invalid(reason) => { print(reason); return 1; }
        check.CoreStatus.Rejected(errors) => {
            foreach (let err in errors) { print($"issue|{err.Code}|{err.Reason}|{err.At.Start}"); }
            return 1;
        }
        check.CoreStatus.Complete => {}
    }
""" + text[end:]


def flow_source(text, src):
    text = adapt(text)
    start = text.index("    w.Decls.Add(")
    end = text.index("    var layouts =", start)
    helper = """import semantics.source;
pub CoreInput FixtureWorld(source.Project project) {
    var w = Start(project, false);
""" + text[start:end] + """    return CoreTake(move w);
}
"""
    (src / "semantics/check/fixture.lite").write_bytes(helper.encode())
    text = replace(text[:start] + text[end:], "Start(project, false)", "check.FixtureWorld(project)")
    return text.replace("w.Types.", "w.")


def build(a, root, kind):
    import v06_oracle as oracle
    test = root / "tests/v06"
    trial = a.work / ("probe-" + kind)
    src = trial / "src"
    patterns = ["mir_control_state.lite", "mir_model.lite"]
    patterns += {"abi": ["mir_abi*.lite", "mir_helpers.lite"],
                 "mirverify": ["mir_abi*.lite", "mir_verify*.lite"],
                 "flow": ["mir_abi_model.lite", "mir_flow*.lite"]}[kind]
    for folder in ("syntax", "semantics"):
        shutil.copytree(root / "selfhost/src" / folder, src / folder)
    backend = src / "backend"
    backend.mkdir()
    for pattern in patterns:
        for file in (root / "selfhost/src/backend").glob(pattern):
            shutil.copyfile(file, backend / file.name)
    fixture = test / kind / ("graphs.lite" if kind == "flow" else "probe.lite")
    text = fixture.read_text("utf8")
    if kind == "abi":
        text = abi_source(text)
        entry = (fixture.parent / "entry.lite").read_text("utf8")
        entry = entry.replace("semantics.check", "backend").replace("check.AbiProbe", "backend.AbiProbe")
    else:
        if kind == "flow":
            text = flow_source(text, src)
            (trial / "input.lite").write_bytes(b"int Main() { return 0; }\n")
        call = "VProof" if kind == "mirverify" else "FlowFixtures"
        entry = "import backend;\nint Main() { return backend." + call + "(); }\n"
    (backend / "fixture.lite").write_bytes(text.encode())
    (src / "probe").mkdir()
    (src / "probe/main.lite").write_bytes(entry.encode())
    (trial / "lite.toml").write_bytes(b'[project]\nname="trial"\nsource="src"\n[targets]\nprobe="probe"\n')
    args = ["build", "--project", "lite.toml", "--target", "probe", "--no-gc", "--no-cache",
            "--linker", "lld", "--profile", "dev", "--debug", "none", "--json", "--json-version", "2"]
    rc, out, err = a.call(kind + "/compile", [a.exe("native"), *args], trial)
    obj = oracle.parse(out.read_bytes())
    require(not rc and not err.stat().st_size and obj["ok"] is True and obj["backend"] == "selfhost"
            and obj["publication"] == "published", f"{kind} build exit {rc}: {str(obj)[:600]}")
    exe = oracle.inside(trial, obj["output"])
    a.pin(exe, obj["sha256"]["exe"])
    return exe


def probe(a, root, kind):
    import v06_mirverify
    exe = build(a, root, kind)
    if kind == "abi":
        rc, out, err = a.call("abi/roundtrip", [sys.executable, "-I", "-B", Path(__file__).resolve(),
                              root, exe, a.exe("lite"), a.exe("native")], root, timeout=1200)
        require(rc == 0, err.read_text("utf8", errors="replace")[-900:])
        return load(out)
    rc, out, err = a.call(kind + "/events", [exe], a.work / ("probe-" + kind))
    require(not rc and not err.stat().st_size, f"{kind} trial exit {rc}")
    if kind == "mirverify":
        expected = (root / "tests/v06/mirverify/expected.txt").read_text("utf8").splitlines()
        return v06_mirverify.check_evidence(out.read_bytes(), expected)
    fixture = runpy.run_path(str(root / "tests/v06/flow/run.py"))
    lines = out.read_text("utf8").splitlines()
    expected = [["ok", x] for x in fixture["ACCEPT"]] + [["reject", x] for x in fixture["REJECT"]]
    require(lines[-1:] == ["PASS"] and sorted(row.split()[:2] for row in lines[:-1]) == sorted(expected),
            "flow evidence missing")
    rc, _, err = a.call("flow/capture", [sys.executable, "-I", "-B", Path(__file__).resolve(),
                         root, "capture", a.exe("native"), a.work / "probe-flow"], root)
    require(rc == 0, err.read_text("utf8", errors="replace")[-900:])
    return len(expected)


def child(root, mode, lite, native):
    sys.path.insert(0, str(root / "tools"))
    if mode.name == "capture":
        runpy.run_path(str(root / "tests/v06/flow/run.py"))["check_capture"](lite, native)
        return
    import v06_abi as abi
    abi.WORK.mkdir(parents=True)
    types, callback = abi.plans(mode)
    summary = abi.roundtrip(types, callback)
    summary["runs"] = abi.behavior(lite, native)
    import json
    print(json.dumps(summary))


if __name__ == "__main__":
    child(*map(Path, sys.argv[1:]))
