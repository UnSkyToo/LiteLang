//! Run with cargo test --test native -- --ignored on Windows x64 with LLVM and MSVC.
#![cfg(all(windows, target_arch = "x86_64"))]

mod common;

use common::{Case, example, run};
use std::fs;
use std::process::Command;

impl Case {
    fn build(&self, options: &[&str], gc: bool) -> String {
        let output = run(self.command("build").args(options).arg("--json"), 0);
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(status["version"], 1);
        assert_eq!(status["ok"], true);
        assert_eq!(status["requires_gc"], gc);
        assert_eq!(status["output"], format!("{}.exe", self.name));
        let dir = self.dir.join(".lite").join(&self.name);
        let ir = fs::read_to_string(dir.join("program.ll")).unwrap();
        assert!(ir.contains("target triple = \"x86_64-pc-windows-msvc\""));
        assert!(ir.contains("define i32 @main("));
        assert!(dir.join("program.obj").metadata().unwrap().len() > 0);
        let bytes = fs::read(dir.join("program.map")).unwrap();
        let map = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        assert!(map.contains("program.obj"));
        assert_eq!(dir.join("gc.obj").is_file(), gc);
        assert_eq!(map.contains("gc.obj"), gc);
        assert_eq!(map.contains("lite_gc_"), gc);
        if gc {
            for call in [
                "ptr @lite_gc_alloc(",
                "void @lite_gc_push(",
                "void @lite_gc_pop(",
            ] {
                assert!(ir.contains(&format!("call {call}")), "missing {call}");
            }
        } else {
            assert!(!ir.contains("lite_gc_") && !ir.contains("%Root"));
        }
        let probe = options.contains(&"--test-runtime");
        assert_eq!(ir.contains("@lite_report("), probe);
        assert_eq!(ir.contains("@lite_gc_probe("), probe && gc);
        ir
    }

    fn execute(&self, code: i32, stdout: &str) -> String {
        let mut command = Command::new(self.dir.join(format!("{}.exe", self.name)));
        let out = run(command.current_dir(&self.dir), code);
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n"),
            stdout
        );
        String::from_utf8(out.stderr).unwrap()
    }
}

// The live allocation count is sampled before exit. A zero without any
// allocations would not prove that the resource-bearing paths ran.
fn check_probes(stderr: &str) -> Vec<usize> {
    let mut lines = stderr.lines();
    let last = lines.next_back().expect("missing allocation probe");
    let calls = last
        .strip_prefix("lite:alloc calls=")
        .and_then(|s| s.strip_suffix(" live=0"))
        .unwrap_or_else(|| panic!("unexpected allocation report: {stderr}"));
    assert!(calls.parse::<usize>().unwrap() > 0);
    lines
        .map(|s| s.strip_prefix("lite:gc live=").unwrap().parse().unwrap())
        .collect()
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn add_returns_the_function_result() {
    let case = Case::new("add", &example("add"));
    case.build(&[], false);
    assert_eq!(case.execute(42, ""), "");
    // A neighbouring manifest and a second entry cannot opt a file into project mode.
    fs::write(case.dir.join("lite.toml"), "[invalid").unwrap();
    fs::write(case.dir.join("other.lite"), "int Main() { return 1; }").unwrap();
    case.build(&["--no-gc"], false);
    assert_eq!(case.execute(42, ""), "");
    let dir = case.dir.join(".lite/add");
    let map =
        String::from_utf8_lossy(&fs::read(dir.join("program.map")).unwrap()).to_ascii_lowercase();
    for object in [
        "args.obj",
        "fs.obj",
        "table.obj",
        "list.obj",
        "io.obj",
        "gc.obj",
    ] {
        assert!(!dir.join(object).exists(), "{object}");
        assert!(
            !map.split_whitespace().any(|item| item == object),
            "{object}"
        );
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn loop_transfer_keeps_the_outer_builder_live_and_releases_both() {
    let source = r#"
        void Take(move StringBuilder b) { print(string.From(move b)); }
        int Main() {
            var b = StringBuilder();
            b.Append("outer");
            var i = 0;
            while (i < 2) {
                var inner = StringBuilder();
                inner.Append("inner");
                Take(move inner);
                i += 1;
            }
            b.Append("!");
            print(string.From(move b));
            return 0;
        }
    "#;
    // Measure the outer owner alone, then two iterations with a fresh owner each.
    for (limit, expected) in [(0, "outer!\n"), (2, "inner\ninner\nouter!\n")] {
        let case = Case::new("owners", &source.replace("i < 2", &format!("i < {limit}")));
        case.build(&["--no-gc", "--test-runtime"], false);
        let stderr = case.execute(0, expected);
        assert!(check_probes(&stderr).is_empty());
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn migrated_equality_compares_the_origin_tag_and_active_payload() {
    let case = Case::new(
        "equality",
        "type SymbolId { int Domain; int Index; }
         enum K { One, Two(int) }
         int Main() {
             let eq = K.One == K.One;
             if (!eq || K.One == K.Two(0) || K.Two(1) == K.Two(2)) { return 1; }
             if (Some(K.Two(42)) != Some(K.Two(42))) { return 2; }
             if (SymbolId(1, 0) == SymbolId(2, 0)) { return 3; }
             if (SymbolId(1, 0) == SymbolId(1, 0)) { return 42; }
             return 0;
         }",
    );
    case.build(&["--no-gc"], false);
    assert_eq!(case.execute(42, ""), "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn player_snapshot_agrees_in_both_modes() {
    for options in [&[][..], &["--no-gc"]] {
        let case = Case::new("player", &example("player"));
        case.build(options, false);
        assert_eq!(case.execute(0, "阿青 100 -> 90\n"), "");
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn builder_transfers_storage_and_releases_the_result() {
    let case = Case::new("builder", &example("builder"));
    case.build(&["--no-gc", "--test-runtime"], false);
    let stderr = case.execute(0, "LiteLang\n");
    assert!(check_probes(&stderr).is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn short_circuit_move_only_on_an_early_return() {
    let case = Case::new(
        "short_move",
        r#"
        bool Consume(move StringBuilder b) {
            print(string.From(move b));
            return false;
        }
        void Visit(bool take) {
            var b = StringBuilder();
            b.Append("a");
            if (take && (Consume(move b) || true)) { return; }
            b.Append("b");
            print(string.From(move b));
        }
        int Main() { Visit(true); Visit(false); return 0; }
        "#,
    );
    case.build(&["--no-gc", "--test-runtime"], false);
    let stderr = case.execute(0, "a\nab\n");
    assert!(check_probes(&stderr).is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn rebuilding_the_same_source_removes_a_previous_gc_dependency() {
    let cycle = example("cycle");
    let case = Case::new("again", &cycle);
    case.build(&[], true);
    let unused = cycle.replace("    MakeCycle();", "");
    fs::write(case.dir.join("again.lite"), unused).unwrap();
    let ir = case.build(&["--no-gc"], false);
    assert!(!ir.contains("MakeCycle"));
    assert!(!case.dir.join(".lite/again/gc.c").exists());
    assert_eq!(case.execute(0, ""), "");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn independent_values_with_updates_and_early_returns_balance_resources() {
    let case = Case::new(
        "values",
        r#"
        type Point { int X; string Label; }
        mutable type Player {
            mut int HP;
            mut Point Position;
            mut void Damage(int amount) { this.HP -= amount; }
        }
        void Hit(mut Player p) { p.Damage(10); }
        void Forward(mut Player p) { Hit(mut p); }

        string Label(bool finish) {
            var b = StringBuilder();
            b.Append("中");
            if (finish) { return string.From(move b); }
            return "A" + "B";
        }
        int Main() {
            let a = Player(100, Point(1, Label(false)));
            var b = a;
            Forward(mut b);
            b.Position = b.Position with { X = 9, Label = Label(true) };
            print($"{a.HP} {a.Position.X} {a.Position.Label}");
            print($"{b.HP} {b.Position.X} {b.Position.Label}");
            var i = 0;
            var text = "";
            while (i < 3) {
                var tmp = StringBuilder();
                tmp.Append($"{i}");
                text = text + string.From(move tmp);
                i += 1;
            }
            print(text);
            return 0;
        }
    "#,
    );
    case.build(&["--test-runtime", "--no-gc"], false);
    let stderr = case.execute(0, "100 1 AB\n90 9 中\n012\n");
    assert!(check_probes(&stderr).is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn utf8_content_short_circuit_and_left_to_right_evaluation() {
    let case = Case::new(
        "expressions",
        r#"
        int Trace(int x) { print($"{x}"); return x; }
        int Pair(int a, int b) { return a * 10 + b; }
        bool Fail(int x) { return 1 / x == 0; }
        int Main() {
            let s = "A中" + "👩‍💻";
            let same = s == "A中👩‍💻";
            let different = "é" != "é" && "A" != "a";
            print($"{s.ByteLength} {s.RuneCount()} {same} {different}");
            if (false && Fail(0) || !true) { return 1; }
            if (true || Fail(0)) {
                print($"{-7 / 3} {-7 % 3} {1 + 2 * 3}");
                return Pair(Trace(4), Trace(2));
            }
            return 2;
        }
    "#,
    );
    case.build(&["--no-gc", "--test-runtime"], false);
    let stderr = case.execute(42, "15 5 true true\n-2 -1 7\n4\n2\n");
    assert!(check_probes(&stderr).is_empty());
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn invalid_dynamic_arithmetic_stops_at_the_expression() {
    for (expr, arg, error) in [
        ("x + 1", "2147483647", "integer overflow"),
        ("x / -1", "-2147483648", "integer overflow"),
        ("1 / x", "0", "division by zero"),
    ] {
        let case = Case::new(
            "arithmetic",
            &format!(
                "int Eval(int x) {{\n    return {expr};\n}}\nint Main() {{ return Eval({arg}); }}"
            ),
        );
        case.build(&["--no-gc"], false);
        let stderr = case.execute(1, "");
        assert!(
            stderr.contains("lite: 2:") && stderr.contains(error),
            "{expr}: {stderr}"
        );
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn cycles_survive_with_roots_and_are_reclaimed_after_return() {
    let case = Case::new("cycle", &example("cycle"));
    case.build(&[], true);
    assert_eq!(case.execute(0, ""), "");
    case.build(&["--test-runtime"], true);
    let stderr = case.execute(0, "");
    let samples = check_probes(&stderr);
    assert!(samples.contains(&2), "{stderr}");
    assert_eq!(samples.last(), Some(&0), "{stderr}");
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn unreachable_gc_code_is_absent_from_ir_and_link_map() {
    let source = example("cycle").replace("    MakeCycle();", "");
    for options in [&[][..], &["--no-gc"]] {
        let case = Case::new("unused", &source);
        let ir = case.build(options, false);
        assert!(!ir.contains("MakeCycle"));
        assert_eq!(case.execute(0, ""), "");
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn nested_allocations_preserve_temporaries_fields_and_nullable_views() {
    // --test-runtime collects before each shared allocation. The first child
    // starts as an argument temporary, then survives via a field, and finally
    // only via the view after the parent link is cleared.
    let case = Case::new(
        "roots",
        r#"
        type Label { bool Active; string Text; }
        mutable type Node {
            mut int Id;
            Label Data;
            mut Shared<Node>? Next;
            mut Shared<Node>? Other;
        }
        int Main() {
            var parent = shared Node(1, Label(true, "p" + "1"),
                shared Node(2, Label(true, "c" + "2"), null, null),
                shared Node(3, Label(true, "c" + "3"), null, null));
            let reader = parent;
            var writer = parent;
            writer.Id = 9;
            print($"{reader.Id} {reader.Data.Text}");
            parent.Other = shared Node(4, Label(false, "c" + "4"), null, null);
            if (let child = parent.Next) {
                parent.Next = null;
                parent.Other = shared Node(5, Label(false, "c" + "5"), parent, null);
                print($"{child.Id} {child.Data.Text}");
            }
            if (let other = parent.Other) { print(other.Data.Text); }
            if (let empty = parent.Next) { return 1; }
            if (parent.Next != null || null == parent.Other) { return 2; }
            return 0;
        }
    "#,
    );
    case.build(&["--test-runtime"], true);
    let stderr = case.execute(0, "9 p1\n2 c2\nc5\n");
    let samples = check_probes(&stderr);
    assert_eq!(samples.first(), Some(&2), "{stderr}");
    assert_eq!(samples.last(), Some(&0), "{stderr}");
}
