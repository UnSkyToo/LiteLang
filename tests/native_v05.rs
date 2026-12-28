//! Windows x64 execution and LLVM checks for v0.5.0 (A12–A17).
#![cfg(all(windows, target_arch = "x86_64"))]

use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Run {
    ir: String,
    report: Value,
    allocations: usize,
}

fn integration_cases() -> Vec<(String, String, Option<i32>)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/checker/integration");
    let cases: Value =
        serde_json::from_slice(include_bytes!("checker/integration/intent.json")).unwrap();
    let cases = cases.as_object().unwrap();
    assert_eq!(cases.len(), 28);
    cases
        .iter()
        .map(|(name, intent)| {
            let input = fs::read_to_string(folder.join(format!("{name}.lite"))).unwrap();
            let code = intent["exit"].as_i64().map(|n| i32::try_from(n).unwrap());
            assert_eq!(intent["check"], u8::from(code.is_none()));
            (name.clone(), input, code)
        })
        .collect()
}

#[test]
fn independent_growth_is_visible_on_an_invalid_target() {
    let text =
        "int Grow<T>(T x){return Grow([x]);} int Main(){return Grow(1);} int Bad(){return false;}";
    let ds = lite::check(text, true).unwrap_err();
    assert_eq!(
        ds.iter().map(|d| d.code).collect::<Vec<_>>(),
        ["E1003", "E0104"]
    );
    assert_eq!(ds[0].primary.start, text.find("Grow([").unwrap());
}

#[test]
fn independent_combinations_keep_their_root_diagnostics() {
    for (name, input, code) in integration_cases() {
        let result = lite::check(&input, true);
        assert_eq!(result.is_ok(), code.is_some(), "{name}: {:?}", result.err());
        let expected: &[(&str, usize)] = match name.as_str() {
            "noInfer" => &[("E1101", 25)],
            "noEscalation" => &[("E0202", 132)],
            "readOnlyMismatch" => &[("E1502", 106), ("E1502", 205)],
            _ => continue,
        };
        let errors = result.unwrap_err();
        assert_eq!(
            errors
                .iter()
                .map(|d| (d.code, d.primary.start))
                .collect::<Vec<_>>(),
            expected,
            "{name}"
        );
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn independent_combinations_execute_with_no_live_blocks() {
    let mut runs = 0;
    for (name, input, code) in integration_cases() {
        if let Some(exit) = code {
            execute(&name, &input, false, exit, "");
            runs += 1;
        }
    }
    assert_eq!(runs, 15);
}

fn execute(name: &str, source: &str, gc: bool, code: i32, stdout: &str) -> Run {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/v05/native");
    fs::create_dir_all(&root).unwrap();
    let dir = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{name}-{}-{id}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => break path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("{e}"),
        }
    };
    fs::write(dir.join("main.lite"), source).unwrap();
    let mut build = Command::new(env!("CARGO_BIN_EXE_lite"));
    build
        .current_dir(&dir)
        .args(["build", "main.lite", "--test-runtime", "--json"]);
    if !gc {
        build.arg("--no-gc");
    }
    let output = build.output().unwrap();
    assert!(output.status.success(), "{dir:?}: {output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["requires_gc"], gc);
    let artifacts = dir.join(".lite/main");
    let ir = fs::read_to_string(artifacts.join("program.ll")).unwrap();
    assert_eq!(ir.contains("@lite_gc_"), gc);
    assert_eq!(artifacts.join("gc.obj").exists(), gc);
    let map = fs::read(artifacts.join("program.map")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&map)
            .to_ascii_lowercase()
            .contains("gc.obj"),
        gc
    );
    let run = Command::new(dir.join("main.exe"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(code), "{dir:?}: {run:?}");
    assert_eq!(
        String::from_utf8(run.stdout).unwrap().replace("\r\n", "\n"),
        stdout
    );
    let stderr = String::from_utf8(run.stderr).unwrap();
    let mut lines = stderr.lines();
    let allocations = lines
        .next_back()
        .and_then(|s| s.strip_prefix("lite:alloc calls="))
        .and_then(|s| s.strip_suffix(" live=0"))
        .unwrap_or_else(|| panic!("{dir:?}: {stderr}"))
        .parse()
        .unwrap();
    if gc {
        assert_eq!(lines.next_back(), Some("lite:gc live=0"));
    } else {
        assert_eq!(lines.next(), None);
    }
    fs::remove_dir_all(dir).unwrap();
    Run {
        ir,
        report,
        allocations,
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn reinitialize_split_and_reserve() {
    let run = execute(
        "ownership",
        r#"
        unique mutable type Buffers { mut ListBuilder<int> Items; mut StringBuilder Scratch; }
        void Update(mut ListBuilder<int> xs, mut StringBuilder text) {
            xs.Add(xs.Count);
            text.Append("ok");
        }
        bool Consume(move Buffers b) { return b.Items.Count == 2; }
        Buffers Start() { return Buffers(ListBuilder<int>(), StringBuilder()); }
        int Main() {
            var b = Start();
            foreach (let x in [20, 41, 99]) {
                b.Items.Add(x);
                Update(mut b.Items, mut b.Scratch);
                if (x == 20) {
                    Consume(move b);
                    b = Start();
                    continue;
                }
                break;
            }
            false && Consume(move b);
            let Buffers { Items: xs, Scratch: _ } = move b;
            return xs[0] + xs[1];
        }
    "#,
        false,
        42,
        "",
    );
    assert!(run.allocations > 0);
    let update = run
        .ir
        .split_once("define internal void @F.Update(")
        .unwrap()
        .1;
    let (before, _) = update.split_once("call void @lite_list_add(").unwrap();
    assert_eq!(before.matches("call i32 @lite_list_count(").count(), 1);
    assert!(!before.contains("@lite_list_copy("));
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn plain_values_return_assign_shadow_and_promote() {
    let run = execute(
        "values",
        r#"
        int Next(int x) { return x + 1000; }
        T Id<T>(T x) { return x; }
        fn(int) -> int Make() { return x => x + 1; }
        type Box<T> { T Item; T Get() { return this.Item; } }
        Box<int> Wrap(int x) { return Box<int>(x); }
        int Apply(fn(int) -> int f, int n) { return f(n); }
        int Main() {
            let box = Box<byte>(b'!');
            var x: int = box.Get();
            x += 300;
            var Next: fn(int) -> int = Id<int>;
            let first = Next(x);
            Next = Make();
            let wrap = Wrap;
            let result = wrap(Apply(Next, first));
            return result.Item - 292;
        }
    "#,
        false,
        42,
        "",
    );
    assert_eq!(run.allocations, 0);
    assert!(run.ir.contains("zext i8"));
    assert!(run.ir.contains("call void %"));
    assert!(run.ir.contains("ret %Callback"));
    assert!(!run.ir.contains("@F.Next("));
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn borrowed_environments_forward_and_observe_writes() {
    let run = execute(
        "borrow",
        r#"
        void Twice(borrow mut fn(int) -> void visit) { visit(20); visit(22); }
        void Forward(borrow mut fn(int) -> void visit) { Twice(visit); }
        void Skip(borrow mut fn(int) -> void visit) {}
        mutable type Counter { mut int Value; }
        void Modify(borrow fn(mut Counter) -> void visit, mut Counter n) { visit(mut n); }
        int Sum(int limit) {
            var total = 0;
            Skip([mut total] (x) => { total = 999; });
            Forward([limit, mut total] (x) => {
                if (x >= limit) { total += x; }
            });
            var counter = Counter(total);
            Modify((mut n) => { n.Value += 1; }, mut counter);
            return counter.Value;
        }
        int Main() {
            if (Sum(23) != 1) { return 1; }
            return Sum(20) - 1;
        }
    "#,
        false,
        42,
        "",
    );
    assert_eq!(run.allocations, 0);
    assert!(run.ir.contains("alloca [2 x ptr]"));
    assert!(run.ir.contains("getelementptr ptr, ptr %env, i32 1"));
}

const BATCH: &str = r#"
    interface Sink<T> { mut void Report(T item); }
    mutable type Total : Sink<int> {
        mut int Sum;
        pub mut void Report(int item) { this.Sum += item; }
    }
    type Batch<T> {
        List<T> Items;
        void ReportTo<borrow S>(mut S sink, borrow fn(T) -> bool include)
            where S : Sink<T>
        {
            foreach (let item in this.Items) {
                if (include(item)) { sink.Report(item); }
            }
        }
    }
    int Main() {
        let values: List<int> = [1, 20, 22];
        let limit = 20;
        let batch = Batch<int>(values);
        var total = Total(0);
        batch.ReportTo(mut total, [limit] (x) => x >= limit);
        return total.Sum;
    }
"#;

#[test]
#[ignore = "requires LLVM and MSVC"]
fn generic_sink_specialization_and_predicate() {
    for (source, expected) in [(BATCH.to_owned(), 42), (BATCH.replace(">=", ">"), 22)] {
        let run = execute("batch", &source, false, expected, "");
        let instances = run.report["instances"].as_array().unwrap();
        let methods = instances
            .iter()
            .filter(|i| i["declaration"] == "Batch.ReportTo")
            .collect::<Vec<_>>();
        assert_eq!(methods.len(), 1);
        assert_eq!(
            methods[0]["owner_type_arguments"],
            serde_json::json!(["int"])
        );
        assert_eq!(
            methods[0]["function_type_arguments"],
            serde_json::json!(["Total"])
        );
        assert_eq!(run.ir.matches("call void @F.Total.Report(").count(), 1);
        assert_eq!(run.ir.matches("call i1 %").count(), 1);
        assert_eq!(run.allocations, 2);
    }
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn generic_read_and_write_visitors_only_allocate_the_list() {
    let source = r#"
        int Count<T>(ListView<T> items, borrow fn(T) -> bool test) {
            var count = 0;
            foreach (let item in items) {
                if (test(item)) { count += 1; }
            }
            return count;
        }
        void Each<T>(ListView<T> items, borrow mut fn(T) -> void visit) {
            foreach (let item in items) { visit(item); }
        }
        int Main() {
            let values = [1, 20, 22];
            let limit = 20;
            let count = Count(values[..], [limit] (x) => x >= limit);
            var total = 0;
            Each(values[..], [limit, mut total] (x) => {
                if (x >= limit) { total += x; }
            });
            if (count != 2) { return 1; }
            return total;
        }
    "#;
    let run = execute("visitors", source, false, 42, "");
    assert_eq!(run.allocations, 2);
    assert!(run.ir.contains("call i1 %"));
    assert!(run.ir.contains("call void %"));
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn one_lambda_uses_each_methods_concrete_capture_type() {
    let run = execute(
        "captures",
        r#"
        T Call<T>(borrow fn() -> T get) { return get(); }
        type Box<T> {
            T Item;
            U Read<U>(U value) { return Call<U>([value] () => value); }
        }
        int Main() {
            let box = Box<int>(42);
            let text = box.Read<string>("hello" + "!");
            let n = box.Read<int>(42);
            if (text == "hello!") { return n; }
            return 0;
        }
        "#,
        false,
        42,
        "",
    );
    assert_eq!(run.allocations, 1);
    assert!(run.ir.contains("call ptr %"));
    assert!(run.ir.contains("call i32 %"));
    // Returning the captured string must retain it, while the environment
    // itself is borrowed and must not release either captured parameter.
    let capture = run
        .ir
        .split_once("define internal ptr @F.$lambda$")
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0;
    assert_eq!(capture.matches("call void @lite_retain(").count(), 1);
    assert!(!capture.contains("@lite_release("));
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn callback_propagation_cancels_append_and_preserves_prior_writes() {
    let run = execute(
        "propagate",
        r#"
        enum Fault { Stop(string) }
        string Fail() throws Fault { throw Fault.Stop("stop" + "!"); }
        void Call(borrow mut fn() -> void throws Fault action) throws Fault {
            action()?;
        }
        int Main() {
            var items = ListBuilder<string>();
            var writes = 0;
            match (Call([mut items, mut writes] () => {
                writes += 1;
                items.Add("a" + "b");
                items.Add(Fail()?);
                writes += 10;
            })) {
                Ok => { return 1; }
                Err(e) => { match (e) { Fault.Stop(s) => { print(s); } } }
            }
            items.Add("after");
            print(items[0]);
            print(items[1]);
            return writes * 40 + items.Count;
        }
    "#,
        false,
        42,
        "stop!\nab\nafter\n",
    );
    assert!(run.allocations > 0);
    assert!(run.ir.contains("call i32 %"));
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn failure_before_and_after_indirect_handoff() {
    let run = execute(
        "handoff",
        r#"
        enum Fault { Argument, Callee }
        int Step(int mode) throws Fault {
            print("step");
            if (mode == 1) { throw Fault.Argument; }
            return 2;
        }
        int Run(int mode, borrow mut fn(move ListBuilder<int>, int, int) -> int throws Fault take)
            throws Fault {
            var b = ListBuilder<int>();
            b.Add(40);
            return take(move b, Step(mode)?, mode)?;
        }
        int Main() {
            var called = 0;
            foreach (let mode in [0, 1, 2]) {
                match (Run(mode, [mut called] (move b, x, n) => {
                    called += 1;
                    print("take");
                    if (n == 2) { throw Fault.Callee; }
                    return b[0] + x;
                })) {
                    Ok(value) => { print($"{value}"); }
                    Err(error) => {
                        match (error) {
                            Fault.Argument => { print("argument"); }
                            Fault.Callee => { print("callee"); }
                        }
                    }
                }
            }
            return called;
        }
    "#,
        false,
        2,
        "step\ntake\n42\nstep\nargument\nstep\ntake\ncallee\n",
    );
    assert_eq!(run.allocations, 11);
    let body = run
        .ir
        .split_once("define internal i32 @F.Run(")
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0;
    let (step, rest) = body.split_once("call i32 @F.Step(").unwrap();
    assert!(step.contains("store ptr null"));
    let (failure, success) = rest.split_once("ret i32 0").unwrap();
    // A staged owner plus its nulled source before handoff. After handoff
    // only the nulled source is still the caller's responsibility.
    assert_eq!(failure.matches("call void @lite_list_release(").count(), 2);
    let failure = success
        .split_once("call i32 %")
        .unwrap()
        .1
        .split_once("ret i32 0")
        .unwrap()
        .0;
    assert_eq!(failure.matches("call void @lite_list_release(").count(), 1);
}

#[test]
#[ignore = "requires LLVM and MSVC"]
fn address_only_and_called_effects() {
    let run = execute(
        "address",
        r#"
        void Log() { print("unexpected"); }
        void Ignore(fn() -> void f) {}
        int Main() { Ignore(Log); return 42; }
    "#,
        false,
        42,
        "",
    );
    assert!(run.ir.contains("define internal void @F.Log("));
    assert!(run.ir.contains("call void @lite_print("));
    let log = run.report["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["declaration"] == "Log")
        .unwrap();
    assert_eq!(log["called"], false);
    let retained = r#"
        mutable type Node { int Value; }
        void Make() { let n = shared Node(42); }
        void Skip(fn() -> void callback) {}
        int Main() { Skip(Make); return 42; }
    "#;
    let run = execute("retained", retained, true, 42, "");
    assert_eq!(run.allocations, 0);
    let make = run.report["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["declaration"] == "Make")
        .unwrap();
    assert_eq!(make["called"], false);
    assert!(
        lite::check(retained, true)
            .unwrap_err()
            .iter()
            .any(|d| d.code == "E0501")
    );
    let source = r#"
        mutable type Node { int Id; mut Shared<Node>? Next; }
        int Cycle() {
            var a = shared Node(20, null);
            var b = shared Node(22, null);
            a.Next = b;
            b.Next = a;
            return a.Id + b.Id;
        }
        int Call(fn() -> int f) { return f(); }
        int Main() { return Call(Cycle); }
    "#;
    let run = execute("gc", source, true, 42, "");
    assert!(run.ir.contains("call ptr @lite_gc_alloc("));
    assert!(
        lite::check(source, true)
            .unwrap_err()
            .iter()
            .any(|d| d.code == "E0501")
    );
}
