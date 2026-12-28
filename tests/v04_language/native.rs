use super::*;
use std::path::Path;

const TRIPLE: &str = "x86_64-pc-windows-msvc";

impl Case {
    #[track_caller]
    fn build(&self, extra: &[&str]) -> Value {
        let mut args = vec!["build", "main.lite", "--test-runtime"];
        let gc = extra.contains(&"gc");
        if !gc {
            args.push("--no-gc");
        }
        let report = self.report(&args, 0);
        assert_eq!(report["output"], "main.exe");
        assert_eq!(report["requires_gc"], gc);
        let dir = self.0.join(".lite/main");
        let map = String::from_utf8_lossy(&fs::read(dir.join("program.map")).unwrap())
            .to_ascii_lowercase();
        let ir = fs::read_to_string(dir.join("program.ll")).unwrap();
        if !gc {
            assert!(!ir.contains("@lite_gc_") && !ir.contains("%Root"));
            assert!(!map.contains("lite_gc_"));
        }
        for name in ["program", "core", "list", "table", "io", "fs", "args", "gc"] {
            let obj = format!("{name}.obj");
            let required = matches!(name, "program" | "core") || extra.contains(&name);
            // fs.obj needs list.obj to resolve ReadBytes/ReadDir symbols.
            // /OPT:REF removes those sections for the ReadUtf8-only fixture.
            let compiled = required || (name == "list" && extra.contains(&"fs"));
            assert_eq!(dir.join(&obj).is_file(), compiled, "{obj}");
            assert_eq!(
                map.split_whitespace().any(|word| word == obj),
                required,
                "{obj}"
            );
        }
        let instances: Value =
            serde_json::from_slice(&fs::read(dir.join("instances.json")).unwrap()).unwrap();
        assert_eq!(instances, report["instances"]);
        report
    }

    fn program(&self, name: &str) -> Command {
        let mut cmd = Command::new(self.0.join(name));
        cmd.env_remove("LITE_TEST_COPIES")
            .env_remove("LITE_TEST_LIST");
        cmd
    }

    #[track_caller]
    fn balanced(&self, exe: &str, status: i32, expected: &str) {
        let (out, err) = self.run(&mut self.program(exe), status);
        assert_eq!(
            out,
            expected.as_bytes(),
            "{}",
            String::from_utf8_lossy(&out)
        );
        allocations(&err);
    }

    fn relink(&self, objects: &[&str]) {
        let dir = self.0.join(".lite/main");
        let mut link = find_msvc_tools::find(TRIPLE, "link.exe").unwrap();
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
        .args(objects.iter().map(|obj| dir.join(obj)));
        self.run(&mut link, 0);
    }
}

fn allocations(log: &str) -> usize {
    log.trim_end()
        .strip_prefix("lite:alloc calls=")
        .and_then(|s| s.strip_suffix(" live=0"))
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("unbalanced allocation report: {log}"))
}

fn instances(report: &Value, name: &str, expected: &[&str]) {
    let mut found: Vec<_> = report["instances"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["declaration"] == name)
        .map(|i| {
            i["type_arguments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect();
    found.sort();
    assert_eq!(found, expected, "{name}: {report}");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a04_private_fields_enum_payloads_option_depth_and_utf8_storage() {
    let case = abilities::equality();
    case.build(&["table"]);
    case.balanced("main.exe", 42, "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a05_repeated_call_reuses_one_constrained_specialization() {
    let case = Case::new(abilities::CONSTRAINTS);
    let report = case.build(&[]);
    instances(&report, "Total", &["Item,Item"]);
    case.balanced("main.exe", 42, "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a06_static_dispatch_and_write_access_after_catch() {
    let case = Case::new(abilities::REPORT);
    let report = case.build(&["list"]);
    instances(&report, "ReportAll", &["Builder", "Counter"]);
    instances(&report, "Forward", &["Counter"]);
    case.balanced("main.exe", 42, "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a08_first_insert_survives_even_when_every_hash_collides() {
    let case = Case::new(collections::LOOKUP);
    case.build(&["table"]);
    case.balanced("main.exe", 42, "");
    let mut cl = find_msvc_tools::find(TRIPLE, "cl.exe").unwrap();
    cl.args([
        "/nologo",
        "/std:c11",
        "/O2",
        "/MT",
        "/DLITE_TEST",
        "/c",
        "/Fo.lite/main/collision.obj",
        "/I",
    ])
    .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime"))
    .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/v04_language/collision.c"));
    case.run(&mut cl, 0);
    case.relink(&["collision.obj"]);
    case.balanced("relinked.exe", 42, "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a08_order_survives_remove_reinsert_growth_clear_and_moving_holes() {
    let case = Case::new(collections::ORDERED);
    case.build(&["table", "io"]);
    case.balanced(
        "main.exe",
        42,
        concat!(
            "1 A1\n2 B2\n3 C3\n4 D4\n1\n2\n3\n4\n",
            "3 c3\n1 a1\n2 b2\n3\n1\n2\n-2 -1 0\n-1 -2\n"
        ),
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a08_insert_view_owns_miss_and_evaluates_candidate_on_hit() {
    let case = Case::new(collections::VIEWS);
    case.build(&["table"]);
    case.balanced("main.exe", 42, "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a08_missing_reads_updates_and_dynamic_duplicates_fail_at_the_operation() {
    let case = Case::new(include_str!("contracts.lite"));
    case.build(&["args", "list", "table"]);
    for (mode, line) in [3, 4, 5, 7, 8, 10, 14].into_iter().enumerate() {
        let mut cmd = case.program("main.exe");
        cmd.args(std::iter::repeat_n("x", mode));
        let (out, err) = case.run(&mut cmd, 1);
        assert!(out.is_empty());
        let reason = if matches!(mode, 2 | 5 | 6) {
            "duplicate"
        } else {
            "missing"
        };
        let column = err
            .split_once(&format!("main.lite:{line}:"))
            .and_then(|(_, s)| s.split(':').next()?.parse::<usize>().ok());
        assert!(
            column.is_some_and(|n| n > 0) && err.contains(reason),
            "mode={mode}: {err}"
        );
    }
    let (out, err) = case.run(case.program("main.exe").args(["x"; 7]), 42);
    assert!(out.is_empty());
    allocations(&err);
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a09_spread_sources_keys_values_and_repeated_elements_run_once_in_order() {
    let case = Case::new(collections::SPREAD);
    case.build(&["io", "list", "table"]);
    case.balanced(
        "main.exe",
        42,
        concat!(
            "step0\nstep40\nlist\nstep70\n0\n20\n30\n40\n50\n60\n70\n",
            "-\nstep5\nops\n%\nstep20\n- 5\n+ 11\n* 20\n% 20\n/ 30\n",
            "words\nreturn\nlet\nlet\nvar\nreturn\nif\n"
        ),
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a09_failed_spread_partial_nested_values_and_move_before_later_failure() {
    let case = Case::new(collections::CLEANUP);
    case.build(&["io", "list", "table"]);
    case.balanced(
        "main.exe",
        42,
        concat!(
            "part1\npart2\nfail part2\n",
            "part1\npart2\npart3\nfail part3\n",
            "part1\npart2\npart3\npart4\npart5\nfail part5\n",
            "part1\npart2\npart3\npart4\npart5\npart6\nfail part6\n",
            "part1\npart2\npart3\npart4\npart5\npart6\npart7\npart8\nfail part8\n",
            "part1\npart2\npart3\npart4\npart5\npart6\npart7\npart8\npart8\nok 6\n"
        ),
    );
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a09_borrow_copy_snapshot_and_transfer_costs_are_distinguishable() {
    // Two list values enter the table, one is removed. Only the snapshot
    // retains the remaining list again. An immutable copy shares its table.
    for (snapshot, retains, releases) in [(false, 2, 4), (true, 3, 5)] {
        let mut src = include_str!("cost.lite").to_string();
        if snapshot {
            src = src.replace(
                "Dictionary<string, List<int>>.From(move items)",
                "items.ToDictionary()",
            );
        }
        let case = Case::new(&src);
        case.build(&["list", "table"]);
        let ir = fs::read_to_string(case.0.join(".lite/main/program.ll")).unwrap();
        let copies = ir
            .lines()
            .filter(|line| line.contains("call ") && line.contains("@lite_table_copy("))
            .count();
        assert_eq!(copies, usize::from(snapshot));
        let (out, log) = case.run(
            case.program("main.exe")
                .env("LITE_TEST_LIST", "1")
                .env("LITE_TEST_COPIES", "1"),
            42,
        );
        assert!(out.is_empty());
        let mut lines = log.lines();
        assert_eq!(lines.next(), Some("lite:copy bytes=0"), "{log}");
        assert_eq!(
            lines.next().unwrap(),
            format!("lite:list copies=0 retains={retains} releases={releases}"),
            "{log}"
        );
        // Two lists (handle + storage), two tables (handle + entries +
        // index), and one extra table only on the snapshot path.
        assert_eq!(
            allocations(lines.next().unwrap()),
            if snapshot { 13 } else { 10 }
        );
        assert_eq!(lines.next(), None);
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_same_algorithm_links_only_the_selected_provider() {
    for (entry, types) in [
        ("FromMemory", &["Memory"][..]),
        ("FromDisk", &["Disk"][..]),
        ("Both", &["Disk", "Memory"][..]),
    ] {
        let case = effects::provider(entry);
        let disk = types.contains(&"Disk");
        let report = case.build(if disk { &["fs"] } else { &[] });
        instances(&report, "Load", types);
        instances(&report, "Consume", types);
        assert_eq!(
            report["effects"],
            if disk { json!(["fs.read"]) } else { json!([]) }
        );
        for item in report["instances"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["declaration"] == "Load" || item["declaration"] == "Consume")
        {
            let expected = if item["type_arguments"][0] == "Disk" {
                json!(["fs.read"])
            } else {
                json!([])
            };
            assert_eq!(item["effects"], expected, "{item}");
            assert_eq!(item["requires_gc"], false);
        }
        case.relink(if disk { &["fs.obj", "list.obj"] } else { &[] });
        for exe in ["main.exe", "relinked.exe"] {
            case.balanced(exe, if disk { 31 } else { 42 }, "");
        }
        case.write("input.txt", "中!");
        for exe in ["main.exe", "relinked.exe"] {
            case.balanced(exe, 42, "");
        }
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn a11_only_the_heap_instance_links_gc_and_reclaims_its_cycle() {
    let pure = Case::new(&effects::GC.replace("Heap(40)", "Pure(42)"));
    let report = pure.build(&[]);
    instances(&report, "Call", &["Pure"]);
    pure.balanced("main.exe", 42, "");

    let heap = Case::new(effects::GC);
    let report = heap.build(&["gc"]);
    instances(&report, "Call", &["Heap"]);
    let (out, err) = heap.run(&mut heap.program("main.exe"), 42);
    assert!(
        out.is_empty() && err.contains("lite:gc live=2") && err.contains("lite:gc live=0"),
        "{err}"
    );
    assert!(allocations(err.lines().last().unwrap()) > 0);
}
