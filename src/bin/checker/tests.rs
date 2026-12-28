use super::*;
use lite::workspace::{Overlay, Request};

fn analyze(source: &str) -> Analysis {
    let request = Request {
        entry: "tests/checker/hand/box/main.lite".into(),
        no_gc: true,
        ..Request::default()
    };
    lite::analysis::analyze(
        &request,
        &Overlay::from([("main.lite".into(), source.as_bytes().to_vec())]),
    )
    .unwrap()
}

fn events(a: &Analysis, code: u8) -> Vec<Value> {
    let mut stream = vec![];
    assert_eq!(write(a, false, &mut stream).unwrap(), code);
    assert_eq!(stream.last(), Some(&b'\n'));
    assert!(!stream.contains(&b'\r'));
    let mut rows = String::from_utf8(stream)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    let summary = rows.pop().unwrap();
    let mut one = vec![];
    assert_eq!(write(a, true, &mut one).unwrap(), code);
    assert_eq!(serde_json::from_slice::<Value>(&one).unwrap(), summary);
    assert_eq!(summary["event"], "Summary");
    let mut rest = rows.as_slice();
    for family in EVENTS {
        let n = summary["counts"][family].as_u64().unwrap() as usize;
        assert!(rest[..n].iter().all(|r| r["event"] == family));
        rest = &rest[n..];
    }
    assert!(rest.is_empty());
    rows
}

#[test]
fn error_in_another_body_preserves_generic_result_and_widening() {
    let a = analyze(
        "type Cell<T> { T X; T Read() { return this.X; } }
        int Main() { return 0; }
        int Unused() { let c = Cell<byte>(b'!'); return c.Read(); }
        int Bad() { return false; }",
    );
    let rows = events(&a, 1);
    assert!(rows.iter().all(|r| r["targets"] == json!(["main"])));
    assert!(rows.iter().any(|r| r["event"] == "Call"
        && r["result_type"] == "byte"
        && r["valid"] == true
        && r["owner_arguments"] == json!(["byte"])));
    assert!(rows.iter().any(|r| r["event"] == "Conversion"
        && r["kind"] == "numeric_widening"
        && r["role"] == "return"));
    assert_eq!(
        rows.iter()
            .filter(|r| r["event"] == "Diagnostic" && r["code"] == "E0104")
            .count(),
        1
    );
    assert!(rows.iter().all(|r| r["event"] != "CallEdge"));
}

#[test]
fn invalid_calls_retain_signatures_but_not_executable_edges() {
    let a = analyze(
        "enum Failure { Failed }
        T Read<T>(T x) throws Failure { return x; }
        int Main() { return Read<int>(42); }",
    );
    let rows = events(&a, 1);
    let call = rows.iter().find(|r| r["event"] == "Call").unwrap();
    assert_eq!(call["valid"], false);
    assert_eq!(call["result_type"], "int");
    assert_eq!(call["throws"], "Failure");
    assert_eq!(call["type_arguments"], json!(["int"]));
    assert!(rows.iter().all(|r| r["event"] != "CallEdge"));
}

#[test]
fn contextual_values_and_unwrapped_receivers_keep_distinct_roles() {
    let rows = events(
        &analyze(
            "type Item { int Get() { return 4; } }
        int Main() { let x: Item? = None; return x?.Get() ?? 1; }",
        ),
        0,
    );
    assert!(rows.iter().any(|r| r["event"] == "Conversion"
        && r["kind"] == "contextual"
        && r["to"] == "Option<Item>"
        && r["role"] == "initializer"));
    assert!(rows.iter().any(|r| r["event"] == "Call"
        && r["receiver_type"] == "Item"
        && r["result_type"] == "Option<int>"
        && r["valid"] == true));
    assert!(rows.iter().any(|r| r["event"] == "Expression"
        && r["role"] == "receiver"
        && r["type"] == "Option<Item>"));
}

#[test]
fn rejected_capability_retains_only_the_constructor_signature() {
    let rows = events(
        &analyze(
            "int Build<K>(K k) where K : Equatable {
        let xs = Set<K>(); return 0;
    } int Main() { return 0; }",
        ),
        1,
    );
    let call = rows.iter().find(|r| r["event"] == "Call").unwrap();
    assert_eq!(call["result_type"], "Set<K>");
    assert_eq!(call["owner_arguments"], json!(["K"]));
    assert_eq!(call["valid"], false);
    assert!(
        rows.iter()
            .any(|r| r["event"] == "Diagnostic" && r["code"] == "E1501")
    );
    assert!(rows.iter().any(|r| r["event"] == "Expression"
        && r["start"] == call["start"]
        && r["type"] == ""
        && r["status"] != "known"));
}

#[test]
fn missing_value_is_not_a_missing_import() {
    let source = "int Main() { return unknown.Size; }";
    let a = analyze(source);
    assert_eq!(a.diagnostics.len(), 1);
    assert_eq!(a.diagnostics[0].code, "E0103");
    let all = events(&a, 1);
    let item = all.iter().find(|r| r["event"] == "Binding").unwrap();
    assert_eq!(item["start"], source.find("Size").unwrap());
    assert_eq!(item["status"], "blocked");
    assert_eq!(item["reason"], "receiver_type");
    assert!(item["declaration"].is_null());
}

#[test]
fn failed_builtin_lookup_cannot_supply_a_binding() {
    let rows = events(
        &analyze("int Main() { let xs=[1]; return xs.Unknown(); }"),
        1,
    );
    let binding = rows.iter().find(|r| r["event"] == "Binding").unwrap();
    assert_eq!(binding["status"], "blocked");
    assert!(binding["declaration"].is_null());
    let call = rows.iter().find(|r| r["event"] == "Call").unwrap();
    assert!(call["declaration"].is_null());
    assert_eq!(call["valid"], false);
}

#[test]
fn conversion_status_does_not_depend_on_the_diagnostic_budget() {
    let request = Request {
        entry: "tests/checker/hand/box/main.lite".into(),
        no_gc: true,
        ..Request::default()
    };
    let mut source = String::from("int Main() { return 0; }\n");
    for n in 0..512 {
        source.push_str(&format!("int Broken{n}() {{ return true; }}\n"));
    }
    let overlay = Overlay::from([("main.lite".into(), source.into_bytes())]);
    let cli = lite::analysis::analyze(&request, &overlay).unwrap();
    let wire = lite::analysis::analyze_events(&request, &overlay).unwrap();
    assert!(cli.truncated && wire.truncated);
    assert_eq!(cli.diagnostics.len(), 100);
    assert_eq!(wire.diagnostics.len(), 500);
    for analysis in [&cli, &wire] {
        let result = events(analysis, 1);
        for family in ["Body", "Expression"] {
            assert_eq!(
                result
                    .iter()
                    .filter(|e| e["event"] == family && e["status"] == "error")
                    .count(),
                512
            );
        }
    }
}

#[test]
fn dead_return_after_infinite_loop_never_transfers_a_result() {
    let text =
        "string F() { while (true) { return \"first\"; } return \"dead\"; } int Main(){return 0;}";
    let rows = events(&analyze(text), 0);
    let transfers: Vec<_> = rows
        .iter()
        .filter(|r| r["event"] == "Cleanup" && r["action"] == "transfer")
        .collect();
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0]["start"], text.find("return").unwrap());
}

#[test]
fn cleanup_uses_reverse_acquisition_order() {
    let a = analyze("int Main() { var a=StringBuilder(); var b=StringBuilder(); return 0; }");
    let rows = events(&a, 0);
    let exits = rows
        .iter()
        .filter(|r| r["event"] == "Cleanup" && r["exit"] == "return")
        .collect::<Vec<_>>();
    assert_eq!(exits.len(), 2);
    assert_eq!(
        (exits[0]["path"].as_str(), exits[1]["path"].as_str()),
        (Some("b"), Some("a"))
    );
    assert_eq!(exits[0]["ordinal"], 0);
    assert_eq!(exits[1]["ordinal"], 1);
}

#[test]
fn execution_and_address_taken_are_different_edges() {
    let a = analyze(
        "int Value() { return 7; } int Run(fn() -> int f) { return f(); }
        int Main() { return Run(Value); }",
    );
    let rows = events(&a, 0);
    for kind in ["direct", "indirect", "address"] {
        assert_eq!(
            rows.iter()
                .filter(|r| r["event"] == "CallEdge" && r["kind"] == kind)
                .count(),
            1
        );
    }
}

#[test]
fn project_evidence_is_never_filled_from_a_different_target() {
    let req = Request {
        entry: "tests/fixtures/v04/selfhost/lite.toml".into(),
        project: true,
        all: true,
        ..Request::default()
    };
    let mut overlay = Overlay::new();
    for target in ["lexer", "parser", "resolver"] {
        let source = if target == "resolver" {
            "int Extra() { return 3; }"
        } else {
            "import semantics.names; int Main() { return names.Size(); }"
        };
        overlay.insert(
            format!("src/cmd/{target}/main.lite"),
            source.as_bytes().to_vec(),
        );
    }
    overlay.insert(
        "src/semantics/names/names.lite".into(),
        b"pub int Size() { let xs = [1]; return xs.Count; }".to_vec(),
    );
    let mut a = lite::analysis::analyze(&req, &overlay).unwrap();
    let rows = events(&a, 1);
    let diag = rows.iter().find(|r| r["event"] == "Diagnostic").unwrap();
    assert_eq!(diag["targets"], json!(["resolver"]));
    assert_eq!(
        rows.iter()
            .filter(|r| r["event"] == "Instance" && r["declaration"]["module"] != "semantics.names")
            .count(),
        2
    );
    assert!(
        rows.iter()
            .filter(|r| r["event"] == "Instance")
            .all(|r| r["targets"] != json!(["resolver"]))
    );
    let binding = rows.iter().find(|r| r["event"] == "Binding").unwrap();
    assert_eq!(binding["targets"], json!(["lexer", "parser"]));
    assert_eq!(binding["declaration"], json!({"builtin":"List<int>.Count"}));
    // Inject a hole into one target after the shared index is complete.
    // A cached consensus would hide this gap in the second projection.
    a.checked.get_mut("parser").unwrap().facts.builtins.clear();
    let rows = events(&a, 1);
    let bindings = rows
        .iter()
        .filter(|r| r["event"] == "Binding")
        .collect::<Vec<_>>();
    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings[0]["targets"], json!(["lexer"]));
    assert_eq!(bindings[0]["status"], "known");
    assert_eq!(bindings[1]["targets"], json!(["parser"]));
    assert_eq!(bindings[1]["status"], "blocked");
    assert!(bindings[1]["declaration"].is_null());
}

#[test]
fn library_mode_is_explicit_and_file_only() {
    let parse = |s: &str| crate::options(s.split_whitespace().map(str::to_owned));
    assert!(parse("--library entry.lite --count-only").unwrap().0.api);
    for args in [
        "--library --project lite.toml",
        "--project lite.toml --target p --all-targets",
        "main.lite --target p",
        "main.lite --no-gc --no-gc",
        "--library",
        "--count-only",
    ] {
        assert!(parse(args).is_err());
    }
}
