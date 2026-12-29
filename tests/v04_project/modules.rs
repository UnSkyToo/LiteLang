use super::*;

const OTHER: &str = "src/cmd/other/main.lite";
const IDS: &str = "src/syntax/ast/标识 符.lite";
const RECORD: &str =
    "\u{feff}// 源码\r\npub type ExprId { int Index; int Get() { return this.Index; } }";
const MAKE: &str = "pub ExprId Make() { return ExprId(42); }";
const READ: &str = "pub int Read(ExprId id) { return id.Get() + id.Index - 42; }";
const USE: &str = "import syntax.ast; int Main() { return ast.Read(ast.Make()); }";

pub(super) fn split() -> Case {
    let case = Case::new(USE);
    case.write("lite.toml", MULTI);
    case.write(
        OTHER,
        "import syntax.ast; int Main() { return ast.Read(ast.Make()) + 1; }",
    );
    case.write(IDS, RECORD);
    case.write("src/syntax/ast/Z.lite", MAKE);
    case.write("src/syntax/ast/a.lite", READ);
    case.write("src/syntax/ast/empty.lite", "");
    // None of these should even be decoded.
    for name in [
        "src/syntax/ast/child/bad.lite",
        "src/syntax/ast/bad.LITE",
        "src/syntax/ast/bad.lite.bak",
        "src/syntax/ast.lite",
        "src/cmd/bad.lite",
        "src/unreachable/bad.lite",
        ".lite/old.lite",
    ] {
        case.write(name, [0xff]);
    }
    case
}

#[test]
fn a03_syntax_damage_only_suppresses_missing_main_in_the_entry_module() {
    let case = Case::new("import aa;");
    case.write("src/aa/first.lite", "int Broken( {");
    let report = case.project("check", &[], 1);
    diagnostic(&report, &["E0102"], span(MAIN, 0, 0));
    case.write("src/aa/first.lite", "");
    case.write("src/cmd/app/second.lite", "int Main( {");
    let report = case.project("check", &[], 1);
    assert!(
        !array(&report["diagnostics"])
            .iter()
            .any(|d| d["code"] == "E0102")
    );
}

#[test]
fn a03_selection_is_explicit_and_unique() {
    let case = split();
    for verb in ["check", "api", "fix"] {
        case.project(verb, &[], 2);
        case.project(verb, &["--target", "app"], 0);
        case.project(verb, &["--all-targets"], 0);
    }
    // The original v1 request has no way to report a set of outputs.
    case.project("build", &["--all-targets", "--json-version", "1"], 2);
    for args in [
        &["--target", "absent"][..],
        &["--target", "App"],
        &["--target", "app", "--all-targets"],
        &["--target", "app", "--target", "other"],
        &["--target", "app", "main.lite"],
    ] {
        case.project("check", args, 2);
    }
    case.cli("check", &["--target", "app", "main.lite"], 2);
    case.cli("check", &["--project", "missing.toml"], 2);
}

#[test]
fn a03_file_mode_ignores_adjacent_manifest_and_cwd_module() {
    let case = Case::new(ANSWER);
    case.write("lite.toml", "invalid");
    case.write(
        "main.lite",
        "import helper; int Main() { return helper.Value(); }",
    );
    case.write("helper.lite", "pub int Value() { return 42; }");
    case.write("helper/bad.lite", [0xff]);
    case.write("neighbor.lite", ANSWER);
    fs::write(case.cwd.join("helper.lite"), [0xff]).unwrap();
    case.cli("check", &[&format!("{ROOT}/main.lite"), "--no-gc"], 0);
    assert!(!case.dir.join("main.exe").exists());
    fs::rename(case.dir.join("helper.lite"), case.dir.join("Helper.lite")).unwrap();
    let v = case.cli("check", &[&format!("{ROOT}/main.lite")], 1);
    diagnostic(&v, &["E0601"], span("main.lite", 7, 6));
    case.cli("check", &[&format!("{ROOT}/missing.lite")], 2);
}

#[test]
fn a03_manifest_subset_bad_lines_are_located_in_original_bytes() {
    let case = Case::new(ANSWER);
    let mut missing_locations = Vec::new();
    let bad_lines = [
        ("[project]", "[project]\n[project]"),
        ("[targets]", "[targets]\n[targets]"),
        ("name = \"demo\"", "name = \"demo\"\nname = \"second\""),
        ("name = \"demo\"", "name = \"demo\"\nextra = \"value\""),
        ("name = \"demo\"", "name = \"Demo\""),
        ("name = \"demo\"", "name = 'demo'"),
        ("name = \"demo\"", "\"name\" = \"demo\""),
        ("name = \"demo\"", "name = \"de\\u006do\""),
        ("name = \"demo\"", "name = \"demo\" trailing"),
        ("source = \"src\"", "source = \"\""),
        ("source = \"src\"", "source = \"../src\""),
        ("source = \"src\"", "source = \"src/../src\""),
        ("source = \"src\"", "source = \"src//sub\""),
        ("source = \"src\"", "source = \"/src\""),
        ("source = \"src\"", "source = \"src\\sub\""),
        ("source = \"src\"", "source = \"C:/src\""),
        ("app = \"cmd.app\"", "app = \"cmd.app\"\napp = \"cmd.app\""),
        ("app = \"cmd.app\"", "app = \"cmd.app\"\n[build]"),
        ("app = \"cmd.app\"", "2app = \"cmd.app\""),
        ("app = \"cmd.app\"", "app = \"cmd..app\""),
        ("app = \"cmd.app\"", "app = \"cmd.App\""),
        ("app = \"cmd.app\"", "app = \"std.io\""),
    ];
    for (old, replacement) in bad_lines {
        let body = SINGLE.replace(old, replacement);
        let text = format!("\u{feff}# 中文\r\n{}", body.replace('\n', "\r\n"));
        case.write("lite.toml", &text);
        let v = case.project("check", &[], 2);
        let line = replacement.lines().last().unwrap();
        let start = text.rfind(line).unwrap();
        let p = &v["diagnostics"][0]["primary"];
        if p.is_null() {
            missing_locations.push(line);
            continue;
        }
        assert_eq!(p["file"], "lite.toml", "{text}\n{v}");
        let lo = p["start"].as_u64().unwrap() as usize;
        let hi = p["end"].as_u64().unwrap() as usize;
        assert!(
            lo >= start && lo <= hi && hi <= start + line.len(),
            "{text}\n{v}"
        );
    }
    for missing in [
        "[project]\n",
        "name = \"demo\"\n",
        "source = \"src\"\n",
        "[targets]\n",
        "app = \"cmd.app\"\n",
    ] {
        case.write("lite.toml", SINGLE.replace(missing, ""));
        case.project("check", &[], 2);
    }
    let mut bytes = SINGLE.as_bytes().to_vec();
    bytes.extend_from_slice(b"#\xff!");
    case.write("lite.toml", bytes);
    let invalid = case.project("check", &[], 2);
    let location = &invalid["diagnostics"][0]["primary"];
    if location.is_null() {
        missing_locations.push("invalid UTF-8");
    } else {
        assert_eq!(*location, span("lite.toml", SINGLE.len() + 1, 1));
    }
    case.write("lite.toml", SINGLE.replace("\"src\"", "\"lib_1/src2\""));
    case.write("lib_1/src2/cmd/app/主 文件.lite", ANSWER);
    case.write(MAIN, [0xff]);
    case.check();
    assert!(
        missing_locations.is_empty(),
        "missing manifest primary locations: {missing_locations:?}"
    );
}

#[test]
fn a03_selected_closure_has_exact_members_origins_and_private_boundaries() {
    let case = split();
    case.write(OTHER, [0xff]);
    let single = case.project("api", &["--target", "app", "--no-gc"], 0);
    let modules = array(&single["modules"]);
    let ast = modules
        .iter()
        .find(|m| m["module"] == "syntax.ast")
        .unwrap();
    assert_eq!(
        ast["files"],
        json!([
            "src/syntax/ast/Z.lite",
            "src/syntax/ast/a.lite",
            "src/syntax/ast/empty.lite",
            IDS
        ])
    );
    assert!(!modules.iter().any(|m| m["module"] == "cmd.other"));
    let ty = named(&ast["types"], "ExprId");
    assert_eq!(ty["definition"], site(IDS, RECORD, "ExprId"));
    assert_eq!(ty["constructible"], false);
    assert_eq!(ty["fields"], json!([]));
    assert_eq!(ty["methods"], json!([]));
    for (file, text, name) in [("Z.lite", MAKE, "Make"), ("a.lite", READ, "Read")] {
        assert_eq!(
            named(&ast["functions"], name)["definition"],
            site(&format!("src/syntax/ast/{file}"), text, name)
        );
    }
    let all = case.project("check", &["--all-targets"], 1);
    diagnostic(&all, &["E0000"], span(OTHER, 0, 1));
    case.write(OTHER, "int Main() { return 0; }");
    case.project("check", &["--all-targets"], 0);
}

#[test]
fn a03_parent_child_and_sibling_modules_have_no_private_access() {
    for module in ["syntax", "syntax/ast/child", "syntax/parse"] {
        let file = format!("src/{module}/main.lite");
        let case = split();
        case.write(
            "lite.toml",
            SINGLE.replace("cmd.app", &module.replace('/', ".")),
        );
        case.write("src/syntax/ast/child/bad.lite", "");
        case.write("src/syntax/ast.lite", "");
        for (expr, name) in [
            ("ast.ExprId(42)", "ExprId"),
            ("ast.Make().Index", "Index"),
            ("ast.Make().Get()", "Get"),
        ] {
            let text = format!("import syntax.ast; int Main() {{ let value = {expr}; return 0; }}");
            case.write(&file, &text);
            let v = case.project("check", &[], 1);
            let d = diagnostic(&v, &["E0604", "E1201"], site(&file, &text, name));
            related(d, site(IDS, RECORD, name));
        }
    }
}

#[test]
fn a03_no_fallback_for_case_file_directory_or_project_prefix() {
    for (name, wrong) in [
        ("util.math", "src/Util/math/a.lite"),
        ("util.math", "src/util/Math/a.lite"),
        ("util.math", "src/util/math.lite"),
        ("util.math", "src/util/math/a.LITE"),
        ("demo.math", "src/math/a.lite"),
    ] {
        let text = format!("import {name}; int Main() {{ return math.Value(); }}");
        let case = Case::new(&text);
        case.write(wrong, "pub int Value() {return 42;}");
        let v = case.project("check", &[], 1);
        diagnostic(&v, &["E0601"], site(MAIN, &text, name));
    }
    let case = Case::new("import std.io; int Main() { return 0; }");
    case.write("src/std/io/main.lite", [0xff]);
    case.check();
}

#[test]
fn a03_cycle_reports_each_edge_at_its_own_import() {
    let case = Case::new("import one; int Main() { return 0; }");
    let edges = [
        ("src/one/a.lite", "two"),
        ("src/two/b.lite", "three"),
        ("src/three/c.lite", "one"),
    ];
    for (file, name) in edges {
        case.write(file, format!("import {name};"));
    }
    let v = case.project("check", &[], 1);
    let d = diagnostic(&v, &["E0603"], span(edges[2].0, 7, 3));
    for (file, name) in &edges[..2] {
        related(d, span(file, 7, name.len()));
    }
}

#[test]
fn a03_exactly_one_entry_only_in_target() {
    let case = Case::new("int Run() { return 0; }");
    case.project("check", &[], 1);
    case.write(MAIN, ANSWER);
    let extra = "src/cmd/app/z.lite";
    let second = "int Main(List<string> args) { return args.Count; }";
    case.write(extra, second);
    let v = case.project("check", &[], 1);
    related(
        diagnostic(&v, &["E0101"], site(extra, second, "Main")),
        site(MAIN, ANSWER, "Main"),
    );
    case.write(extra, "");
    case.write(MAIN, "import dep; int Main() { return 0; }");
    case.write("src/dep/main.lite", ANSWER);
    let v = case.project("check", &[], 1);
    assert_eq!(
        v["diagnostics"][0]["primary"],
        site("src/dep/main.lite", ANSWER, "Main")
    );
}

const SECOND: &str = "src/cmd/app/next.lite";
const FIRST_SOURCE: &str = "import left as leaf; int Main() { return First(2); }
int First(int n) { if (n == 0) { return leaf.Value(); } return Next(n - 1) + leaf.Value(); }";
const SECOND_SOURCE: &str =
    "import right as leaf; int Next(int n) { return First(n-1) + leaf.Value(); }";

pub(super) fn diamond() -> Case {
    let case = Case::new(FIRST_SOURCE);
    case.write(SECOND, SECOND_SOURCE);
    for (module, n) in [("left", 12), ("right", 18)] {
        case.write(
            &format!("src/{module}/main.lite"),
            format!("import base; pub int Value() {{ return base.Id({n}); }}"),
        );
    }
    case.write("src/base/main.lite", "pub T Id<T>(T n) { return n; }");
    case
}

#[test]
fn a03_diamond_and_mutual_recursion_resolve_each_files_alias() {
    let case = diamond();
    case.check();
    for (file, text, module) in [
        (MAIN, FIRST_SOURCE, "left"),
        (SECOND, SECOND_SOURCE, "right"),
    ] {
        case.definition(
            file,
            text.rfind("Value").unwrap(),
            span(&format!("src/{module}/main.lite"), 21, 5),
        );
    }
    let refs = case.project("references", &["--symbol", "base.Id"], 0);
    assert_eq!(refs["coverage"]["complete"], true);
    let calls = array(&refs["references"]);
    assert_eq!(calls.len(), 2);
    for (call, module) in calls.iter().zip(["left", "right"]) {
        assert_eq!(call["file"], format!("src/{module}/main.lite"));
        assert_eq!(
            call["start"],
            "import base; pub int Value() { return base.".len()
        );
        assert_eq!(
            call["end"],
            "import base; pub int Value() { return base.Id".len()
        );
    }
}

#[test]
fn a03_alias_replaces_default_and_cannot_leak_or_collide() {
    let case = diamond();
    for (text, name) in [
        (SECOND_SOURCE.replace("import right as leaf;", ""), "leaf"),
        (SECOND_SOURCE.replace("leaf.Value", "right.Value"), "right"),
    ] {
        case.write(SECOND, &text);
        let v = case.project("check", &[], 1);
        diagnostic(
            &v,
            &["E0103", "E0601"],
            span(SECOND, text.rfind(name).unwrap(), name.len()),
        );
    }
    let text = "import right as leaf; import left as leaf; int Next(int n) { return n; }";
    case.write(SECOND, text);
    let v = case.project("check", &[], 1);
    let d = diagnostic(
        &v,
        &["E0602", "E0101"],
        span(SECOND, text.rfind("leaf").unwrap(), 4),
    );
    related(d, site(SECOND, text, "leaf"));
}

#[test]
fn a03_damaged_dependency_preserves_other_errors_without_false_privacy() {
    let case = diamond();
    case.write(
        "src/base/main.lite",
        b"\xef\xbb\xbf// \xe4\xb8\xad\r\n\xffMORE",
    );
    case.write("src/cmd/app/bad.lite", b"//a\r\n\xf0\x9f");
    let v = case.project("check", &[], 1);
    diagnostic(&v, &["E0000"], span("src/base/main.lite", 11, 1));
    diagnostic(&v, &["E0000"], span("src/cmd/app/bad.lite", 5, 2));
    assert!(
        !array(&v["diagnostics"])
            .iter()
            .any(|d| d["code"] == "E0604"),
        "{v}"
    );
}

#[test]
fn a03_missing_then_added_module_rebinds_without_rewriting_the_import() {
    let text = "import math; int Main() { return math.Value(); }";
    let case = Case::new(text);
    let v = case.project("check", &[], 1);
    diagnostic(&v, &["E0601"], site(MAIN, text, "math"));
    let file = "src/math/实现.lite";
    let value = "pub int Value() { return 42; }";
    case.write(file, value);
    let ok = case.project("check", &[], 0);
    assert_ne!(ok["snapshot"], v["snapshot"]);
    case.definition(
        MAIN,
        text.find("Value").unwrap(),
        site(file, value, "Value"),
    );
    // The module can use its own imports, but does not re-export them.
    case.write(file, "import sub; pub int Value() { return sub.Inner(); }");
    case.write("src/sub/a.lite", "pub int Inner() { return 42; }");
    case.check();
    let bad = text.replace("math.Value", "sub.Inner");
    case.write(MAIN, &bad);
    let v = case.project("check", &[], 1);
    diagnostic(&v, &["E0601", "E0103"], site(MAIN, &bad, "sub"));
}

#[test]
fn a03_hard_links_cannot_register_one_physical_source_twice() {
    let case = Case::new(ANSWER);
    case.write("src/cmd/app/a.lite", "// no declarations to collide");
    fs::hard_link(
        case.dir.join("src/cmd/app/a.lite"),
        case.dir.join("src/cmd/app/b.lite"),
    )
    .unwrap();
    case.project("check", &[], 2);
}

#[test]
fn a03_snapshot_tracks_reachable_inputs_and_target_ownership() {
    let case = split();
    let selected = || {
        case.project(
            "references",
            &["--target", "app", "--symbol", "syntax.ast.Read"],
            0,
        )
    };
    let before = selected();
    let fingerprint = before["snapshot"].as_str().unwrap();
    assert!(!fingerprint.is_empty());
    assert_eq!(before["coverage"]["targets"], json!(["app"]));
    assert_eq!(array(&before["references"]).len(), 1);
    assert_eq!(before["references"][0]["file"], MAIN);
    let both = case.project(
        "references",
        &["--all-targets", "--symbol", "syntax.ast.Read"],
        0,
    );
    assert_ne!(both["snapshot"], fingerprint);
    assert_eq!(both["coverage"]["targets"], json!(["app", "other"]));
    assert_eq!(both["symbol"]["targets"], json!(["app", "other"]));
    assert_eq!(array(&both["references"]).len(), 2);
    for (r, (file, target)) in array(&both["references"])
        .iter()
        .zip([(MAIN, "app"), (OTHER, "other")])
    {
        assert_eq!(r["file"], file);
        assert_eq!(r["targets"], json!([target]));
        assert_eq!(r["start"], USE.find("Read").unwrap());
        assert_eq!(r["end"], USE.find("Read").unwrap() + 4);
    }
    case.write(OTHER, [0xff]);
    case.write("src/syntax/ast/uppercase.LITE", [0xff]);
    case.write("src/syntax/ast/ignored/extra.lite", [0xff]);
    assert_eq!(selected()["snapshot"], fingerprint);
    case.write("src/syntax/ast/extra.lite", "");
    let added = selected();
    assert_ne!(added["snapshot"], fingerprint);
    case.write(IDS, RECORD.replace("源码", "文字"));
    let changed = selected();
    assert_ne!(changed["snapshot"], added["snapshot"]);
    case.write("lite.toml", MULTI.replace("入口", "项目"));
    assert_ne!(selected()["snapshot"], changed["snapshot"]);
}

#[test]
fn a10_source_limit_is_an_io_failure_only_if_selected() {
    let case = split();
    fs::File::create(case.dir.join(OTHER))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    case.project("check", &["--target", "app"], 0);
    case.project("check", &["--all-targets"], 2);
}

#[cfg(windows)]
#[test]
fn a10_unreadable_dependency_is_not_a_missing_module() {
    use std::os::windows::fs::OpenOptionsExt;
    let case = split();
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(case.dir.join(IDS))
        .unwrap();
    case.project("check", &["--target", "app"], 2);
    drop(locked);
    case.project("check", &["--target", "app"], 0);
}

#[cfg(windows)]
pub(super) fn junction(root: &std::path::Path, link: &str, source: &str) {
    // Only fixed, test-owned names. No developer-mode permission needed.
    let output = Command::new("cmd.exe")
        .current_dir(root)
        .args(["/d", "/c", "mklink", "/J", link, source])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[cfg(any(windows, unix))]
#[test]
fn a03_directory_link_does_not_expand_source_root() {
    let case = Case::new("import via; int Main() { return via.Value(); }");
    case.write("outside/a.lite", "pub int Value() { return 42; }");
    #[cfg(windows)]
    junction(&case.dir, r"src\via", "outside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(case.dir.join("outside"), case.dir.join("src/via")).unwrap();
    case.project("check", &[], 2);
}
