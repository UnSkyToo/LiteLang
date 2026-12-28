use super::*;

// Use an existing source identity. All fixture bytes live in the overlay.
fn fixture(text: &str) -> Analysis {
    let request = workspace::Request {
        entry: "examples/add.lite".into(),
        ..Default::default()
    };
    let overlay = workspace::Overlay::from([("add.lite".into(), text.as_bytes().to_vec())]);
    analysis::analyze(&request, &overlay).unwrap()
}

#[test]
fn shared_method_has_distinct_static_contracts() {
    let a = fixture(
        "interface Reader { int Read(); }
         interface Other { int Read(); }
         type Both : Reader, Other { pub int Read() { return 42; } }
         int One<T>(T x) where T : Reader { return x.Read(); }
         int Two<T>(T x) where T : Other { return x.Read(); }
         int Main() { return One(Both()) + Two(Both()); }",
    );
    assert!(a.ok(), "{:?}", a.diagnostics);
    let q = Query {
        kind: "impact".into(),
        symbol: Some("add.Reader".into()),
        ..Default::default()
    };
    let (code, report) = run(&a, &q).unwrap();
    assert_eq!(code, 0, "{report}");
    let calls = report["actual_calls"].as_array().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["instance"], "One<Both>");
    assert_eq!(calls[0]["callee"], "Both.Read");
}

#[test]
fn changed_mapping_survives_an_unrelated_error() {
    let text = "enum Fault { Bad, New }
        int Read(mut int i) throws Fault { return i; }
        int Work(mut int i) throws Fault { return Read(mut i)?(Fault.Bad); }
        int Main() { return Missing(); }";
    let before = fixture(text);
    let after = fixture(&text.replace("Fault.Bad", "Fault.New"));
    let edits = diff::Edits::default();
    let rows = edits.compare(source::calls(&before), source::calls(&after));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["before"]["error_mapping"], "Fault.Bad");
    assert_eq!(rows[0]["after"]["error_mapping"], "Fault.New");
    assert_eq!(rows[0]["after"]["argument_modes"], json!(["mut"]));
    assert!(after.checked.is_empty());
}
