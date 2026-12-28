use super::emit;
use crate::{graph::Dependencies, parser, sema};

fn compile(source: &str, test: bool) -> String {
    let program = parser::parse(source).unwrap();
    let facts = sema::check(&program).unwrap();
    let deps = Dependencies::analyze(&facts);
    emit(&program, &facts, &deps.reachable, source, test).unwrap()
}

fn concrete_ir(source: &str) -> String {
    let checked = crate::check(source, false).unwrap();
    let plan = &checked.native;
    super::emit_project(
        &plan.program,
        &plan.facts,
        &plan.reachable,
        &checked.sources,
        true,
        !checked.deps.io("Main").is_empty(),
    )
    .unwrap()
}

fn body<'a>(ir: &'a str, signature: &str) -> &'a str {
    ir.split_once(signature)
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0
}

#[test]
fn nullable_local_without_allocations_needs_no_gc_roots() {
    let ir = concrete_ir(
        "mutable type Node { int Value; }
         int Main() {
             let root: Shared<Node>? = null;
             if (let node = root) { return node.Value; }
             return 42;
         }",
    );
    assert!(!ir.contains("lite_gc_") && !ir.contains("%Root"));
}

#[test]
fn callback_callee_precedes_nested_arguments_and_runs_once() {
    let ir = concrete_ir(
        r#"
        int Increment(int x) { return x + 1; }
        fn(int) -> int Choose() { return Increment; }
        byte Input() { return b')'; }
        int Main() { return Choose()(Input()) + Increment(0) - 1; }
        "#,
    );
    let main = body(&ir, "define internal i32 @F.Main(");
    assert_eq!(main.matches("call %Callback @F.Choose(").count(), 1);
    assert_eq!(main.matches("call i8 @F.Input(").count(), 1);
    let (callee, rest) = main.split_once("call i8 @F.Input(").unwrap();
    assert!(callee.contains("extractvalue %Callback"));
    let (widen, direct) = rest.split_once("call i32 %").unwrap();
    assert!(widen.contains("zext i8"));
    assert!(direct.contains("call i32 @F.Increment(ptr null, ptr "));
    assert!(!ir.contains("@lite_gc_"));
}

#[test]
fn callback_failure_unwinds_partial_list_before_pending_move() {
    let ir = concrete_ir(
        r#"
        enum Fault { Stop }
        string Stop() throws Fault { throw Fault.Stop; }
        void Take(move StringBuilder b, List<string> parts) {}
        void Run(fn(move StringBuilder, List<string>) -> void take) throws Fault {
            var b = StringBuilder();
            take(move b, ["first" + "!", Stop()?]);
        }
        int Main() { return match (Run(Take)) { Ok => 0, Err(_) => 42 }; }
        "#,
    );
    let run = body(&ir, "define internal i32 @F.Run(");
    let (staged, rest) = run.split_once("call i32 @F.Stop(").unwrap();
    assert!(staged.contains("store ptr null"));
    assert!(staged.contains("call void @lite_list_add("));
    let (failure, success) = rest.split_once("ret i32 0").unwrap();
    let (prefix, drops) = failure.split_once("call void @lite_list_release(").unwrap();
    assert!(!prefix.contains("@lite_drop("));
    assert_eq!(drops.matches("call void @lite_drop(").count(), 2);
    assert!(!failure.contains("call void %"));
    assert_eq!(success.matches("call void %").count(), 1);
    assert_eq!(success.matches("call void @lite_drop(").count(), 1);
}

#[test]
fn generic_method_deduplicates_owner_and_method_arguments() {
    let ir = concrete_ir(
        r#"
        type Pair<T,U> { T Left; U Right; }
        type Box<T> {
            T Item;
            Pair<T,U> Attach<U>(U other) { return Pair<T,U>(this.Item, other); }
        }
        int Main() {
            let b = Box<string>("abc");
            let one = b.Attach(20);
            let two = b.Attach<int>(22);
            let text = b.Attach<string>("xyz");
            if (text.Right != "xyz") { return 1; }
            return one.Right + two.Right;
        }
        "#,
    );
    let methods = ir
        .lines()
        .filter(|line| line.starts_with("define internal void @F.Box") && line.contains(".Attach"))
        .collect::<Vec<_>>();
    assert_eq!(methods.len(), 2, "{methods:?}");
    let main = body(&ir, "define internal i32 @F.Main(");
    assert_eq!(main.matches(".Attach").count(), 3);
}

#[test]
fn wide_entry_owns_arguments_only_for_the_main_call() {
    let ir = concrete_ir("int Main(List<string> args) { return args.Count; }");
    let entry = body(&ir, "define i32 @wmain(i32 %argc, ptr %argv)");
    let (before, after) = entry.split_once("call i32 @F.Main(ptr ").unwrap();
    assert_eq!(before.matches("call ptr @lite_args(").count(), 1);
    assert_eq!(after.matches("call void @lite_list_release(").count(), 1);
    assert!(!ir.contains("@lite_fs_") && !ir.contains("@lite_table_"));

    let plain = concrete_ir("import std.env; int Main() { return 42; }");
    assert!(plain.contains("define i32 @main()"));
    for absent in ["@lite_args(", "@lite_list_", "@lite_fs_", "@lite_table_"] {
        assert!(!plain.contains(absent), "{absent}");
    }
}

#[test]
fn list_spread_consumes_each_temporary_before_the_next_item() {
    let ir = concrete_ir(
        r#"
        enum Fault { Stop }
        List<string> First() { return ["a" + "b"]; }
        List<string> Stop() throws Fault { throw Fault.Stop; }
        string Late() { return "late"; }
        List<string> Run() throws Fault { return [..First(), ..Stop()?, Late()]; }
        int Main() { return match (Run()) { Ok(_) => 0, Err(_) => 42 }; }
        "#,
    );
    let run = body(&ir, "define internal i32 @F.Run(");
    let (prefix, rest) = run.split_once("call i32 @F.Stop(").unwrap();
    assert_eq!(prefix.matches("call ptr @F.First(").count(), 1);
    assert_eq!(prefix.matches("call void @lite_retain(").count(), 1);
    assert_eq!(prefix.matches("call void @lite_list_release(").count(), 1);
    let (failure, success) = rest.split_once("ret i32 0").unwrap();
    assert_eq!(failure.matches("call void @lite_list_release(").count(), 1);
    assert!(!failure.contains("@F.Late("));
    assert!(success.contains("call ptr @F.Late("));
}

#[test]
fn dictionary_loop_borrows_ordered_entries_without_list_dependencies() {
    let ir = concrete_ir(
        r#"
        Dictionary<string,int> Items() { return Dictionary { "a" + "b": 42 }; }
        int Main() {
            var sum = 0;
            foreach (let entry in Items()) {
                if (entry.Key == "") { continue; }
                sum += entry.Value;
            }
            return sum;
        }
        "#,
    );
    assert!(!ir.contains("@lite_list_"));
    let main = body(&ir, "define internal i32 @F.Main(");
    assert_eq!(main.matches("call ptr @F.Items(").count(), 1);
    assert!(main.contains("call ptr @lite_table_entry("));
    assert!(!main.contains("@lite_retain(") && !main.contains("@lite_release("));
    assert_eq!(main.matches("call void @lite_table_release(").count(), 1);
}

#[test]
fn nested_tables_use_element_callbacks_and_dynamic_gc_finalization() {
    let ir = concrete_ir(
        r#"
        mutable type Node { Set<string> Names; string Text; }
        int Main() {
            let node = shared Node(Set { "a" + "b" }, "c" + "d");
            let values = [node.Names];
            return values[0].Count;
        }
        "#,
    );
    assert!(ir.contains("ptr @element.lite_table_retain, ptr @element.lite_table_release"));
    assert!(ir.contains("ptr @release.Node }") && !ir.contains("@strings.Node"));
    let release = body(&ir, "define internal void @release.Node(");
    assert_eq!(release.matches("call void @lite_table_release(").count(), 1);
    assert_eq!(release.matches("call void @lite_release(").count(), 1);
}

#[test]
fn list_callbacks_and_gc_finalizers_release_nested_owners_once() {
    let ir = concrete_ir(
        r#"
        type Row { byte Code; List<string> Names; bool Flag; }
        mutable type Node { string Name; List<List<Row>> Values; }
        int Main() {
            let row = Row(b'A', ["a" + "b"], true);
            let n = shared Node("n" + "!", [[row]]);
            return n.Values.Count;
        }
    "#,
    );
    assert!(ir.contains("@lite_list_new(i64 24, i64 8, ptr @retain.Row, ptr @release.Row)"));
    assert!(ir.contains("ptr @element.lite_list_retain, ptr @element.lite_list_release"));
    assert!(ir.contains("ptr @element.lite_retain, ptr @element.lite_release"));
    assert!(ir.contains("ptr @release.Node }"));
    assert!(!ir.contains("@strings.Node"));
    let release = body(&ir, "define internal void @release.Node(");
    assert_eq!(release.matches("call void @lite_list_release(").count(), 1);
    assert_eq!(release.matches("call void @lite_release(").count(), 1);
}

#[test]
fn move_and_partial_construction_keep_exactly_one_owner() {
    let ir = concrete_ir(
        r#"
        enum Fault { Stop }
        unique type Pack { ListBuilder<string> Items; StringBuilder Buffer; string Name; }
        string Stop() throws Fault { throw Fault.Stop; }
        void Take(move Pack p, string name) {}
        void Run(bool flag) throws Fault {
            var b = ListBuilder<string>();
            if (flag) {
                let p = Pack(move b, StringBuilder(), Stop()?);
            } else {
                let p = Pack(move b, StringBuilder(), "x" + "y");
                Take(move p, Stop()?);
            }
        }
        int Main() { return match (Run(false)) { Ok => 0, Err(_) => 1 }; }
    "#,
    );
    assert!(!ir.contains("@retain.Pack"));
    let run = body(&ir, "define internal i32 @F.Run(");
    let mut failures = run
        .split("call i32 @F.Stop(")
        .skip(1)
        .map(|path| path.split_once("ret i32 0").unwrap().0);
    let partial = failures.next().unwrap();
    assert!(
        partial.find("call void @lite_drop(").unwrap()
            < partial.find("call void @lite_list_release(").unwrap()
    );
    assert!(!partial.contains("@release.Pack("));
    // The common cleanup sees a zeroed original plus a live pending argument.
    assert!(run.contains("store %T.Pack zeroinitializer"));
    assert_eq!(
        failures
            .next()
            .unwrap()
            .matches("call void @release.Pack(")
            .count(),
        2
    );
    assert_eq!(
        body(&ir, "define internal void @F.Take(")
            .matches("call void @release.Pack(")
            .count(),
        1
    );
}

#[test]
fn foreach_borrows_elements_and_cleans_only_exited_scopes() {
    let ir = concrete_ir(
        r#"
        int Length(ListView<string> values) {
            var total = 0;
            foreach (let s in values) {
                let b = StringBuilder();
                if (s.ByteLength == 0) { continue; }
                if (s.ByteLength == 2) { break; }
                total += s.ByteLength;
            }
            return total;
        }
        int Main() { let items = ["", "x", "yz"]; return Length(items[..]); }
    "#,
    );
    let f = body(&ir, "define internal i32 @F.Length(");
    assert!(f.contains("getelementptr i8, ptr"));
    assert_eq!(f.matches("call void @lite_drop(").count(), 3);
    assert!(!f.contains("@lite_retain(") && !f.contains("@lite_release("));
    assert!(!f.contains("@lite_list_"));
    assert!(!f.split_once("br label").unwrap().1.contains("alloca"));
}

#[test]
fn foreach_patterns_can_borrow_payloads_but_returning_retains_them() {
    let ir = concrete_ir(
        r#"
        enum Entry { Text(string), End }
        string Find(List<Entry?> values) {
            foreach (let entry in values) {
                if (let item = entry) {
                    match (item) {
                        Entry.Text(text) => {
                            if (text == "yes") { return text; }
                        }
                        Entry.End => { break; }
                    }
                }
            }
            return "no";
        }
        int Main() { return Find([Some(Entry.Text("y" + "es"))]).ByteLength; }
    "#,
    );
    let f = body(&ir, "define internal ptr @F.Find(");
    assert_eq!(f.matches("call void @lite_retain(").count(), 1);
    assert!(!f.contains("call void @retain.") && !f.contains("call void @release."));
    assert!(!f.contains("call void @lite_release("));
}

#[test]
fn optional_access_and_fallback_guard_side_effects() {
    let ir = concrete_ir(
        r#"
        type Item { string? Name; string? Get(int n) { return this.Name; } }
        int Arg() { return 0; }
        string Default() { return "missing"; }
        string Read(Item? item) { return item?.Get(Arg()) ?? Default(); }
        void Dead() { let xs = [1,2]; }
        int Main() { return Read(None).ByteLength; }
    "#,
    );
    let f = body(&ir, "define internal ptr @F.Read(");
    assert!(!ir.contains("@lite_list_"));
    let (_, some) = f.split_once("br i1").unwrap();
    let (get, fallback) = some.split_once("br i1").unwrap();
    assert!(get.contains("call i32 @F.Arg("));
    assert!(get.contains("call void @F.Item.Get("));
    assert!(fallback.contains("call ptr @F.Default("));
    assert_eq!(f.matches("call ptr @F.Default(").count(), 1);
}

#[test]
fn unreachable_gc_and_test_hooks_are_absent() {
    let source = r#"
        mutable type Node { int Id; }
        void Dead() { let n = shared Node(1); }
        int Add(int a, int b) { return a + b; }
        int Main() { return Add(40, 2); }
    "#;
    let ir = compile(source, false);
    assert!(ir.contains("define i32 @main()"));
    assert!(ir.contains("call i32 @F.Add("));
    assert!(!ir.contains("@F.Dead"));
    assert!(!ir.contains("lite_gc_"));
    assert!(!ir.contains("lite_report"));
    let test = compile(source, true);
    assert!(!test.contains("lite_gc_"));
    assert!(test.contains("call void @lite_report()"));
}

#[test]
fn nested_shared_arguments_and_rc_paths() {
    let source = r#"
        type Info { bool Ok; string Text; }
        mutable type Node { Info Data; mut Shared<Node>? Next; }
        int Main() {
            let n = shared Node(Info(true, "A"), shared Node(Info(false, "B" + "C"), null));
            if (let next = n.Next) { print(next.Data.Text); }
            return 0;
        }
    "#;
    let ir = compile(source, true);
    assert!(ir.contains("@strings.Node = private constant [1 x i64]"));
    assert!(ir.contains("getelementptr (%T.Node, ptr null, i32 0, i32 0, i32 1)"));
    assert!(ir.contains("@refs.Node = private constant [1 x i64]"));
    let calls: Vec<_> = ir.split("call ptr @lite_gc_alloc").collect();
    assert_eq!(calls.len(), 3);
    assert!(calls[1].contains("call void @lite_gc_push"));
    assert_eq!(ir.matches("call void @lite_gc_probe()").count(), 2);
    assert!(ir.contains("call void @lite_gc_probe()\n  call void @lite_gc_pop"));
    assert_eq!(
        ir.matches("call void @lite_gc_push").count(),
        ir.matches("call void @lite_gc_pop").count()
    );
    let normal = compile(source, false);
    assert!(normal.contains("call void @lite_gc_collect()"));
    assert!(!normal.contains("lite_gc_probe"));
    assert!(!normal.contains("lite_report"));
}

#[test]
fn loops_reuse_slots_and_skip_conditional_moves() {
    let source = r#"
        bool Finish(move StringBuilder s) { return string.From(move s) == "a"; }
        int Main() {
            var i = 0;
            while (i < 3) {
                var s = StringBuilder();
                s.Append("a");
                if (i > 0 && Finish(move s)) { return i; }
                i += 1;
            }
            return 0;
        }
    "#;
    let ir = compile(source, false);
    let main = ir.split_once("define internal i32 @F.Main()").unwrap().1;
    let after_entry = main.split_once("br label").unwrap().1;
    assert!(!after_entry.contains("alloca"));
    let before_move = after_entry.split_once("call i1 @F.Finish").unwrap().0;
    assert!(
        before_move
            .split_once("call void @lite_append")
            .unwrap()
            .1
            .contains("br i1")
    );
    assert!(before_move.contains("store ptr null"));
    // Both the early return and the loop back edge drop the local.
    assert_eq!(after_entry.matches("call void @lite_drop").count(), 2);
}

#[test]
fn division_guards_precede_the_instruction_and_use_character_columns() {
    let source = "int Main() {\r\n  var i = 0;\r\n  print(\"中\"); return 7 / i;\r\n}";
    let ir = compile(source, false);
    let guards = ir.split_once("sdiv i32").unwrap().0;
    assert!(guards.contains("@lite_panic(i32 3, i32 22, i32 2)"));
    assert!(guards.contains("@lite_panic(i32 3, i32 22, i32 1)"));
}

#[test]
fn yield_promotion_uses_the_joined_result_type_even_on_dead_paths() {
    let ir = compile(
        r#"
        int Main() {
            return {
                if (false) { yield b'\xFF'; }
                yield 42;
            };
        }
    "#,
        false,
    );
    assert!(ir.contains("zext i8"));
    assert!(ir.contains("store i32 42"));
}

#[test]
fn tagged_gc_fields_and_fixed_strings_share_one_finalizer() {
    let ir = compile(
        r#"
        type Row { byte Code; string Text; bool Valid; }
        enum Cell { Number(int), Item(Row), Empty }
        enum Data { Some(Cell), None }
        mutable type Node { string Name; Data Value; }
        int Main() {
            let row = Row(b'A', "b" + "c", true);
            let item = Cell.Item(row);
            let n = shared Node("n" + "!", Data.Some(item));
            return 0;
        }
    "#,
        false,
    );
    assert!(ir.contains("%T.Cell = type { i32, [3 x i64] }"));
    assert!(ir.contains("%T.Data = type { i32, [4 x i64] }"));
    assert!(ir.contains("ptr @release.Node }"));
    assert!(!ir.contains("@strings.Node"));
    let release = ir
        .split_once("define internal void @release.Cell(")
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0;
    assert!(release.contains("i32 1, label %case1"));
    assert!(!release.contains("label %case0"));
    assert!(release.contains("call void @release.Row("));
}

#[test]
fn failed_later_arguments_drop_staged_builders_and_partial_fields() {
    let ir = compile(
        r#"
        type Fault { int Code; }
        type Pair { string A; string B; }
        string Stop() throws Fault { throw Fault(9); }
        void Use(move StringBuilder b, Pair pair) { }
        void Run() throws Fault {
            var b = StringBuilder();
            Use(move b, Pair("a" + "b", Stop()?));
        }
        int Main() { return match (Run()) { Ok => 0, Err(e) => e.Code }; }
    "#,
        false,
    );
    assert!(ir.contains("define internal i32 @F.Run(ptr %error)"));
    let failure = ir
        .split_once("call i32 @F.Stop(")
        .unwrap()
        .1
        .split_once("ret i32 0")
        .unwrap()
        .0;
    let after_field = failure.split_once("call void @lite_release(").unwrap().1;
    // One pending argument and the nulled original binding.
    assert_eq!(after_field.matches("call void @lite_drop(").count(), 2);
    assert_eq!(ir.matches("call i32 @F.Run(").count(), 1);
}

#[test]
fn imported_runtime_guards_use_their_own_utf8_source() {
    struct Files;
    impl crate::project::Provider for Files {
        fn sibling(&self, name: &str) -> std::io::Result<Vec<u8>> {
            assert_eq!(name, "scanner");
            Ok(
                "pub int Read(int pos) {\r\n\r\n  let s = \"中\"; return s.ByteAt(pos);\r\n}"
                    .as_bytes()
                    .to_vec(),
            )
        }
    }
    let p = crate::check_sources(
        "main.lite",
        b"import scanner; int Main() {return scanner.Read(0);}",
        &Files,
        false,
        true,
    )
    .unwrap();
    let ir = super::emit_project(
        &p.native.program,
        &p.native.facts,
        &p.native.reachable,
        &p.sources,
        false,
        false,
    )
    .unwrap();
    let read = ir
        .lines()
        .find(|l| l.contains("call i32 @lite_byte_at"))
        .unwrap();
    assert!(read.ends_with("i32 3, i32 23)"), "{read}");
    assert!(!ir.contains("lite_io_"));
    assert!(!ir.contains("lite_gc_"));
}
