"""Executable clients for build, MIR, toolchain locks and old verification dispatch."""
from pathlib import Path
import shutil

from run import TARGETS, V2, digest, load, need, same

MIR = "mir main.lite --offset 615 --why --json"
SHOW = "toolchain show --linker lld --json"
LOCK = "toolchain lock --linker lld --json"
BUILD = " --linker lld --no-cache"
PROJECT = "--project selfhost/lite.toml"


def mir(r, suffix):
    r.write("main.lite", r.batch)
    full = r.call(MIR + suffix + " --max-bytes 65536", compare=True)
    same(2, full["version"])
    same(True, full["read_only"])
    same(False, full["page"]["truncated"])
    op = full["result"][0]["operation"]
    same("Invoke", op["op"])
    same("ReportTo", op["callee"]["name"])
    same(["read", "mut", "read"], [a["mode"] for a in op["args"]])
    same(dict(file="main.lite", start=596, end=648), op["source"])
    rows = []
    cursor = ""
    seen = set()
    while True:
        d = r.call(MIR + suffix + " --max-bytes 4096" + cursor)
        p = d["page"]
        same(full["snapshot"], d["snapshot"])
        same(full["coverage"], d["coverage"])
        same(len(rows), p["start"])
        same(len(full["result"]), p["total"])
        same(len(d["result"]), p["returned"])
        rows.extend(d["result"])
        need(p["returned"] and len(rows) <= p["total"], "non-progressing page")
        if not p["truncated"]:
            break
        cursor = " --cursor " + p["next_cursor"]
        need(cursor not in seen, "cursor loop")
        seen.add(cursor)
    same(full["result"], rows)
    need(seen, "no pagination")
    r.write("main.lite", r.batch.replace(b">=", b" >"))
    r.call(MIR + suffix + " --max-bytes 4096" + cursor, 2)


def mir_bad(r):
    r.write("main.lite", "int Main() { return true; }\n")
    d = r.call("mir main.lite --offset 20 --why --json", 1, compare=True)
    same("blocked", d["coverage"]["mir"])
    same("E0104", d["diagnostics"][0]["code"])
    same("no_implicit_conversion", d["result"][0]["conversion"])


def chain(r, execute):
    r.write("main.lite", r.batch)
    d = r.call(SHOW + " --max-bytes 65536")
    same((2, "windows-x64", "lite-win64-6", "lld", "x86_64-pc-windows-msvc"),
         tuple(d[k] for k in ("version", "platform", "abi", "linker", "target")))
    for k, name in (("native", "native.exe"), ("lite" if r.new else "seed", "lite.exe"),
                    ("llc", "toolchain/bin/llc.exe"), ("opt", "toolchain/bin/opt.exe"),
                    ("link", "toolchain/bin/lld-link.exe")):
        item = d["files"][k]
        file = r.tools / name[10:] if name.startswith("toolchain/") else r.bin / name
        same(digest(file), item["sha256"], k)
        need(Path(item["path"]).samefile(file) and item["source"], k)
    lock = r.work / "lite.toolchain.lock"
    if r.new:
        old = r.old / "chain/work/lite.toolchain.lock"
        same(r.old_log["lock"], digest(old))
        shutil.copyfile(old, lock)
        diff = r.call(SHOW)
        same("1", diff["migration"]["from"])
        need("format" in str(diff["migration"]["changed"]), "silent format migration")
        r.call("build main.lite --locked --linker lld --json", 2)
        r.call(LOCK, 2)
        backup = {f"{lock.name}.{digest(old)}.bak": old.read_bytes()}
        result = r.call(LOCK + " --upgrade", writes=backup)
    else:
        result = r.call(LOCK)
    same("locked", result["status"])
    same(d["sha256"], result["sha256"])
    same(d["sha256"], digest(lock))
    values = lock.read_text(encoding="utf-8").splitlines()
    need(all(":/" not in line and "\\" not in line for line in values), "absolute path in lock")
    fields = dict(line.split("=", 1) for line in values)
    same(len(values), len(fields))
    same("2" if r.new else "1", fields["format"])
    same(digest(r.lite), fields["lite" if r.new else "seed"])
    same(digest(r.bin / "native.exe"), fields["native"])
    r.log["lock"] = digest(lock)
    execute(r, BUILD + " --locked", current=True)


def build(r, execute, options):
    r.write("main.lite", r.batch)
    if r.new and "seed" in options:
        result = r.call("build main.lite --no-gc --json" + options, 2)
        text = str(result["diagnostics"]).lower()
        need("seed" in text and any(t in text for t in ("0.6", "reference", "迁移", "参考")), "missing seed migration")
    else:
        execute(r, options, current=bool(options and options != V2))


def plan(r, project):
    shutil.copytree(r.root / project, r.work, dirs_exist_ok=True)
    cmd = f"build {PROJECT} --all-targets --jobs 2 --profile dev --plan --why --linker lld --json"
    d = r.call(cmd)
    same(2, d["version"])
    same(2, d["jobs"])
    same("planned", d["status"])
    same("not_published", d["publication"])
    expected = sorted(TARGETS + (["lite"] if project == "six" else []))
    same(expected, [t["target"] for t in d["outputs"]])
    for t in d["outputs"]:
        path = f"src/cmd/{t['target']}/main.lite"
        same("cmd." + t["target"], t["module"])
        need(path in t["inputs"], "plan lacks " + path)
    r.call(cmd.replace("--jobs 2", "--jobs 0"), 2)


def verification(r, mode):
    cmd = "verify " + mode + " --json"
    if mode.startswith("--mir"):
        d = r.call(cmd, compare=True)
        same((2, "selfhost", True, "passed"), tuple(d[k] for k in ("version", "backend", "ok", "status")))
        return
    stage = mode.startswith(("--repro", "--bootstrap"))
    if stage:
        shutil.copytree(r.root / ("six" if r.new else "five"), r.work, dirs_exist_ok=True)
        # Keep locked calls independent of the user's project. Supply a fresh test lock.
        if r.new:
            r.call(LOCK + " " + PROJECT, build=True)
    if r.new and stage:
        d = r.call(cmd, build=True)
        same(True, d["ok"])
        same(2, d["version"])
        need(d.get("status") == "passed" and d.get("evidence"), "missing build evidence")
        same(False, d["full_bootstrap"])
        same(False, d["independent_audit"])
        same(sorted(TARGETS + ["lite"]) if "--repro" in mode else ["lexer"], sorted(d["verified_targets"]))
        need(d["comparisons"] and d["complete"] and not d["first_difference"], "incomplete comparison")
        report = (r.work / d["report"]).resolve(strict=True)
        need(report.is_relative_to(r.root / "tmp"), "unexpected verification report path")
        same(d, load(report))
    else:
        d = r.call(cmd, 2)
        message = str(d["diagnostics"]).lower()
        if r.new:
            need(any(s in message for s in ("reference", "参考", "审计", "验证工具", "test", "python")),
                 "missing external verification migration")
        else:
            tool = "bootstrap" if "--bootstrap" in mode else "repro" if "--repro" in mode else "diff"
            need(f"v06_{tool}.py" in message, "wrong missing tool")


def driver(r, execute):
    for suffix in ("", V2):
        r.case("mir" + ("-v2" if suffix else ""), lambda r: mir(r, suffix))
    r.case("mir-blocked", mir_bad)
    r.case("chain", lambda r: chain(r, execute))
    for key, cmd in (("legacy", ""), ("v2", V2), ("default", BUILD), ("seed", BUILD+" --backend seed"),
                     ("selfhost", BUILD+" --backend selfhost")):
        r.case("build-"+key, lambda r: build(r, execute, cmd))
    for name in (["five", "six"] if r.new else ["five"]):
        r.case("plan-"+name, lambda r: plan(r, name))
    for i, mode in enumerate(("--mir", "--mir"+V2, "--diff --case boundary", "--random --seed 60000",
                              "--replay cases/failure-001", "--reduce cases/failure-001",
                              f"--repro {PROJECT} --all-targets --locked",
                              f"--bootstrap --stage lexer {PROJECT} --locked")):
        r.case(f"verify-{i}", lambda r: verification(r, mode))
    for i, cmd in enumerate((SHOW+" --json-version 1", "verify --mir --diff --json",
                             "build main.lite --backend invalid --json", "mir main.lite --offset 615 --json")):
        def reject(r):
            r.write("main.lite", r.batch)
            r.call(cmd, 2)
        r.case(f"driver-invalid-{i}", reject)
