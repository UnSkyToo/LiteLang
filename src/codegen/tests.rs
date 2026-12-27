use super::emit;
use crate::{graph::Dependencies, parser, sema};

fn compile(source: &str, test: bool) -> String {
    let program = parser::parse(source).unwrap();
    let facts = sema::check(&program).unwrap();
    let deps = Dependencies::analyze(&facts);
    emit(&program, &facts, &deps.reachable, source, test).unwrap()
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
