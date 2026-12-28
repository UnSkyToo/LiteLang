use super::*;
use std::path::Path;

#[test]
#[ignore = "requires LLVM and MSVC"]
fn generic_shared_layouts_keep_distinct_element_cleanups() {
    let case = Case::new(
        r#"
        mutable type Node<T> {
            mut T Value;
            mut Shared<Node<T>>? Next;
        }
        void Cycle<T>(T value) {
            var first = shared Node<T>(value, null);
            var second = shared Node<T>(value, first);
            first.Next = second;
            if (let other = first.Next) { first.Value = other.Value; }
        }
        int Main() {
            Cycle("x" + "y");
            Cycle([1, 2, 3]);
            return 0;
        }
    "#,
    );
    let strict = case.report(&["check", "main.lite", "--no-gc"], 1);
    assert_eq!(strict["diagnostics"][0]["code"], "E0501");
    case.report(&["build", "main.lite", "--test-runtime"], 0);
    let (out, log) = case.run(&mut case.program("main.exe", ""), 0);
    assert!(out.is_empty());
    assert_eq!(log.matches("lite:gc live=2").count(), 2);
    assert!(
        log.contains("lite:gc live=0") && log.trim_end().ends_with(" live=0"),
        "{log}"
    );
}

impl Case {
    fn build(&self, lists: bool, io: bool, probe: bool) -> String {
        let mut args = vec!["build", "main.lite", "--no-gc"];
        if probe {
            args.push("--test-runtime");
        }
        let report = self.report(&args, 0);
        assert_eq!(report["output"], "main.exe");
        assert_eq!(report["requires_gc"], false);
        assert_eq!(report["io"].as_array().unwrap().is_empty(), !io);
        let dir = self.0.join(".lite/main");
        let ir = fs::read_to_string(dir.join("program.ll")).unwrap();
        let map = String::from_utf8_lossy(&fs::read(dir.join("program.map")).unwrap())
            .to_ascii_lowercase();
        for (object, present) in [
            ("program.obj", true),
            ("core.obj", true),
            ("list.obj", lists),
            ("table.obj", false),
            ("io.obj", io),
            ("fs.obj", false),
            ("args.obj", false),
            ("gc.obj", false),
        ] {
            assert_eq!(dir.join(object).is_file(), present, "{object}");
            assert_eq!(
                map.split_whitespace().any(|s| s == object),
                present,
                "{object}"
            );
        }
        assert!(!ir.contains("@lite_gc_") && !ir.contains("%Root"));
        assert!(!map.contains("lite_gc_"));
        assert_eq!(ir.contains("@lite_io_") || ir.contains("@lite_print("), io);
        assert_eq!(map.contains("lite_io_") || map.contains("lite_print"), io);
        assert_eq!(ir.contains("call void @lite_report("), probe);
        ir
    }

    fn relink(&self, objects: &[&str]) {
        let mut link = find_msvc_tools::find("x86_64-pc-windows-msvc", "link.exe").unwrap();
        let dir = self.0.join(".lite/main");
        link.args([
            "/NOLOGO",
            "/MACHINE:X64",
            "/SUBSYSTEM:CONSOLE",
            "/INCREMENTAL:NO",
            "/OPT:REF",
            "/OUT:relinked.exe",
        ])
        .arg(dir.join("program.obj"))
        .arg(dir.join("core.obj"))
        .args(objects.iter().map(|o| dir.join(o)));
        self.run(&mut link, 0);
    }

    fn program(&self, exe: &str, input: &str) -> Command {
        self.write("input", input);
        let mut command = Command::new(self.0.join(exe));
        command
            .stdin(fs::File::open(self.0.join("input")).unwrap())
            .env_remove("LITE_TEST_COPIES")
            .env_remove("LITE_TEST_LIST");
        command
    }

    fn balanced(&self, lists: bool, expected: &str) {
        self.build(lists, true, true);
        let (out, err) = self.run(&mut self.program("main.exe", ""), 0);
        assert_eq!(
            out,
            expected.as_bytes(),
            "{}",
            String::from_utf8_lossy(&out)
        );
        assert!(allocations(&err) > 0, "{err}");
    }
}

fn allocations(err: &str) -> usize {
    err.trim_end()
        .strip_prefix("lite:alloc calls=")
        .and_then(|s| s.strip_suffix(" live=0"))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("missing or unbalanced allocation report: {err}"))
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a04_user_instantiations_and_owned_enum_values() {
    Case::new(language::GENERICS).balanced(true, "lite 42 65\n");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a05_distinct_none_states_short_circuit_counts_and_three_exits() {
    Case::new(language::OPTIONS).balanced(
        false,
        "-2 -1 0\n2 2\n44 4\n7 9 5\n40 6\nabsent\nok 0\nbad!\n",
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a08_failed_scanner_preserves_all_three_field_writes() {
    let case = Case::new(ownership::FIELDS);
    case.write("scanner.lite", ownership::SCANNER);
    case.balanced(false, "1 11 22\n");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a09_views_and_loop_exits() {
    Case::new(collections::SUM).balanced(true, "42 4\n");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a09_snapshots_survive_growth_clear_and_reuse() {
    Case::new(collections::LISTS).balanced(
        true,
        concat!(
            "CD EF step512 reused\nAB empty GH\n65 99 88 0 0\n",
            "3 0 0 30\nfalse true false\n7 0 false\n0\n42\n"
        ),
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a09_dynamic_bounds_report_site_operands_and_length() {
    let src = r#"import std.io;
int Run(int mode) {
    let a = [10, 20, 30];
    var b = ListBuilder<int>();
    if (mode == 0) { return a[mode - 1]; }
    if (mode == 1) { return a[mode + 2]; }
    if (mode == 2) { return a[^(mode - 2)]; }
    if (mode == 3) { return a[mode..1].Count; }
    if (mode == 4) { return a[..mode].Count; }
    if (mode == 5) { b.Reserve(mode - 6); }
    if (mode < 0) { b.Add(mode); }
    if (mode == 6) { return b.RemoveLast(); }
    return a.TryGet(mode) ?? 42;
}
int Main() {
    return match (io.ReadStdinUtf8()) {
        Ok(s) => Run(s.ByteAt(0) - b'0'),
        Err(_) => 2
    };
}"#;
    let case = Case::new(src);
    case.build(true, true, false);
    for (input, line, detail, len) in [
        ("0", 5, "index=-1", 3),
        ("1", 6, "index=3", 3),
        ("2", 7, "index=3", 3),
        ("3", 8, "start=3 end=1", 3),
        ("4", 9, "start=0 end=4", 3),
        ("5", 10, "capacity=-1", 0),
        ("6", 12, "RemoveLast", 0),
    ] {
        let (out, err) = case.run(&mut case.program("main.exe", input), 1);
        assert!(out.is_empty());
        let column = err
            .split_once(&format!("main.lite:{line}:"))
            .and_then(|(_, s)| s.split(':').next()?.parse::<usize>().ok());
        assert!(
            column.is_some_and(|c| c > 0)
                && err.contains(detail)
                && err.contains(&format!("length={len}")),
            "{input}: {err}"
        );
    }
    let (out, err) = case.run(&mut case.program("main.exe", "7"), 42);
    assert!(out.is_empty() && err.is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a10_receivers_evaluated_once_and_items_saved_past_loop_cleanup() {
    Case::new(collections::LOOPS).balanced(
        true,
        "65 3\nsaved\nitem1.2\nitem1.3\nitem2.2\nitem2.3\nitem3.2\nitem3.3\nitem1.2\n",
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_opaque_ids_and_empty_view_fallback() {
    Case::ast(MAIN).balanced(true, "42\n");
    Case::ast(&MAIN.replace("ids[1..]", "ids[2..]")).balanced(true, "40\n");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_later_argument_partial_list_callee_throw_and_early_return_cleanup() {
    Case::new(link::RESOURCES).balanced(
        true,
        concat!(
            "AB CD AB\n",
            "step1\nstep3\nstep4\nstep4\nstep4\nok step1\n",
            "step1\nerror step1\n",
            "step1\ncallee!\n",
            "step1\nstep3\nerror step3\n",
            "step1\nstep3\nstep4\nerror step4\n",
            "step1\nstep3\nok v5\n"
        ),
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_read_only_iteration_and_freeze_do_not_copy_or_retain() {
    let source = r#"
        int Sum(ListView<string> v) {
            var total = 0;
            foreach (let s in v) { total += s.ByteLength; }
            return total;
        }
        int Main() {
            var b = ListBuilder<string>();
            b.Reserve(2);
            b.Add("a" + "b");
            b.Add("c" + "d");
            let xs = List<string>.From(move b);
            var i = 0;
            while (i < 100) {
                let v = xs[..];
                if (Sum(v[..]) != 4) { return 1; }
                i += 1;
            }
            return 0;
        }
    "#;
    for (snapshot, copies, releases, calls) in [(false, 0, 1, 4), (true, 2, 2, 6)] {
        let case = Case::new(&if snapshot {
            source.replace("List<string>.From(move b)", "b.ToList()")
        } else {
            source.to_owned()
        });
        let ir = case.build(true, false, true);
        let body = ir
            .split("define ")
            .find(|s| s.lines().next().unwrap().contains("@F.Sum("))
            .unwrap()
            .split_once("\n}")
            .unwrap()
            .0;
        for symbol in [
            "@lite_retain(",
            "@lite_release(",
            "@lite_list_retain(",
            "@lite_list_copy(",
        ] {
            assert!(!body.contains(symbol), "{body}");
        }
        let (out, err) = case.run(case.program("main.exe", "").env("LITE_TEST_LIST", "1"), 0);
        assert!(out.is_empty());
        let mut lines = err.lines();
        assert_eq!(
            lines.next().unwrap(),
            format!("lite:list copies={copies} retains=0 releases={releases}")
        );
        assert_eq!(allocations(lines.next().unwrap()), calls);
        assert_eq!(lines.next(), None);
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a12_diamond_shares_instances_but_keeps_distinct_declarations() {
    let case = link::diamond();
    let ir = case.build(true, false, false);
    let count = |name: &str| {
        ir.lines()
            .filter(|l| l.starts_with("define ") && l.contains(name))
            .count()
    };
    assert_eq!(count("Identity"), 1);
    assert_eq!(count("Adjust"), 2);
    assert!(!ir.contains("UnusedHeap"));
    case.relink(&["list.obj"]);
    for exe in ["main.exe", "relinked.exe"] {
        let (out, err) = case.run(&mut case.program(exe, ""), 42);
        assert!(out.is_empty() && err.is_empty());
    }
}

fn selfhost(entry: &str, lists: bool, input: &str, last: Value, count: usize) {
    // The v1 events below belong to the frozen, file-mode v0.3 programs.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v03/selfhost");
    let case = Case::new(&fs::read_to_string(root.join(entry)).unwrap());
    for file in fs::read_dir(root).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|s| s == "lite") {
            fs::copy(&path, case.0.join(path.file_name().unwrap())).unwrap();
        }
    }
    case.build(lists, true, false);
    if lists {
        case.relink(&["list.obj", "io.obj"]);
    } else {
        case.relink(&["io.obj"]);
    }
    for exe in ["main.exe", "relinked.exe"] {
        let (out, err) = case.run(&mut case.program(exe, input), 0);
        assert!(err.is_empty(), "{err}");
        let events: Vec<Value> = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(events.len(), count);
        assert_eq!(events.last().unwrap(), &last);
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a12_relink_lexer_without_gc_or_lists() {
    selfhost(
        "lexer.lite",
        false,
        "x=42",
        json!({"kind":"Eof","start":4,"end":4}),
        4,
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a12_relink_parser_without_gc() {
    selfhost(
        "parser.lite",
        true,
        "int Main() { return 1; }",
        json!({
            "event":"Summary","version":1,"status":"ok","bytes":24,"nodes":7,"errors":0,"truncated":false
        }),
        8,
    );
}
