"""Fixed old clients and independently derived observable facts."""
import json
import os
import shutil

from run import V2, TARGETS, digest, load, need, same
from history import history

BAD = "// 中🌱 ABC\r\nint Main() { return true; }\r\n".encode()
FIX = b"int Main() { return 42 }\r\n"
MAIN = "main.lite"
PROJECT = "--project selfhost/lite.toml"
ALL = PROJECT + " --all-targets"
RENAME = "rename main.lite --offset 518 --to minimum --json"
WHY = "type main.lite --span 596..648 --why"
BORROW = "ownership main.lite --offset 615"
DEF = "definition main.lite --offset 603"


def site(a, b, name=MAIN):
    return dict(file=name, start=a, end=b)


def check_client(d, version, kind):
    same(version, d["version"], "wire version")
    if version == 1:
        need("result" not in d, "v1 response hidden inside v2")
        if kind not in ("check", "api", "fix", "build"):
            need("ok" not in d, "v1 navigation envelope changed")
        return d
    same(kind, d["command"])
    need({"selection", "resolution", "page", "diagnostics", "ok"} <= d.keys(), "incomplete v2")
    if kind != "explain":
        need(d["snapshot"] and d["targets"] and d["coverage"]["complete"], "incomplete good input")
    return d["result"]


def semantic(cmd, body):
    kind = cmd.split()[0]
    if kind == "check":
        same(False, body["requires_gc"])
        same([], body["io"])
    elif kind == "api":
        same(["Main"], [f["name"] for f in body["functions"]])
        same(site(460, 464), body["functions"][0]["definition"])
    elif kind in ("definition", "resolve", "context"):
        same(site(10, 14) if "extend" in cmd else site(219, 227), body["symbol"]["definition"])
        if kind == "definition":
            same("call", body["use"]["role"])
        if kind == "context":
            same(cmd.split("--intent ")[1].split()[0], body["intent"])
    elif kind == "references" or kind == "impact":
        same([623, 642], [s["start"] for s in body["references"]])
        if kind == "impact":
            same([MAIN], body["affected_targets"])
    elif kind == "symbols":
        same([site(518, 523)], [x["definition"] for x in body["symbols"]])
    elif kind == "deps":
        same([("main", [MAIN], [])], [(m["module"], m["files"], m["imports"]) for m in body["modules"]])
    elif kind == "implementations":
        same(["Sink<int>"], [m["interface"] for m in body["implementations"]])
        same([site(120, 126)], [m["definition"] for m in body["instances"]])
    elif kind == "rename":
        same(False, body["applied"])
        need(body["plan_id"] and not body["apply_blocked"], "complete local plan expected")
        same([(518, 523, "minimum"), (623, 628, "minimum"), (642, 647, "minimum")],
             [(e["start"], e["end"], e["replacement"]) for e in body["changeset"]["files"][0]["edits"]])
    elif kind == "fix":
        same(False, body["applied"])
        same([], body["groups"])
    elif kind == "type":
        call = body["call"]
        same(["int"], call["owner_type_arguments"])
        same(["Total"], call["method_type_arguments"])
        same(site(596, 648), call["site"])
        same([site(120, 126)], [d["implementation"]["definition"] for d in body["dispatches"]])
        same(["read"], [d["mode"] for d in body["captures"] if d["name"] == "limit"])
    elif kind == "ownership":
        actions = [x for x in body["accesses"] if x["path"] == "total" and x["site"] == site(615, 620)]
        same(["borrow_mut", "release"], [x["action"] for x in actions if x["action"] != "read"])
        same(site(596, 648), actions[-1]["related"])
    elif kind == "explain":
        same("write_permission", body["reason"])


def single(r, cmd, v, explicit):
    r.write(MAIN, r.batch)
    d = r.call(cmd + " --json" + (V2 if explicit else ""), compare=True)
    semantic(cmd, check_client(d, v, cmd.split()[0]))


def text_clients(r):
    r.write(MAIN, r.batch)
    old = "0.7.0" if r.new else "0.6.0"
    for cmd, tokens in [("--version", ["lite " + old]), ("--help", ["check", "build", "rename", "verify"]),
                        ("check main.lite", ["main.lite", "OK"]),
                        (DEF, ["ReportTo", "[219,227)"])]:
        p = r.call(cmd, text=True)
        same(b"", p.stderr)
        for token in tokens:
            need(token in p.stdout.decode(), f"{cmd}: missing {token}")
    r.write(MAIN, BAD)
    p = r.call("check main.lite", 1, text=True)
    same(b"", p.stdout)
    need("main.lite:2:21" in p.stderr.decode() and b"E0104" in p.stderr, "wrong text diagnostic")


def diagnostic(r, kind, v):
    r.write(MAIN, BAD)
    d = r.call(f"{kind} main.lite --json" + (V2 if v == 2 else ""), 1, compare=True)
    same(v, d["version"])
    a = BAD.index(b"true")
    same([("E0104", site(a, a + 4), "bool", "int")],
         [(x["code"], x["primary"], x["actual_type"], x["expected_type"]) for x in d["diagnostics"]])
    if v == 2:
        same(False, d["coverage"]["complete"])
        ref = d["diagnostics"][0]["diagnostic_ref"]
        need(ref, "missing reference")
        if kind == "check":
            for cmd in ("explain main.lite", "context main.lite --intent fix"):
                reply = r.call(f"{cmd} --diagnostic {ref} --json", 1)
                same(2, reply["version"])
                same(ref, reply["result"]["diagnostic"]["diagnostic_ref"])
            for opt in (" --no-gc", ""):
                if not opt:
                    r.write(MAIN, BAD.replace(b"ABC", b"XYZ"))
                err = r.call(f"explain main.lite --diagnostic {ref} --json" + opt, 2)
                same("stale_reference", err["diagnostics"][0]["reason"])


def sums(r, mode):
    source = ("import math;\nimport other;\nint Main() {\n    let x = math.Sum(10, 12);\n"
              "    return math.Sum(x, other.Sum(8, 12));\n}\n")
    func = "pub int Sum(int a, int b) { return a + b; }\n"
    r.write(MAIN, source)
    r.write("math.lite", func.replace("pub ", "    ") if mode == "private" else func)
    if mode != "missing":
        r.write("other.lite", func)
    if mode == "private":
        j = r.call("resolve main.lite --offset 57 --json", 1, compare=True)
        same("inaccessible", j["resolution"])
        same([("E0604", 57), ("E0604", 86)], [(d["code"], d["primary"]["start"]) for d in j["diagnostics"]])
    else:
        for at, mod, hits in [(57, "math", [57, 86]), (99, "other", [99])]:
            if at == 99 and mode == "missing":
                continue
            for v in ("", V2):
                j = r.call(f"references main.lite --offset {at} --json" + v, int(mode == "missing"), compare=True)
                same(mode != "missing", j["coverage"]["complete"])
                b = j.get("result", j)
                same(site(8, 11, mod + ".lite"), b["symbol"]["definition"])
                same([(x, "call") for x in hits], [(s["start"], s["role"]) for s in b["references"]])


def execute(r, args="", expected=42, *, current=False):
    def produced(name):
        raw = r.work / name
        resolved = (r.work / name.removeprefix("\\\\?\\")).resolve(strict=True)
        need(resolved.is_relative_to(r.work) and resolved.samefile(raw), "unexpected artifact path")
        return resolved

    report = r.call("build main.lite --no-gc --json" + args, build=True)
    row = report.get("result", report)
    if not current:
        check_client(report, 2 if V2 in args else 1, "build")
        same("main.exe", row["output"])
        same(False, row["requires_gc"])
        need(any(i["declaration"] == "Batch.ReportTo" and i["called"] and
                 i["function_type_arguments"] == ["Total"] and i["owner_type_arguments"] == ["int"]
                 for i in row["instances"]), "missing concrete call")
    else:
        same(2, report["version"])
        same("selfhost" if r.new or "selfhost" in args else "seed", report["backend"])
        same("published", report["publication"])
        for key in ("exe", "ir", "object"):
            artifact = produced(report["artifacts"][key])
            need(artifact.stat().st_size, f"empty {key}")
            if key in report.get("sha256", {}):
                same(report["sha256"][key], digest(artifact))
    output = produced(row["output"])
    need(output.suffix == ".exe", "not an executable")
    if current:
        same(produced(report["artifacts"]["exe"]), output)
    rel = output.relative_to(r.work).as_posix()
    cmd = r.log["commands"][-1]
    need(rel not in cmd["before"], "previous output reused")
    same(cmd["after"][rel], digest(output))
    p = r.call("", expected, exe=output)
    same(b"", p.stdout)
    same(b"", p.stderr)


def local(r):
    r.write(MAIN, r.batch)
    plan = r.call(RENAME)
    semantic(RENAME, plan)
    token = plan["plan_id"]
    r.call(RENAME + " --no-gc --apply --plan-id " + token, 2)
    r.call(RENAME + V2 + " --apply --plan-id " + token, 2)
    path = r.work / MAIN
    stamp = path.stat()
    r.write(MAIN, r.batch.replace(b">=", b" >"))
    os.utime(path, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
    same(stamp.st_mtime_ns, path.stat().st_mtime_ns)
    r.call(RENAME + " --apply --plan-id " + token, 2)
    r.write(MAIN, r.batch)
    fresh = r.call(RENAME)["plan_id"]
    changed = r.batch.replace(b"limit", b"minimum")
    same(True, r.call(RENAME + " --apply --plan-id " + fresh, writes={MAIN: changed})["applied"])
    execute(r)


def patch(r, v):
    r.write(MAIN, r.batch)
    base = r.call("check main.lite --json" + V2)
    edit = dict(start=r.batch.index(b">="), end=r.batch.index(b">=") + 2, replacement=">", group="boundary")
    file = dict(file=MAIN, original_fingerprint="sha256:" + digest(r.work / MAIN), edits=[edit])
    r.write("patch.json", json.dumps(dict(version=1, base_snapshot=base["snapshot"], files=[file])))
    cmd = "impact main.lite --patch patch.json --json" + (V2 if v == 2 else "")
    result = check_client(r.call(cmd), v, "impact")
    same((True, True, "not_run", False), tuple(result[k] for k in
         ("before_ok", "after_ok", "execution", "behavior_verified")))
    r.call(cmd + " --apply", 2)
    r.write(MAIN, r.batch.replace(b">=", b">"))
    r.call(cmd, 2)
    execute(r, expected=22)


def public(r):
    project = "--project lite.toml --all-targets"
    r.write("lite.toml", '[project]\nname = "pair"\nsource = "src"\n[targets]\na = "a"\nb = "b"\n')
    files = {"src/lib/op.lite": b"pub int Next(int x) { return x + 1; }\n",
             "src/a/main.lite": b"import lib as math;\nint Main() { return math.Next(41); }\n",
             "src/b/main.lite": b"import lib;\nint Main() { return lib.Next(41); }\n"}
    for path, data in files.items():
        r.write(path, data)
    r.write("src/unused/op.lite", files["src/lib/op.lite"])
    cmd = f"rename {project} --symbol lib.Next --to Advance --json"
    plan = r.call(cmd, compare=True)
    same(["a", "b"], plan["affected_targets"])
    same("unverified", plan["external_callers"])
    need("--allow-public" in str(plan["apply_blocked"]), "no public warning")
    args = cmd + " --apply --plan-id " + plan["plan_id"]
    r.call(args, 1)
    r.call(args + " --allow-public --no-gc", 2)
    out = r.call(args + " --allow-public", writes={p: b.replace(b"Next", b"Advance") for p, b in files.items()})
    same(True, out["applied"])
    checked = r.call("check " + project + " --json" + V2)
    same(["a", "b"], checked["targets"])
    same(True, checked["coverage"]["complete"])


def fix(r, v):
    r.write(MAIN, FIX)
    cmd = "fix main.lite --json" + (V2 if v == 2 else "")
    preview = r.call(cmd, 1, compare=True)
    same(False, preview.get("result", preview)["applied"])
    d = r.call(cmd + " --apply", writes={MAIN: FIX.replace(b"42", b"42;")})
    same(True, d.get("result", d)["applied"])
    same(True, r.call("check main.lite --json")["ok"])


def refuse(r, option):
    r.write(MAIN, r.batch.replace(*option[:2]))
    for cmd in ("check", "fix --apply"):
        d = r.call(cmd + " main.lite --json" + V2, 1)
        need(option[2] in [x["code"] for x in d["diagnostics"]], option[2])
        if cmd.startswith("fix"):
            same(False, d["result"]["applied"])


def project(r, name, kind, target, v):
    shutil.copytree(r.root / name, r.work, dirs_exist_ok=True)
    targets = sorted(TARGETS + (["lite"] if name == "six" else [])) if target == "all" else [target]
    select = ALL if target == "all" else PROJECT + " --target " + target
    cmd = f"{kind} {select} --no-gc --json" + (V2 if v == 2 else "")
    d = r.call(cmd, compare=name == "five")
    b = check_client(d, v, kind)
    same(targets, [x["target"] for x in b["targets"]])
    for row in b["targets"]:
        same(True, row["ok"])
        same("cmd." + row["target"], row["module"])
        same(False, row["requires_gc"])
    if v == 2:
        same(targets, d["targets"])
        same(targets, d["coverage"]["targets"])
        same(False, d["page"]["truncated"])
        seen = set()
        for item in d["inputs"]:
            path = item["file"]
            need(path not in seen and set(item["targets"]) <= set(targets) and item["targets"], path)
            seen.add(path)
            if not item["embedded"]:
                same("sha256:" + r.log[name][path], item["fingerprint"], path)
        for t in targets:
            need(f"src/cmd/{t}/main.lite" in seen, "missing entry " + t)
        if target == "all" and name == "five":
            same(135, len(seen))
    if kind == "api":
        need(set("cmd."+t for t in targets) <= {m["module"] for m in b["modules"]}, "missing API module")


def broken_project(r, name):
    shutil.copytree(r.root / name, r.work, dirs_exist_ok=True)
    target = "lite" if name == "six" else "native"
    file = f"src/cmd/{target}/vo.lite"
    r.write("selfhost/" + file, "int VoWrong() { return true; }\n")
    for selection, rc in [(PROJECT+" --target lexer", 0), (PROJECT+" --target "+target, 1), (ALL, 1)]:
        d = r.call(f"check {selection} --json --no-gc" + V2, rc)
        same(not rc, d["coverage"]["complete"])
        if rc:
            same([("E0104", site(23, 27, file), [target])],
                 [(e["code"], e["primary"], e["targets"]) for e in d["diagnostics"]])


def merged(r, name):
    # The union of fresh per-target CLI answers must retain every owner and input.
    def read(t):
        return load(r.root / f"{name}-check-{t}-2/001.stdout")
    group = read("all")
    owners = {}
    rows = []
    for target in group["targets"]:
        one = read(target)
        rows.extend(one["result"]["targets"])
        for f in one["inputs"]:
            same([target], f["targets"])
            key = (f["file"], f["bytes"], f["fingerprint"], f["embedded"])
            owners.setdefault(key, []).append(target)
    same(rows, group["result"]["targets"], "per-target effects")
    same(owners, {(f["file"], f["bytes"], f["fingerprint"], f["embedded"]): f["targets"]
                  for f in group["inputs"]}, "project input union")
    shutil.copytree(r.root / name, r.work, dirs_exist_ok=True)
    d = r.call(f"deps {ALL} --json", compare=name == "five")
    same(group["targets"], d["coverage"]["targets"])
    same(False, d["page"]["truncated"])
    scanner, = [m for m in d["modules"] if m["module"] == "syntax.scanner"]
    same(group["targets"], scanner["targets"])
    if name == "five":
        same(24, len(d["modules"]))
        same(146, sum(len(m["imports"]) for m in d["modules"]))


def construct(r):
    r.write(MAIN, "import api; int Main() { let a = api.Token(1); return 0; }")
    r.write("api.lite", "pub type Token { int Value; }")
    for version in ("", V2):
        d = r.call("resolve main.lite --offset 37 --json" + version, 1, compare=True)
        same("construct", d.get("result", d)["use"]["role"])
        same("inaccessible", d["resolution"])
        same("E0604", d["diagnostics"][0]["code"])
        same(site(37, 42), d["diagnostics"][0]["primary"])


def rebind(r):
    text = "import first as data;\nint Main() { return data.Read(); }\n"
    r.write(MAIN, text)
    for name, value in (("first", 42), ("other", 41)):
        r.write(name+".lite", f"pub int Read() {{ return {value}; }}\n")
    cmd = "definition main.lite --offset 47 --json"
    base = r.call(cmd, compare=True)
    same(site(8, 12, "first.lite"), base["symbol"]["definition"])
    edit = dict(start=7, end=12, replacement="other", group="alias")
    file = dict(file=MAIN, original_fingerprint="sha256:" + digest(r.work / MAIN), edits=[edit])
    r.write("change.json", json.dumps(dict(version=1, base_snapshot=base["snapshot"], files=[file])))
    d = r.call("impact main.lite --patch change.json --json")
    same(False, d["behavior_verified"])
    same("not_run", d["execution"])
    row, = [row for row in d["bindings"] if (row.get("before") or {}).get("site") == site(47, 51)]
    for key, name in (("before", "first"), ("after", "other")):
        same(dict(site(8, 12, name+".lite"), kind="function", qualified=name+".Read"),
             row[key]["definition"], legacy=True)
        same(site(47, 51), row[key]["site"])
        same("call", row[key]["role"])
    same(base, r.call(cmd))
    for mod, rc in (("first", 42), ("other", 41)):
        # Fresh roots preserve both generations, including legacy .lite/main/instances.json.
        r.work = r.folder / mod
        r.work.mkdir()
        for name in ("first.lite", "other.lite"):
            shutil.copyfile(r.folder / "work" / name, r.work / name)
        r.write(MAIN, text.replace("first", mod))
        same(site(8, 12, mod+".lite"), r.call(cmd)["symbol"]["definition"])
        d = r.call("build main.lite --json", build=True)
        same("main.exe", d["output"])
        same(["Main", mod+".Read"], [i["declaration"] for i in d["instances"] if i["called"]])
        exe = (r.work / "main.exe").resolve(strict=True)
        need(exe.is_relative_to(r.work), "unexpected output path")
        proc = r.call("", rc, exe=exe)
        same((b"", b""), (proc.stdout, proc.stderr))


def suite(r):
    from driver import driver
    r.case("legacy", history)
    r.case("text", text_clients)
    for i, cmd in enumerate(("check main.lite --no-gc", "api main.lite", DEF, "references main.lite --offset 518",
                             "symbols main.lite --name limit", "deps main.lite", "implementations main.lite --offset 10",
                             "resolve main.lite --offset 603", "context main.lite --offset 603 --intent inspect",
                             "context main.lite --offset 603 --intent change-signature --level expanded",
                             "context main.lite --offset 603 --intent rename --level summary",
                             "context main.lite --offset 10 --intent extend", "impact main.lite --offset 518",
                             RENAME.removesuffix(" --json"), "fix main.lite", WHY, BORROW, "explain E0201")):
        for explicit in (False, True):
            v = 2 if explicit or cmd.split()[0] in ("type", "ownership", "explain") else 1
            r.case(f"{cmd.split()[0]}-{i}-{'v2' if explicit else 'default'}", lambda r: single(r, cmd, v, explicit))
    for v in (1, 2):
        for kind in ("check", "api"):
            r.case(f"bad-{kind}-{v}", lambda r: diagnostic(r, kind, v))
        r.case(f"patch-{v}", lambda r: patch(r, v))
        r.case(f"fix-{v}", lambda r: fix(r, v))
    for mode in ("ok", "missing", "private"):
        r.case("sums-" + mode, lambda r: sums(r, mode))
    for opt in ((b"var total", b"let total", "E0201"), (b"[limit] ", b"", "E1702")):
        r.case(opt[2], lambda r: refuse(r, opt))
    for i, cmd in enumerate(("check main.lite --unknown", "check main.lite --json-version 3",
                             "check main.lite --json-version 2 --json-version 2", WHY + " --json-version 1",
                             DEF + " --symbol main.Main", DEF + " --offset 603", BORROW + " --apply",
                             "check main.lite --project lite.toml --all-targets")):
        def invalid(r):
            r.write(MAIN, r.batch)
            r.call(cmd + " --json", 2)
        r.case(f"invalid-{i}", invalid)
    r.case("local", local)
    r.case("public", public)
    r.case("construct", construct)
    r.case("rebind", rebind)
    for flag in ("--no-gc", "--json"):
        def duplicate(r):
            r.write(MAIN, r.batch)
            cmd = f"check main.lite {flag} {flag}"
            reply = r.call(cmd + ("" if flag == "--json" else " --json"), 2 if r.new else 0)
            if not r.new:
                semantic(cmd, check_client(reply, 1, "check"))
        r.case("duplicate-"+flag[2:], duplicate)
    for name in (["five", "six"] if r.new else ["five"]):
        for target in [*TARGETS, *(["lite"] if name == "six" else []), "all"]:
            for kind in ("check", "api"):
                for v in (1, 2):
                    r.case(f"{name}-{kind}-{target}-{v}", lambda r: project(r, name, kind, target, v))
        r.case(name+"-broken", lambda r: broken_project(r, name))
        r.case(name+"-merged", lambda r: merged(r, name))
    driver(r, execute)
    if r.new:
        from batch import batch
        batch(r, semantic)
