"""Build the second, independently scored client copy. Never update the old tree."""
from difflib import unified_diff
import json
import re
from pathlib import Path
import shutil
from zipfile import ZipFile

from evidence import ALL, digest, load, platform, require, save
from ledger import GROUPS, inventory, read_raw, records
from probes import replace

HERE = Path(__file__).parent


def between(s, start, end, body):
    require(s.count(start) == 1, f"ambiguous start {start}")
    i = s.index(start)
    j = s.index(end, i + len(start))
    return s[:i] + body + s[j:]


def archive_source(s, group):
    if group in ("v02", "v04_language", "v04_project"):
        s, count = re.subn(r'(?m)^(fn a\d+_\w+\(\) \{)$', r'\1\n    let _verify_all = v07::Finish;', s)
        require(count > 0, f"missing deferred check guard {group}")
    if group.startswith("v04"):
        # Deliberately keep the original public protocol comparison. Even on
        # mismatch, run the program and any relink/probe tests before failure.
        assertion = 'assert_eq!(instances, report["instances"]);'
        s = replace(s, assertion, 'v07::retain_result(|| { ' + assertion + ' });')
    s = replace(s, 'assert_eq!(ir.contains("%Root"), gc);', 'v07::roots(&ir, gc);') if group == "v02" else s
    if group == "v02":
        s = between(s, "            assert_eq!(dir.join(obj)", "        }\n        assert_eq!(map.contains",
                    "            v07::member(&dir, obj, probe, expected, expected);\n")
        s = replace(s, 'sig.contains(&format!("@F.{name}("))',
                    'sig.contains(&v07::symbol(&case.artifacts(), &ir, name))')
        assertion = 'assert!(!body.contains(call), "{name}: {body}");'
        s = replace(s, assertion, 'v07::retain_result(|| { ' + assertion + ' });')
        s = replace(s, 'assert!(!ir.contains("Allocate("));',
                    'assert!(v07::symbols(&case.artifacts(), &ir, "Allocate").is_empty());')
    if group == "v03":
        s = between(s, "            assert_eq!(dir.join(object)", "        }\n        assert!(!ir.contains",
                    "            v07::member(&dir, object, probe, present, present);\n")
        s = replace(s, 's.lines().next().unwrap().contains("@F.Sum(")',
                    's.lines().next().unwrap().contains(&v07::symbol(&case.0.join(".lite/main"), &ir, "Sum"))')
        s = between(s, "    let count = |name: &str| {", "    case.relink(", '''    let dir = case.0.join(".lite/main");
    assert_eq!(v07::symbols(&dir, &ir, "Identity").len(), 1);
    let adjust = v07::symbols(&dir, &ir, "Adjust");
    assert_eq!(adjust.len(), 2);
    assert_ne!(adjust[0], adjust[1]);
    let doc = v07::manifest(&dir);
    let mut owners: Vec<_> = doc["instances"].as_array().unwrap().iter()
        .filter(|x| x["name"] == "Adjust").map(|x| x["source"]["file"].as_str().unwrap()).collect();
    owners.sort();
    assert_eq!(owners, ["left.lite", "right.lite"]);
    assert!(v07::symbols(&dir, &ir, "UnusedHeap").is_empty());
''')
    if group == "v04_language":
        s = between(s, "            assert_eq!(dir.join(&obj)", "        }\n        let instances:",
                    "            v07::member(&dir, &obj, true, compiled, required);\n")
    if group == "v04_project":
        s = replace(s, 'artifacts(&self.cwd.join(".lite/main"), &report, objects);',
                    'artifacts(&self.cwd.join(".lite/main"), &report, objects, true);')
        s = replace(s, 'artifacts(&dir, &report, &[]);', 'artifacts(&dir, &report, &[], false);')
        s = replace(s, 'fn artifacts(dir: &Path, report: &Value, objects: &[&str])',
                    'fn artifacts(dir: &Path, report: &Value, objects: &[&str], probe: bool)')
        s = between(s, '        assert_eq!(dir.join(&name)', '    }\n    if !objects.contains',
                    '        v07::member(dir, &name, probe, present, present);\n')
    return s + "\n" + (HERE / "equivalent.rs").read_text("utf8")


def v05(s):
    s = between(s, "    let update = run", "    let (before, _)",
                '    let update = v_function(&run, "Update", "void");\n')
    s = replace(s, '    assert!(run.ir.contains("ret %Callback"));', '''    let make = v_function(&run, "Make", "void");
    assert!(make.starts_with("ptr %out)"));
    assert!(make.lines().any(|s| s.contains("store { ptr, ptr } %") && s.ends_with(", ptr %out")));
    assert!(make.contains("ret void"));
    assert!(make.contains("store ptr @F.") && make.contains("store ptr null,"));''')
    s = replace(s, '    assert!(!run.ir.contains("@F.Next("));',
                '    assert!(!run.report["instances"].as_array().unwrap().iter().any(|x| x["declaration"] == "Next"));')
    s = replace(s, "getelementptr ptr, ptr %env, i32 1", "getelementptr i8, ptr %env, i64 8")
    s = replace(s, '        assert_eq!(run.ir.matches("call void @F.Total.Report(").count(), 1);',
                '''        let report = run.report["instances"].as_array().unwrap().iter()
            .find(|x| x["declaration"] == "Total.Report").unwrap();
        let _body = v_function(&run, "Total.Report", "void");
        let call = format!("call void @{}(", report["symbol"].as_str().unwrap());
        assert_eq!(run.ir.matches(&call).count(), 1);''')
    s = between(s, '    let capture = run', '    assert_eq!(capture.matches', '''    let captures: Vec<_> = run.report["instances"].as_array().unwrap().iter()
        .filter(|i| i["declaration"].as_str().unwrap().starts_with(".lambda.")).collect();
    assert_eq!(captures.len(), 2);
    assert_ne!(captures[0]["symbol"], captures[1]["symbol"]);
    let mut capture = None;
    for row in captures {
        let sym = row["symbol"].as_str().unwrap();
        if let Some((_, tail)) = run.ir.split_once(&format!("define internal ptr @{sym}(ptr %env)")) {
            assert!(capture.is_none());
            capture = Some(tail.split_once("\\n}").unwrap().0);
        } else {
            let tail = run.ir.split_once(&format!("define internal i32 @{sym}(ptr %env)")).unwrap().1;
            let body = tail.split_once("\\n}").unwrap().0;
            assert!(!body.contains("@lite_retain(") && !body.contains("@lite_release("));
        }
    }
    let capture = capture.unwrap();
''')
    s = between(s, '    let body = run\n        .ir\n        .split_once("define internal i32 @F.Run(")',
                "\n}\n", '    v_indirect_handoff(&run);')
    s = replace(s, '    assert!(run.ir.contains("define internal void @F.Log("));',
                '    assert!(v_function(&run, "Log", "void").contains("call void @lite_print("));')
    return s + "\n" + (HERE / "v05.rs").read_text("utf8")


def prepare(a, root):
    for path in (HERE / "equivalent.rs", HERE / "v05.rs"):
        a.pin(path)
    changes = []
    tests = root / "tests"
    for path in tests.rglob("*.rs"):
        key = path.relative_to(tests).as_posix()
        original = path.read_text("utf8")
        text = original.replace("CARGO_BIN_EXE_lite", "V_CLIENT_LITE")
        if key == "v02/modules.rs":
            text = replace(text, 'env!("CARGO_PKG_VERSION")', '"0.7.0"')
        if key in ("v02/native.rs", "v03/native.rs", "v04_language/native.rs", "v04_project/native.rs"):
            text = archive_source(text, key.split("/")[0])
        if key == "native_v05.rs":
            text = v05(text)
        if text != original:
            path.write_bytes(text.encode())
            a.pin(path)
            changes.extend(unified_diff(original.splitlines(True), text.splitlines(True), "old/"+key, "trial/"+key))
    (a.work / "trial.diff").write_bytes("".join(changes).encode())


def extract(a):
    librarian = platform()[0].with_name("lib.exe")
    dest = a.work / "members"
    for lib in ("lite_rt", "lite_rt_test", "lite_gc", "lite_gc_test"):
        path = a.args.toolchain / "lib" / (lib + ".lib")
        a.pin(path)
        wd = dest / lib
        wd.mkdir(parents=True)
        code, out, err = a.call(lib + "-list", [librarian, "/nologo", "/list", path], wd)
        require(not code and not err.stat().st_size, f"list {lib}")
        names = out.read_text("ascii").splitlines()
        require(names and len(set(names)) == len(names), f"invalid members of {lib}")
        for name in names:
            require(name.endswith(".obj") and name == Path(name).name, "non-local archive member")
            code, _, err = a.call(lib + "-" + name, [librarian, "/nologo", "/extract:" + name,
                                   "/out:" + name, path], wd)
            require(not code and not err.stat().st_size and (wd/name).stat().st_size, "extract " + name)
            a.pin(wd/name)
    return dest


def equivalent(a, raw):
    """Keep Cargo and the new, independent client invocations out of the candidate stage."""
    # Short working roots enable exercising behavior even after a path-length
    # failure. The original command still runs, and its failures remain blocking.
    root = a.work / "eq"
    root.mkdir()
    with ZipFile(a.args.archive) as frozen:
        for name in frozen.namelist():
            if name.startswith(("tests/", "src/", "examples/", "std/", "runtime/", "selfhost/", ".cargo/")) \
                    or name in ("Cargo.lock", "Cargo.toml"):
                frozen.extract(name, root)
    client = a.work / "bin"
    client.mkdir()
    for name in ALL:
        path = a.exe(name)
        a.pin(Path(shutil.copyfile(path, client / path.name)), a.pin(path))
    builders = a.bin / "builders.txt"
    if builders.is_file():
        a.pin(Path(shutil.copyfile(builders, client / builders.name)), a.pin(builders))
    before = read_raw(raw, a.work / "original.json")
    report = load(raw / "report.json")
    for command in report["commands"]:
        if command["label"] == "clients":
            for stream in ("stdout", "stderr"):
                a.pin(raw / "raw/clients" / stream, command[stream])
            break
    else:
        raise ValueError("missing original cargo command")
    for name in ALL:
        identity = report["inputs"][str(raw / "client" / (name+".exe"))]
        require(identity == digest(a.exe(name)), f"{name} differs from original run")
    if raw != a.work:
        def origin():
            require(report["mode"] in ("clients", "full", "equivalent"), "wrong original run type")
            require(any(t["name"] == "identities" and t["status"] == "passed" for t in report["steps"]),
                    "historical pilot only: original run did not pass identity recheck")
            old_kit = Path(report["options"]["toolchain"])
            for folder, pattern in (("bin", "*.exe"), ("lib", "*.lib")):
                for file in (a.args.toolchain / folder).glob(pattern):
                    require(report["inputs"].get(str(old_kit / folder / file.name)) == a.pin(file),
                            "changed original toolchain member: " + file.name)
        a.step("original-identities", origin)
    prepare(a, root)
    members = extract(a)
    env = dict(a.reference_env(), V_CLIENT_LITE=str(client / "lite.exe"), V_MEMBERS=str(members))
    cmd = [shutil.which("cargo"), "test", "--locked", "--offline", "--target-dir", a.work / "build",
           "--no-run", "--message-format=json", *[arg for name in GROUPS for arg in ("--test", name)]]
    code, out, err = a.call("compile-trial", cmd, root, timeout=1200, env=env)
    programs = {}
    for row in map(json.loads, out.read_bytes().splitlines()):
        if row.get("reason") == "compiler-message" and row["message"]["level"] == "error":
            print(row["message"]["rendered"][:520], flush=True)
        if row.get("reason") == "compiler-artifact" and row.get("executable") and "test" in row["target"]["kind"]:
            programs[row["target"]["name"]] = Path(row["executable"])
    require(code == 0 and set(programs) == set(GROUPS), "client compilation: "+str(err.read_bytes()[-400:]))
    cases, statuses = {}, {}
    for group in GROUPS:
        exe = Path(shutil.copyfile(programs[group], client / (group + "-trial.exe")))
        code, out, err = a.call("trial-" + group, [exe, "--include-ignored"], root, timeout=1200, env=env)
        statuses[group] = code
        records_for_group = records(group, out.read_text("utf8", errors="replace"), out)
        cases.update(records_for_group)
        print(group, len(records_for_group), code, flush=True)
    after = inventory(cases, a.work / "equivalent.json")
    pairs = {k: dict(original=v, separate=after["cases"][k]) for k, v in before["cases"].items()}
    save(a.work / "comparison.json", dict(original=before["counts"], separate=after["counts"],
         raw_directory=raw, original_passed=before["counts"]["ok"] == 269,
         authority="test-only; no automatic waivers", cases=pairs))
    require(not any(statuses.values()) and after["counts"]["ok"] == 269,
            f"independent run {after['counts']}; original unchanged {before['counts']}")
    return after["counts"]
