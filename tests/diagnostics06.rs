//! A13 checks semantic facts before either diagnostic renderer runs.
use lite::{
    analysis::analyze,
    ast::Span,
    type_pool::Status,
    workspace::{Overlay, Request},
};
use serde_json::Value;

fn span(pair: &Value) -> Span {
    Span::new(
        pair[0].as_u64().unwrap() as usize,
        pair[1].as_u64().unwrap() as usize,
    )
}

#[test]
fn diagnostic_witnesses_preserve_independent_operands() {
    let cases: Value = serde_json::from_str(include_str!("v06/diagnostics/expected.json")).unwrap();
    for (case, want) in cases.as_object().unwrap() {
        let file = format!("{case}.lite");
        let request = Request {
            entry: format!("tests/v06/diagnostics/{file}"),
            no_gc: true,
            ..Request::default()
        };
        let a = analyze(&request, &Overlay::new()).unwrap();
        assert!(!a.ok() && a.checked.is_empty(), "{case}");
        let [d] = a.diagnostics.as_slice() else {
            panic!("{case}: {:?}", a.diagnostics);
        };
        assert_eq!(d.code, want["code"], "{case}");
        assert_eq!(d.primary, span(&want["primary"]), "{case}");
        assert_eq!(
            d.related.iter().map(|(site, _)| *site).collect::<Vec<_>>(),
            want["related"]
                .as_array()
                .unwrap()
                .iter()
                .map(span)
                .collect::<Vec<_>>(),
            "{case}"
        );
        for fact in want["expressions"].as_array().unwrap() {
            let at = span(fact);
            let (id, operand) = a
                .types
                .bodies(&file)
                .flat_map(|(_, body)| body.operands())
                .find(|(_, operand)| operand.site == at)
                .unwrap_or_else(|| panic!("{case} missing operand {at:?}"));
            let status = match fact[2].as_str().unwrap() {
                "known" => Status::Known,
                "error" => Status::Error,
                "blocked" => Status::Blocked,
                other => panic!("unexpected status {other}"),
            };
            assert!(operand.actual.is_some(), "{case} {at:?}");
            assert_eq!(a.operand_status(&file, id), Some(status), "{case} {at:?}");
            assert_eq!(
                a.operand_result(&file, id).is_some(),
                status == Status::Known,
                "{case} {at:?}"
            );
        }
    }
}

#[test]
fn gc_witness_follows_argument_evaluation_even_in_a_conditional_body() {
    let source = include_str!("v06/diagnostics/conditional.lite");
    let errors = lite::check(source, true).unwrap_err();
    let [d] = errors.as_slice() else {
        panic!("{errors:?}")
    };
    assert_eq!(d.code, "E0501");
    assert_eq!(&source[d.primary.start..d.primary.end], "shared Node(null)");
    assert_eq!(d.gc_path.len(), 1);
    assert_eq!(d.gc_path[0].1, d.primary);
    assert_eq!(
        d.related
            .iter()
            .map(|(s, _)| &source[s.start..s.end])
            .collect::<Vec<_>>(),
        [
            "Main",
            "shared Node(shared Node(shared Node(null)))",
            "shared Node(shared Node(null))"
        ]
    );
    lite::check(source, false).unwrap();
}

#[test]
fn grouped_block_exit_ignores_braces_in_line_comments() {
    let source = include_str!("v06/diagnostics/yield.lite")
        .replace("let x = {", "let x = ({")
        .replace("    };", "    // }\n    } // another }\n    );");
    let errors = lite::check(&source, true).unwrap_err();
    let [d] = errors.as_slice() else {
        panic!("{errors:?}")
    };
    let end = source.find("} // another").unwrap();
    assert_eq!(d.primary, Span::new(end, end + 1));
    assert_eq!(d.code, "E0704");
}

#[test]
fn restored_ownership_and_full_yield_paths_are_accepted() {
    for src in [
        include_str!("v06/diagnostics/moved.lite").replace("return b.Count + 20;", "return 21;"),
        include_str!("v06/diagnostics/copy.lite")
            .replace("let xs = b;", "let xs = List<int>.From(move b);"),
        include_str!("v06/diagnostics/boundary.lite")
            .replace("return b.Count;", "return values[0];"),
        include_str!("v06/diagnostics/yield.lite").replace("yield 42; }", "yield 42; } yield 0;"),
    ] {
        lite::check(&src, true).unwrap();
    }
}
