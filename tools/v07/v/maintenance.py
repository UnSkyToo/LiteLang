"""External tests only. Apply edits solely in newly created private projects."""
import os
import shutil

from evidence import require, save
from suites import adapt, script
import v06_oracle as oracle


def request(a, folder, label, args, exit_code=0):
    rc, out, err = a.call("edits/" + label, [a.exe("lite"), *args, "--json"], folder)
    require(rc in exit_code if isinstance(exit_code, tuple) else rc == exit_code, f"{label}: exit {rc}")
    require(not err.stat().st_size, f"{label}: stderr")
    return oracle.parse(out.read_bytes())


def execute(a, folder, label, expected, entry="main.lite"):
    obj = request(a, folder, label + "-build", ["build", entry, "--profile", "release", "--no-cache",
                  "--no-gc", "--debug", "none", "--linker", "lld", "--json-version", "2"])
    require(obj["ok"] and obj["publication"] == "published", "missing publication")
    exe = oracle.inside(folder, obj["output"])
    require(exe == oracle.inside(folder, obj["artifacts"]["exe"]), "wrong program")
    if a.args.mode == "edits" and a.pin(a.exe("lite")) == a.release["compiler_sha256"]:
        require(obj["backend"] == "seed", "unexpected old executor")
        a.pin(exe)
        a.log["historical_comparison_only"] = True
    else:
        require(obj["backend"] == "selfhost", "wrong candidate backend")
        a.pin(exe, obj["sha256"]["exe"])
    rc, out, err = a.call("edits/" + label + "-run", [exe], folder, timeout=10)
    require(rc == expected and not out.stat().st_size and not err.stat().st_size, f"{label}: exit {rc}")


def rename(a):
    root = a.work / "rename"
    root.mkdir()
    data = (a.suite / "examples/batch.lite").read_bytes()
    path = root / "batch.lite"
    path.write_bytes(data)
    args = ["rename", path.name, "--offset", "518", "--to", "minimum"]
    want = [(518, 523, "minimum"), (623, 628, "minimum"), (642, 647, "minimum")]
    require(len(data) == 674 and data.count(b"limit") == 3, "batch fixture drift")
    plan = request(a, root, "preview", args)
    file, = plan["changeset"]["files"]
    actual = [(e["start"], e["end"], e["replacement"]) for e in file["edits"]]
    require(plan["version"] == 1 and plan["plan_id"] and not plan["applied"] and plan["coverage"]["complete"]
            and not plan["page"]["truncated"] and file["file"] == path.name and actual == want
            and path.read_bytes() == data, "preview changed inputs or missed edits")
    save(root / "changes.json", plan["changeset"])
    impact = request(a, root, "impact", ["impact", path.name, "--patch", "changes.json"])
    require(path.read_bytes() == data and impact["behavior_verified"] is False
            and impact["before_ok"] is True and impact["after_ok"] is True
            and impact["affected_targets"] == ["batch.lite"], "impact did not validate both snapshots")
    altered = data.replace(b"x >= limit", b"x >  limit")
    before = path.stat()
    path.write_bytes(altered)
    os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
    stale = request(a, root, "stale", [*args, "--apply", "--plan-id", plan["plan_id"]], 2)
    require(stale.get("applied") is not True and path.read_bytes() == altered, "used stale plan")
    def envelope():
        errors = stale.get("diagnostics", [])
        require(stale.get("ok") is False and stale.get("version") == 1
                and len(errors) == 1 and errors[0].get("code") == "E9001"
                and errors[0].get("severity") == "error" and errors[0].get("message")
                and errors[0].get("related") == [] and errors[0].get("suggestions") == [],
                f"stale plan rejected but missing v1 E9001 diagnostics: {stale}")
    a.step("stale-v1", envelope)
    execute(a, root, "strict", 22, path.name)
    path.write_bytes(data)
    fresh = request(a, root, "new-plan", args)
    require(not fresh["applied"] and path.read_bytes() == data, "preview modified source")
    applied = request(a, root, "apply", [*args, "--apply", "--plan-id", fresh["plan_id"]])
    require(applied["applied"] is True and path.read_bytes() == data.replace(b"limit", b"minimum"),
            "wrong on-disk edits")
    execute(a, root, "renamed", 42, path.name)
    return actual


def fix(a):
    root = a.work / "fix"
    root.mkdir()
    base = {"main.lite": b"import helper;\nint Main() {\n    let a = 20\n    return helper.Sum(a, 22);\n}\n",
            "helper.lite": b"pub int Sum(int a, int b) {\n    return a + b\n}\n"}
    fixed = {k: v.replace(b"20\n", b"20;\n").replace(b"+ b\n", b"+ b;\n") for k, v in base.items()}
    for key, data in base.items():
        (root / key).write_bytes(data)
    args = ["fix", "main.lite", "--no-gc"]
    preview = request(a, root, "fix-plan", args, (0, 1))
    require(not preview["applied"] and all((root / k).read_bytes() == v for k, v in base.items()),
            "fix preview changed source")
    result = request(a, root, "fix-apply", [*args, "--apply"])
    require(result["applied"] is True and all((root / k).read_bytes() == v for k, v in fixed.items()),
            "multi-file fix changed other bytes")
    execute(a, root, "fixed", 42)
    return list(fixed)


def edits(a):
    a.step("rename", lambda: rename(a))
    a.step("fix", lambda: fix(a))


def replay(a):
    import v06_accept as historic
    sessions = historic.sessions()
    save(a.work / "old-sessions.json", sessions)
    answers = historic.ANSWERS
    ref = a.args.reference / "lite.exe"
    require(a.pin(ref) != a.pin(a.exe("native")), "duplicate maintenance reference")
    # Task 7's before/after text names Rust SSA values. Keep that compiler
    # isolated. Candidate-side IR injection has its own portable witness.
    args = ["tools/v06_lab_cases.py", "judge", answers, "--lite", ref, "--native", a.exe("native"),
            "--out", a.work / "conditions"]
    a.step("old-1-7", lambda: str(script(a, "old-1-7", args)))
    # Rebuild the original compiler source with candidate lite. These saved edits
    # are byte-specific to that tree. Never transplant them into a changed file.
    lab = a.suite / "tools/maintenance_mir.py"
    shutil.copyfile(a.suite / "tools/v06_lab_mir.py", lab)
    adapt(lab, 'backend = "seed" if compiler == SEED else "selfhost"', 'backend = "selfhost"')
    flags = ["--work", a.suite / "target/v06/labmir/trial", "--source", a.suite / "selfhost",
             "--seed", a.exe("lite"), "--toolchain", a.args.toolchain]
    for n in (2, 3, 4, 5):
        name = f"old-{n}-fault"
        if a.step(name, lambda: str(script(a, name, [lab, "initial", n, *flags]))):
            for arm in ("plain", "why"):
                name = f"old-{n}-{arm}"
                args = [lab, "judge", n, arm, *flags, "--answers", answers]
                a.step(name, lambda: str(script(a, name, args)))
    # Only these two historical inputs edit Rust. They confer no evidence of
    # cache or publication correctness on the candidate's own build path.
    for action in ("refault", "replay"):
        label = "rust-" + action
        argv = ["tools/v06_lab_rust.py", action, "--toolchain", a.args.toolchain]
        if action == "replay":
            argv += ["--answers", answers]
        a.step(label, lambda: str(script(a, label, argv, env=a.reference_env())))
