use super::*;
use crate::{check, graph::Dependencies};

fn calls<'a>(plan: &'a Plan, caller: &str) -> Vec<&'a str> {
    plan.facts
        .calls
        .get(caller)
        .into_iter()
        .flatten()
        .map(|(target, _)| target.as_str())
        .collect()
}

#[test]
fn owner_and_method_substitutions_have_independent_identity() {
    let source = "type Box<T> {
        T Data;
        U Attach<U>(U other) { return other; }
    }
    int Main() {
        let a = Box<byte>(b'A');
        let b = Box<int>(42);
        return a.Attach(1) + a.Attach<int>(2) + a.Attach(b'!') + b.Attach(6);
    }";
    let p = check(source, true).unwrap();
    let plan = &p.native;
    let instances: Vec<_> = plan
        .instances
        .iter()
        .filter(|i| i.declaration == "Box.Attach")
        .collect();
    assert_eq!(instances.len(), 3);
    let edges = calls(plan, "Main");
    assert_eq!(edges.len(), 4);
    assert_eq!(edges[0], edges[1]);
    assert_ne!(edges[0], edges[2]);
    assert_ne!(edges[0], edges[3]);
    assert_eq!(instances[0].owner_arguments(), [Ty::Byte]);
    assert_eq!(instances[0].function_arguments(), [Ty::Int]);
    assert_eq!(instances[1].function_arguments(), [Ty::Byte]);
    assert_eq!(instances[2].owner_arguments(), [Ty::Int]);
    let owner = plan
        .program
        .types
        .iter()
        .find(|t| t.fields[0].ty.ty == Ty::Byte)
        .unwrap();
    assert_eq!(owner.methods.len(), 2);
    for f in &owner.methods {
        assert_eq!(f.params[0].ty.ty, f.ret.ty);
        let key = format!("{}.{}", owner.name.text, f.name.text);
        assert!(plan.reachable.contains(&key));
    }
    let ir =
        crate::codegen::emit(&plan.program, &plan.facts, &plan.reachable, source, false).unwrap();
    for i in instances {
        assert!(ir.contains(&format!("@F.{}(", i.symbol)));
    }
}

#[test]
fn equivalent_contracts_dispatch_once_in_both_orders() {
    for source in [
        include_str!("../../tests/checker/hand/contracts_ab/main.lite"),
        include_str!("../../tests/checker/hand/contracts_ba/main.lite"),
    ] {
        let p = check(source, true).unwrap();
        assert_eq!(p.facts.contracts.values().next().unwrap().len(), 2);
        let run = &calls(&p.native, "Main")[0];
        assert_eq!(calls(&p.native, run), ["X.Read"]);
    }
}

#[test]
fn batch_selects_a_concrete_report_and_borrowed_callback() {
    let source = include_str!("../../tests/checker/hand/batch/main.lite");
    let p = check(source, true).unwrap();
    let plan = &p.native;
    let report = plan
        .instances
        .iter()
        .find(|i| i.declaration == "Batch.ReportTo")
        .unwrap();
    assert_eq!(report.owner_arguments(), [Ty::Int]);
    assert_eq!(report.function_arguments(), [Ty::Named("Total".into())]);
    let (site, target) = plan.facts.function_values.iter().next().unwrap();
    assert_eq!(plan.facts.captures[site][0].ty, Ty::Int);
    assert_eq!(calls(plan, &report.symbol), [target, "Total.Report"]);
    assert!(p.deps.conditional("Main").is_empty());
    assert_eq!(plan.facts.indirect.len(), 1);
    let f = plan
        .program
        .functions
        .iter()
        .find(|f| f.name.text == *target)
        .unwrap();
    assert_eq!(f.params.len(), 1);
    assert_eq!(f.params[0].ty.ty, Ty::Int);
    assert_eq!(f.ret.ty, Ty::Bool);
    let ir =
        crate::codegen::emit(&plan.program, &plan.facts, &plan.reachable, source, false).unwrap();
    assert!(ir.contains("@F.Total.Report("));
    assert!(ir.contains("extractvalue %Callback"));
}

#[test]
fn generic_lambda_captures_are_specialized_in_the_enclosing_context() {
    let source = "T Invoke<T>(T x, borrow fn(T) -> T f) { return f(x); }
        type Box<T> {
            T Data;
            U Pick<U>(U x) { return Invoke<U>(x, [x] y => x); }
        }
        int Main() {
            let b = Box<int>(1);
            return b.Pick(b'!') + b.Pick(9);
        }";
    let p = check(source, true).unwrap();
    let plan = &p.native;
    assert_eq!(plan.facts.captures.len(), 2);
    let mut types = vec![];
    for (site, captures) in &plan.facts.captures {
        let symbol = &plan.facts.function_values[site];
        let f = plan
            .program
            .functions
            .iter()
            .find(|f| f.name.text == *symbol)
            .unwrap();
        assert_eq!(f.ret.ty, captures[0].ty);
        assert_eq!(f.ret.ty, f.params[0].ty.ty);
        assert_eq!(
            site.context as usize,
            plan.instances
                .iter()
                .find(
                    |i| i.declaration == "Box.Pick" && i.function_arguments() == [f.ret.ty.clone()]
                )
                .unwrap()
                .id
                .0
                + 1
        );
        types.push(f.ret.ty.clone());
    }
    assert!(types.contains(&Ty::Byte) && types.contains(&Ty::Int));
}

#[test]
fn finite_targets_survive_returns_and_forwarding() {
    let source = include_str!("../../tests/checker/hand/fn_value/main.lite");
    let p = check(source, true).unwrap();
    let targets = calls(&p.native, "Apply");
    assert_eq!(targets.len(), 2);
    assert!(targets.contains(&"Inc"));
    assert!(targets.iter().any(|s| s.starts_with("Identity$F")));
    assert!(calls(&p.native, "Choose").is_empty());
    assert_eq!(p.deps.unknown_indirect("Main"), None);
    let p = check(
        include_str!("../../tests/checker/hand/fn_reborrow/main.lite"),
        true,
    )
    .unwrap();
    assert_eq!(calls(&p.native, "Twice").len(), 2);
    assert!(
        calls(&p.native, "Twice")
            .iter()
            .all(|s| s.starts_with("$lambda$"))
    );
}

#[test]
fn code_only_dependencies_keep_link_inputs_without_execution_effects() {
    let pass = check(
        include_str!("../../tests/checker/hand/io_pass/main.lite"),
        true,
    )
    .unwrap();
    assert!(pass.native.link_io());
    assert!(pass.native.reachable.contains("Loud"));
    assert!(!pass.deps.reachable.contains("Loud"));
    assert!(pass.deps.io("Main").is_empty());
    assert!(calls(&pass.native, "Run").is_empty());
    let call = check(
        include_str!("../../tests/checker/hand/io_call/main.lite"),
        true,
    )
    .unwrap();
    assert_eq!(call.deps.io("Main"), ["stdout"]);
    assert!(call.deps.reachable.contains("Loud"));
    assert_eq!(calls(&call.native, "Run"), ["Loud"]);
    let zero = check(
        include_str!("../../tests/checker/hand/fn_zero/main.lite"),
        true,
    )
    .unwrap();
    assert_eq!(zero.deps.reachable.len(), 2);
    assert_eq!(zero.native.reachable.len(), 3);
}

#[test]
fn gc_proof_distinguishes_retention_execution_and_unknown() {
    let pure = check(
        include_str!("../../tests/checker/hand/gc_pure/main.lite"),
        true,
    )
    .unwrap();
    assert!(!pure.deps.requires_gc("Main"));
    assert!(!pure.native.reachable.contains("Heap"));
    for (source, called) in [
        (
            include_str!("../../tests/checker/hand/gc_address/main.lite"),
            false,
        ),
        (
            include_str!("../../tests/checker/hand/gc_call/main.lite"),
            true,
        ),
    ] {
        let p = check(source, false).unwrap();
        assert!(p.deps.requires_gc("Main"));
        assert_eq!(p.deps.reachable.contains("Heap"), called);
        assert!(p.native.reachable.contains("Heap"));
        let path = p.deps.path("Main");
        assert_eq!(path.iter().any(|s| s.address), !called);
        assert_eq!(path.iter().any(|s| s.indirect), called);
        assert!(path.last().unwrap().allocation);
        let d = check(source, true).unwrap_err().remove(0);
        assert_eq!(d.code, "E0501");
        assert_eq!(d.primary, Span::new(71, 88));
        assert_eq!(&source[d.primary.start..d.primary.end], "shared Node(null)");
        let (_, first) = &d.gc_path[0];
        assert_eq!(
            &source[first.start..first.end],
            if called { "Invoke(Heap)" } else { "Heap" }
        );
        let address = d.related_site("address:Heap").unwrap();
        assert_eq!(&source[address.start..address.end], "Heap");
        assert_eq!(d.related_site("indirect_call:Heap").is_some(), called);
    }
    let mut library = crate::parser::parse(include_str!(
        "../../tests/checker/hand/gc_unknown/main.lite"
    ))
    .unwrap();
    library.allow_library = true;
    let facts = crate::sema::check(&library).unwrap();
    let plan = prepare(&library, &facts).unwrap();
    let mut deps = Dependencies::from_roots(&facts, &["Invoke".into()]);
    deps.include_instances(&plan);
    assert_eq!(deps.conditional("Invoke"), ["indirect"]);
    let err = deps
        .strict_error_for("Invoke", library.functions[0].name.span)
        .unwrap();
    assert_eq!(err.primary, Span::new(39, 42));
    assert_eq!(err.code, "E0501");
}

#[test]
fn recursive_wrapper_preserves_each_callers_callback_set() {
    let source = r#"int Pure() { return 1; }
        int Log() { print("called"); return 41; }
        fn() -> int Keep(fn() -> int f) { return f; }
        int Run(fn() -> int f, int n) {
            if (n > 0) { return Run(f, n - 1); }
            return f();
        }
        int Quiet() { return Run(Keep(Pure), 3); }
        int Loud() { return Run(Keep(Log), 2); }
        int Main() { return Loud() + Quiet(); }"#;
    let p = check(source, true).unwrap();
    assert_eq!(p.deps.io("Loud"), ["stdout"]);
    assert_eq!(p.deps.io("Main"), ["stdout"]);
    assert!(p.deps.io("Quiet").is_empty());
    assert_eq!(calls(&p.native, "Run").len(), 3);
    assert_eq!(
        p.native
            .instances
            .iter()
            .filter(|i| i.declaration == "Run")
            .count(),
        1
    );
}

#[test]
fn concrete_dispatch_only_includes_the_selected_implementation() {
    for (source, selected, other, effects) in [
        (
            include_str!("../../tests/checker/hand/effect_disk/main.lite"),
            "Disk.Read",
            "Memory.Read",
            vec!["fs.read"],
        ),
        (
            include_str!("../../tests/checker/hand/effect_memory/main.lite"),
            "Memory.Read",
            "Disk.Read",
            vec![],
        ),
    ] {
        let p = check(source, true).unwrap();
        assert_eq!(p.deps.effects("Main"), effects);
        assert!(p.deps.reachable.contains(selected));
        assert!(!p.deps.reachable.contains(other));
        assert!(!p.native.reachable.contains(other));
        assert_eq!(p.deps.conditional("Load"), ["Reader.Read"]);
    }
}

#[test]
fn a_function_value_can_also_force_unbounded_instantiation() {
    let source = "int Grow<T>() { let f = Grow<List<T>>; return 42; }
        int Main() { return 42; }";
    let d = check(source, true).unwrap_err().remove(0);
    assert_eq!(d.code, "E1003", "{d:?}");
    assert_eq!(&source[d.primary.start..d.primary.end], "Grow<List<T>>");
}

#[test]
fn local_reassignment_and_capture_do_not_execute_previous_values() {
    let source = r#"int Log() { print("called"); return 1; }
        int Pure() { return 42; }
        int Apply(borrow fn() -> int run) { return run(); }
        int Main() {
            var chosen = Log;
            chosen = Pure;
            return Apply([chosen] () => chosen());
        }"#;
    let p = check(source, true).unwrap();
    assert!(p.deps.io("Main").is_empty());
    assert!(p.native.link_io());
    assert!(p.deps.reachable.contains("Pure"));
    assert!(!p.deps.reachable.contains("Log"));
}

#[test]
fn library_entries_keep_independent_effects_and_open_callback_obligations() {
    struct NoFiles;
    impl crate::project::Provider for NoFiles {
        fn sibling(&self, _: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }
    let source = r#"interface A { int Read(); }
        type Log : A { pub int Read() { print("called"); return 42; } }
        int Read<T>(T item) where T : A { return item.Read(); }
        int Loud() { return Read(Log()); }
        int Pure() { return 42; }
        int Invoke(fn() -> int f) { return f(); }
        pub int A1() { return Invoke(Loud); }
        pub int A2() { return Invoke(Pure); }
        pub int A3(fn() -> int f) { return Invoke(f); }
        pub int A4(fn() -> int f) { return 42; }"#;
    let p = crate::check_sources("api.lite", source.as_bytes(), &NoFiles, true, false).unwrap();
    assert!(p.native.instances.iter().any(|i| i.declaration == "Read" && i.function_arguments() == [Ty::Named("Log".into())]));
    assert!(p.deps.reachable.contains("Log.Read"));
    assert_eq!(p.deps.io("A1"), ["stdout"]);
    assert!(p.deps.io("A2").is_empty());
    assert!(p.deps.io("A3").is_empty());
    assert!(p.deps.conditional("A1").is_empty());
    assert!(p.deps.conditional("A2").is_empty());
    assert_eq!(p.deps.conditional("A3"), ["indirect"]);
    assert!(p.deps.conditional("A4").is_empty());
    let Err(crate::ProjectError::Source(_, errors)) =
        crate::check_sources("api.lite", source.as_bytes(), &NoFiles, true, true)
    else {
        panic!("unknown caller must be rejected");
    };
    assert_eq!(errors.len(), 1);
    assert!(errors[0].related_site("entry:A3").is_some());
}

#[test]
fn writing_a_captured_function_requires_an_invocation() {
    let source = r#"int Pure() { return 42; }
        int Log() { print("called"); return 42; }
        void Update(borrow mut fn() -> void f) { f(); }
        void Forward(borrow mut fn() -> void f) { Update(f); }
        int Main() {
            var chosen = Pure;
            Forward([mut chosen] () => { chosen = Log; });
            return chosen();
        }"#;
    let invoked = check(source, true).unwrap();
    assert!(invoked.deps.reachable.contains("Log"));
    assert_eq!(invoked.deps.io("Main"), ["stdout"]);
    let passed = check(&source.replace("{ f(); }", "{}"), true).unwrap();
    assert!(!passed.deps.reachable.contains("Log"));
    assert!(passed.deps.io("Main").is_empty());
    assert!(passed.native.reachable.contains("Log"));
}

#[test]
fn loop_and_block_exits_join_callback_values() {
    let source = r#"int Pure() { return 1; }
        int Log() { print("called"); return 41; }
        int Main() {
            var chosen = Pure;
            while (true) {
                chosen = Log;
                break;
                chosen = Pure;
            }
            let next = { yield chosen; };
            return next();
        }"#;
    let p = check(source, true).unwrap();
    assert_eq!(p.deps.io("Main"), ["stdout"]);
    assert!(calls(&p.native, "Main").contains(&"Log"));
}
