use super::*;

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

fn site(source: &str, needle: &str) -> Span {
    let start = source.find(needle).unwrap();
    Span::new(start, start + needle.len())
}

#[test]
fn annotations_keep_the_initializer_and_binding_types_distinct() {
    let src = "int Main() {
        var total: int = b'A';
        let xs: List<int> = [b'*'];
        var answer: int? = None;
        total = 300;
        answer = Some(xs[0]);
        return answer ?? total;
    }";
    let facts = valid(src);
    for byte in ["b'A'", "b'*'"] {
        let at = site(src, byte);
        assert_eq!(facts.types[&at], Ty::Byte);
        assert_eq!(facts.expected[&at], Ty::Int);
    }
    assert_eq!(facts.locals[&site(src, "total")], Ty::Int);
    assert_eq!(facts.locals[&site(src, "xs")], Ty::List(Box::new(Ty::Int)));
    assert_eq!(
        facts.locals[&site(src, "answer")],
        Ty::Option(Box::new(Ty::Int))
    );
    assert_eq!(
        facts.types[&site(src, "None")],
        Ty::Option(Box::new(Ty::Int))
    );
}

#[test]
fn annotation_errors_retain_the_target_and_original_evidence() {
    for (ty, expr, actual) in [
        ("byte", "42", Ty::Int),
        ("int?", "42", Ty::Int),
        ("List<int>", "bytes", Ty::List(Box::new(Ty::Byte))),
        ("List<byte>", "bytes[..]", Ty::ListView(Box::new(Ty::Byte))),
    ] {
        let src =
            format!("int Main() {{ let bytes = [b'*']; let target: {ty} = {expr}; return 0; }}");
        let (facts, errors) = analyze_source(&src);
        let start = src.rfind(expr).unwrap();
        let expr = Span::new(start, start + expr.len());
        assert_eq!(errors.len(), 1, "{src}\n{errors:?}");
        assert_eq!((errors[0].code, errors[0].primary), ("E0104", expr));
        assert_eq!(facts.types[&expr], actual);
        assert_eq!(facts.locals[&site(&src, "target")], facts.expected[&expr]);
    }
}

#[test]
fn function_storage_preserves_modes_and_failure_contracts() {
    for body in [
        "let f: fn(int) -> int = Raise;",
        "var f: fn(int) -> int = Plain; f = Raise;",
        "let f: fn(mut int) -> int = Plain;",
    ] {
        let src = format!(
            "enum Fault {{ Bad }}
            int Raise(int x) throws Fault {{ throw Fault.Bad; }}
            int Plain(int x) {{ return x; }}
            int Main() {{ {body} return 0; }}"
        );
        let (facts, errors) = analyze_source(&src);
        assert_eq!(errors.len(), 1, "{src}\n{errors:?}");
        let d = &errors[0];
        assert_eq!(d.code, "E1701");
        assert_ne!(facts.types[&d.primary], facts.expected[&d.primary]);
    }
}

#[test]
fn dictionary_entry_hints_are_independent_and_do_not_replay_effects() {
    for entries in [
        "1: { Touch(); yield None; }, 2: Some(42)",
        "2: Some(42), 1: { Touch(); yield None; }",
    ] {
        let src = format!(
            "void Touch() {{}} int Main() {{
            let map = Dictionary {{ {entries} }}; return map.Get(2) ?? 0; }}"
        );
        let facts = valid(&src);
        assert_eq!(facts.calls["Main"].len(), 1);
        assert_eq!(
            facts.types[&site(&src, "None")],
            Ty::Option(Box::new(Ty::Int))
        );
    }
}

#[test]
fn joins_complete_only_missing_literals_and_visit_typed_operands_once() {
    for (left, right) in [
        ("None", "Some(Get())"),
        ("Some(Get())", "None"),
        ("{ yield None; }", "Some(Get())"),
        ("Some(Get())", "{ yield None; }"),
    ] {
        let src = format!(
            "enum Side {{ A, B }}
            int Get() {{ return 42; }}
            int Read(Side side, bool full) {{
                let x = match (side) {{ Side.A => {left}, Side.B => {right} }};
                let ys = {{ if (full) {{ yield []; }} yield [42]; }};
                if (None != x && x != None) {{ return x ?? 0; }}
                return ys.Count;
            }}
            int Main() {{ return Read(Side.A, true); }}"
        );
        let facts = valid(&src);
        assert_eq!(facts.calls["Read"].len(), 1);
        for (at, _) in src.match_indices("None") {
            let span = Span::new(at, at + 4);
            assert_eq!(facts.types[&span], Ty::Option(Box::new(Ty::Int)));
            assert_eq!(facts.expected[&span], facts.types[&span]);
        }
        assert_eq!(facts.types[&site(&src, "[]")], Ty::List(Box::new(Ty::Int)));
    }
}

#[test]
fn missing_context_cannot_come_from_dead_code_or_a_later_use() {
    for (body, code) in [
        ("let x = None == Some([42]);", "E1501"),
        (
            "let x = { if (true) { yield None; } yield Some(42); };",
            "E1101",
        ),
        ("let x = { if (true) { yield 42; } yield None; };", "E1101"),
        ("let x = []; let y: List<int> = x;", "E1301"),
        ("let x: List<int> = Empty();", "E1002"),
    ] {
        let src = format!("List<T> Empty<T>() {{ return []; }} int Main() {{ {body} return 0; }}");
        let (_, errors) = analyze_source(&src);
        assert!(errors.iter().any(|d| d.code == code), "{src}\n{errors:?}");
    }
}

#[test]
fn two_untyped_options_report_both_operand_sites_once() {
    for op in ["==", "!="] {
        let src = format!("int Main() {{ let x = None {op} None; return 0; }}");
        let (facts, errors) = analyze_source(&src);
        let left = site(&src, "None");
        let start = src.rfind("None").unwrap();
        let right = Span::new(start, start + 4);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!((errors[0].code, errors[0].primary), ("E1101", left));
        assert_eq!(errors[0].related, [(right, "other_operand".into())]);
        assert_eq!(facts.types[&left], Ty::Error);
        assert_eq!(facts.types[&right], Ty::Error);
    }
}

#[test]
fn failed_assignment_does_not_restore_a_moved_owner() {
    for (setup, rhs, code) in [
        ("", "true", "E0104"),
        ("", "StringBuilder(1)", "E0109"),
        ("let broken = Missing();", "broken", "E0103"),
        ("", "move b", "E0203"),
    ] {
        let src = format!(
            "int Main() {{ {setup} var b = StringBuilder(); string.From(move b);
            b = {rhs}; b.Append(\"x\"); return 0; }}"
        );
        let (facts, errors) = analyze_source(&src);
        let read = site(&src, "b.Append").start;
        assert!(errors.iter().any(|d| d.code == code), "{src}\n{errors:?}");
        assert!(
            errors
                .iter()
                .any(|d| d.code == "E0205" && d.primary.start == read),
            "{src}\n{errors:?}"
        );
        assert!(!facts.accesses.iter().any(|a| a.action == "reinitialize"));
    }
    let src = "int Main() { let bad = Missing(); var b = StringBuilder(); string.From(move b);
        b = StringBuilder(); b.Append(\"x\"); return 0; }";
    let (facts, errors) = analyze_source(src);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E0103");
    assert!(facts.accesses.iter().any(|a| a.action == "reinitialize"));
}

#[test]
fn explicit_nullable_handles_keep_their_identity_and_access_rights() {
    let src = "mutable type Node { mut int N; }
        int Main() { var a: Shared<Node>? = null;
        a = shared Node(42); if (let n = a) { return n.N; } return 0; }";
    let facts = valid(src);
    let at = site(src, "null");
    assert_eq!(facts.types[&at], Ty::Null);
    assert_eq!(facts.expected[&at], Ty::Shared("Node".into(), true));
    let bad = src
        .replace("mutable type", "type")
        .replace("mut int", "int");
    let (_, errors) = analyze_source(&bad);
    assert!(
        errors
            .iter()
            .any(|d| d.code == "E0402" && d.primary == site(&bad, "Shared<Node>?"))
    );
}

#[test]
fn an_unrelated_bad_body_does_not_erase_a_method_result() {
    let src = "type Box<T> { T Value; T Get() { return this.Value; } }
        int Other(bool flag) { return flag; }
        int Main() { let box = Box<byte>(b'*'); return box.Get(); }";
    let (facts, errors) = analyze_source(src);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "E0104");
    let call = site(src, "box.Get()");
    assert_eq!(facts.types[&call], Ty::Byte);
    assert_eq!(facts.expected[&call], Ty::Int);
    assert_eq!(
        facts.locals[&site(src, "Get")],
        Ty::Generic("Box".into(), vec![Ty::Param("T".into())])
    );
    assert_eq!(facts.locals[&site(src, "flag")], Ty::Bool);
    assert_eq!(facts.expected[&errors[0].primary], Ty::Int);
    assert_eq!(facts.types[&errors[0].primary], Ty::Bool);
    assert!(!facts.invalid_calls.contains(&call));
    let bad = src.replace("box.Get()", "box.Get(1)");
    let (facts, errors) = analyze_source(&bad);
    let call = site(&bad, "box.Get(1)");
    assert!(
        errors
            .iter()
            .any(|d| d.primary == call && d.code == "E0109")
    );
    assert_eq!(facts.types[&call], Ty::Byte);
    assert!(facts.invalid_calls.contains(&call));
    assert!(!facts.calls.contains_key("Main"));
}
