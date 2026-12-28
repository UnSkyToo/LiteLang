use super::*;

// Keep these checks independent of specialization and LLVM. Resolve type
// parameters and module names through the same loader as the in-memory API.
fn analyze_source(source: &str) -> (Facts, Vec<Diagnostic>) {
    struct NoFiles;
    impl crate::project::Provider for NoFiles {
        fn sibling(&self, _: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }
    let (files, program) =
        crate::project::load_sources("main.lite", source.as_bytes(), &NoFiles, false).unwrap();
    assert!(
        files.diagnostics.is_empty(),
        "{source}\n{:?}",
        files.diagnostics
    );
    crate::sema::analyze(&program)
}

fn valid(source: &str) -> Facts {
    let (facts, errors) = analyze_source(source);
    assert!(errors.is_empty(), "{source}\n{errors:?}");
    facts
}

fn rejects(source: &str, code: &str) -> Diagnostic {
    let (_, errors) = analyze_source(source);
    errors
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| panic!("expected {code}: {source}\n{errors:?}"))
        .clone()
}

#[test]
fn addresses_do_not_execute_functions_or_lambda_bodies() {
    let src = r#"T Id<T>(T x) { return x; }
        int Next(int x) { return x + 1; }
        fn(int) -> int Make() { return x => { print("run"); return Next(x); }; }
        int Main() {
            let f = Id<int>;
            let g = Next;
            return Make()(f(g(40)));
        }"#;
    let facts = valid(src);
    assert_eq!(facts.indirect.len(), 3);
    assert_eq!(facts.function_values.len(), 3);
    let (&at, _) = facts
        .function_values
        .iter()
        .find(|(_, n)| *n == "Id")
        .unwrap();
    assert_eq!(&src[at.start..at.end], "Id<int>");
    assert_eq!(facts.type_args[&at], [Ty::Int]);
    let lambda = facts.lambdas.values().next().unwrap();
    assert_eq!(facts.calls["Main"].len(), 1);
    assert_eq!(facts.calls["Main"][0].0, "Make");
    assert!(!facts.calls.contains_key("Make"));
    assert_eq!(facts.calls[&lambda.name.text][0].0, "Next");
    assert_eq!(facts.io[&lambda.name.text], ["stdout"]);
    assert!(!facts.io.contains_key("Make"));
    rejects(&src.replace("= Id<int>", "= Id"), "E1701");
}

#[test]
fn capture_list_and_body_keep_the_original_binding_and_mode() {
    let src = "void Each<T>(ListView<T> items, borrow mut fn(T) -> void visit) {
            foreach (let item in items) { visit(item); }
        }
        int Main() {
            let values = [1, 20, 22];
            let limit = 20;
            var total = 0;
            Each(values[..], [limit, mut total] (x) => {
                if (x >= limit) { total += x; }
            });
            return total;
        }";
    let facts = valid(src);
    let (&site, captures) = facts.captures.iter().next().unwrap();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].mode, Mode::Read);
    assert_eq!(captures[1].mode, Mode::Mut);
    for (capture, name) in captures.iter().zip(["limit", "total"]) {
        let at = src.find(name).unwrap();
        let definition = Span::new(at, at + name.len());
        assert_eq!(capture.definition, definition);
        assert_eq!(facts.resolved[&capture.name.span], definition);
        let at = src.match_indices(name).nth(2).unwrap().0;
        assert_eq!(facts.resolved[&Span::new(at, at + name.len())], definition);
        assert_eq!(
            facts
                .accesses
                .iter()
                .filter(|a| a.definition == definition && a.action == "initialize")
                .count(),
            1
        );
    }
    assert_eq!(facts.lambdas[&site].params.len(), 1);
    assert_eq!(facts.lambdas[&site].params[0].ty.ty, Ty::Int);
    let missing = src.replace("limit, mut total", "mut total");
    let d = rejects(&missing, "E1702");
    assert_eq!(d.primary.start, missing.rfind("limit").unwrap());
    assert_eq!(d.related[0].0.start, missing.find("limit").unwrap());
    rejects(&src.replace("var total", "let total"), "E1702");
    rejects(&src.replace("mut total]", "total]"), "E0202");
    rejects(&src.replace("mut total]", "mut total, total]"), "E1702");
    rejects(&src.replace("borrow mut fn", "borrow fn"), "E1702");
}

#[test]
fn captures_cover_later_arguments_and_release_at_return() {
    let src = "void Run(borrow fn() -> int f, mut int n) { }
        int Main() { var x = 1; var y = 2; Run([x] () => x, mut y); x += 1; return x; }";
    valid(src);
    let d = rejects(&src.replace("mut y", "mut x"), "E0204");
    assert_eq!(d.paths[0].2.start, src.find("[x]").unwrap() + 1);
    rejects(
        &src.replace("mut y", "mut x").replace("=> x", "=> 0"),
        "E0204",
    );
    let src = "void Run(borrow mut fn() -> void f) { f(); f(); }
        int Main() { var b = ListBuilder<int>(); Run([mut b] () => b.Add(42)); return b.Count; }";
    valid(src);
    rejects(&src.replace("b.Add(42)", "{ let lost = move b; }"), "E0203");
    rejects(&src.replace("Run([", "let a = move b; Run(["), "E0205");
}

#[test]
fn a_borrowed_parameter_can_be_called_or_reborrowed_but_not_saved() {
    let src = "int Run(borrow mut fn(int) -> int f) { return f(42); }
        int Forward(borrow fn(int) -> int g) { return Run(g); }
        int Main() { return Forward(n => n); }";
    valid(src);
    rejects(
        &src.replace("return Run(g);", "let copy = g; return copy(1);"),
        "E1703",
    );
    rejects(&src.replace("Run(g)", "Run({ yield g; })"), "E1703");
    rejects(
        "fn() -> int Leak(borrow fn() -> int g) { return g; } int Main() { return 0; }",
        "E1703",
    );
    rejects(
        "fn() -> int Leak() { let x = 1; return [x] () => x; } int Main() { return 0; }",
        "E1703",
    );
    rejects(
        "int Main() { let x = 1; let g = [x] () => x; return 0; }",
        "E1703",
    );
    rejects("int Main() { let g = x => x; return 0; }", "E1701");
}

#[test]
fn lambda_control_flow_cannot_jump_to_outer_targets() {
    let src =
        "int Main() { while (true) { let f: fn(int) -> int = x => { return x; }; return f(1); } }";
    valid(src);
    for (body, code) in [
        ("break;", "E1303"),
        ("continue;", "E1303"),
        ("yield x;", "E0704"),
        ("if (x > 0) { return x; }", "E0107"),
    ] {
        rejects(&src.replace("return x;", body), code);
    }
    rejects(&src.replace("x =>", "(mut x) =>"), "E1701");
    rejects(&src.replace("x =>", "(x, y) =>"), "E1701");
    rejects(
        &src.replace("while (true)", "let x = 0; while (true)"),
        "E1401",
    );
    rejects(&src.replace("return x;", "let x = 0; return x;"), "E0101");
}

#[test]
fn indirect_errors_propagate_only_in_the_current_body() {
    let src = "enum Failure { Bad }
        int Try(int x) throws Failure { if (x == 0) { throw Failure.Bad; } return x; }
        int Run(fn(int) -> int throws Failure f) throws Failure { return f(42)?; }
        int Main() { return match (Run(x => Try(x)?)) { Ok(v) => v, Err(_) => 0 }; }";
    let facts = valid(src);
    let site = *facts.indirect.iter().next().unwrap();
    assert_eq!(facts.throws[&site], Ty::Named("Failure".into()));
    let d = rejects(&src.replace("f(42)?", "f(42)"), "E0801");
    assert!(
        d.related
            .iter()
            .any(|(at, _)| at.start == src.find("f) throws").unwrap())
    );
    rejects(&src.replace("Try(x)?", "Try(x)"), "E0801");
}

#[test]
fn environment_permissions_are_independent_of_argument_modes() {
    let src = "mutable type Counter { mut int Value; }
        void Visit(borrow fn(mut Counter) -> void step, mut Counter item) { step(mut item); }
        int Main() {
            let delta = 2;
            var c = Counter(40);
            Visit([delta] (mut x) => { x.Value += delta; }, mut c);
            return c.Value;
        }";
    valid(src);
    rejects(
        &src.replace("x.Value += delta", "x = Counter(delta)"),
        "E0202",
    );
    rejects(&src.replace("step(mut item)", "step(item)"), "E0206");
    rejects(&src.replace("[delta]", "[delta, c]"), "E0204");
    let src = "void Run(borrow mut fn() -> void a, borrow mut fn() -> void b) { a(); b(); }
        void Forward(borrow mut fn() -> void f) { Run(f, f); }
        int Main() { return 0; }";
    rejects(src, "E0204");
    valid(&src.replace("borrow mut fn", "borrow fn"));
}

#[test]
fn generic_method_body_preserves_both_groups_of_open_arguments() {
    let src = "U Invoke<T,U>(T input, borrow fn(T) -> U f) { return f(input); }
        type Box<T> {
            T Item;
            U Pick<U>(U other) { return Invoke<T,U>(this.Item, [other] x => other); }
        }
        int Main() { return Box<byte>(b'!').Pick(42); }";
    let facts = valid(src);
    let (&site, body) = facts.lambdas.iter().next().unwrap();
    assert_eq!(
        facts.type_args[&site],
        [Ty::Param("T".into()), Ty::Param("U".into())]
    );
    assert_eq!(body.type_params[0].text, "T");
    assert_eq!(body.type_params[1].text, "U");
    assert_eq!(body.params[0].ty.ty, Ty::Param("T".into()));
    assert_eq!(body.ret.ty, Ty::Param("U".into()));
    assert_eq!(facts.captures[&site][0].ty, Ty::Param("U".into()));
    rejects(&src.replace("[other] x", "[this, other] x"), "E1702");
}

#[test]
fn capture_omissions_include_dead_writes_and_member_paths() {
    let src = "mutable type Box { mut int Value; }
        void Run(borrow mut fn() -> void step) { step(); }
        int Main() {
            var item = Box(1);
            Run(() => { if (false) { item.Value = 0; } });
            return item.Value;
        }";
    let d = rejects(src, "E1702");
    assert_eq!(d.primary.start, src.find("item.Value").unwrap());
    assert_eq!(d.related[0].0.start, src.find("item =").unwrap());
    let read_only = src.replace("Run(()", "Run([item] ()");
    let d = rejects(&read_only, "E0202");
    assert!(
        d.related
            .iter()
            .any(|(at, _)| at.start == read_only.find("[item]").unwrap() + 1)
    );
    let allowed = src.replace("Run(()", "Run([mut item] ()");
    valid(&allowed);
    // Source syntax rejects move before semantics. Also exercise the
    // permission check independently on a damaged AST.
    let invalid = src.replace("Run(()", "Run([move item] ()");
    let errors = crate::parser::parse(&invalid).unwrap_err();
    assert_eq!(errors[0].code, "E0005");
    assert_eq!(errors[0].primary.start, invalid.find("move item").unwrap());
    let mut program = crate::parser::parse(&allowed).unwrap();
    let StmtKind::Expr(Expr {
        kind: ExprKind::Call(_, args),
        ..
    }) = &mut program.functions[1].body[1].kind
    else {
        panic!("expected Run call")
    };
    let ExprKind::Lambda(lambda) = &mut args[0].expr.kind else {
        panic!("expected lambda")
    };
    lambda.captures[0].mode = Mode::Move;
    let at = lambda.captures[0].name.span;
    let (_, errors) = crate::sema::analyze(&program);
    assert!(
        errors.iter().any(|e| e.code == "E1702" && e.primary == at),
        "{errors:?}"
    );
}

#[test]
fn denied_capture_points_to_the_name_without_a_derived_write_error() {
    for (source, site) in [
        (
            include_str!("../../../tests/checker/hand/fn_immutable/main.lite"),
            Span::new(233, 238),
        ),
        (
            include_str!("../../../tests/checker/hand/fn_omitted/main.lite"),
            Span::new(264, 269),
        ),
    ] {
        let (facts, errors) = analyze_source(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, "E1702");
        assert_eq!(errors[0].primary, site);
        assert_eq!(&source[site.start..site.end], "total");
        let definition = source.find("total").unwrap();
        assert_eq!(
            errors[0].related[0].0,
            Span::new(definition, definition + 5)
        );
        assert_eq!(facts.resolved[&site], errors[0].related[0].0);
    }
    let src = "void Run(borrow mut fn() -> void f) {}
        int Main() { var a = 0; var b = 0;
            Run([b] () => { a += 1; b += 2; }); return 0; }";
    let (facts, errors) = analyze_source(src);
    assert_eq!(
        errors.iter().map(|d| d.code).collect::<Vec<_>>(),
        ["E1702", "E0202"]
    );
    assert_eq!(errors[1].primary.start, src.find("b +=").unwrap());
    let captures = facts.captures.values().next().unwrap();
    assert_eq!(captures.len(), 1);
    assert_eq!(captures[0].name.text, "b");
}
