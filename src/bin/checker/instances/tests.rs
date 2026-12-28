use super::*;
use lite::workspace::{Overlay, Request};

fn analyze(source: &str, library: bool) -> Analysis {
    let req = Request {
        entry: "tests/checker/hand/box/main.lite".into(),
        api: library,
        no_gc: true,
        ..Request::default()
    };
    let overlay = Overlay::from([("main.lite".into(), source.as_bytes().to_vec())]);
    lite::analysis::analyze(&req, &overlay).unwrap()
}

fn all_rows(source: &str, library: bool) -> Vec<Value> {
    let analysis = analyze(source, library);
    let mut bytes = vec![];
    write(&analysis, false, &mut bytes).unwrap();
    String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect()
}

#[test]
fn only_failed_origins_block_a_shared_call_site() {
    let src = r#"
        enum Failure { Bad }
        int Fail(int n) throws Failure { throw Failure.Bad; }
        int OkValue(int n) { return n; }
        int Apply(fn(int) -> int f) { return f(3); }
        int Main() { let bad: fn(int) -> int = Fail; return Apply(bad); }"#;
    let blocked = |source: &str| {
        let analysis = analyze(source, false);
        let index = names::bind(&analysis.snapshot);
        let view = View::new(&analysis, &analysis.snapshot.selected[0], &index);
        view.instances(&mut Rows::default())
    };
    let at = src.find("f(3)").unwrap();
    assert_eq!(blocked(src), BTreeSet::from([Span::new(at, at + 4)]));
    let rows = events(src, false);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "direct").count(), 1);
    assert!(
        !rows
            .iter()
            .any(|r| r["kind"] == "indirect" || r["kind"] == "address")
    );
    assert_eq!(
        rows.iter()
            .filter(|r| r["event"] == "Effects" && r["status"] == "blocked")
            .count(),
        2
    );

    let mixed = src.replace("Apply(bad);", "Apply(bad) + Apply(OkValue);");
    assert!(blocked(&mixed).is_empty());
    let rows = events(&mixed, false);
    let indirect: Vec<_> = rows.iter().filter(|r| r["kind"] == "indirect").collect();
    assert_eq!(indirect.len(), 1);
    assert_eq!(
        indirect[0]["declaration"]["start"],
        src.find("OkValue").unwrap()
    );
    assert!(rows.iter().any(|r| r["event"] == "Effects"
        && r["start"] == src.find("Apply").unwrap()
        && r["status"] == "blocked"));
}

#[test]
fn an_address_only_callback_parameter_has_no_caller() {
    let src =
        "int Invoke(fn() -> int f) { return f(); } int Main() { let keep = Invoke; return 0; }";
    let rows = events(src, false);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "address").count(), 1);
    assert!(
        !rows
            .iter()
            .any(|r| r["kind"] == "indirect" || r["status"] == "blocked")
    );
}

fn events(source: &str, library: bool) -> Vec<Value> {
    all_rows(source, library)
        .into_iter()
        .filter(|r| {
            matches!(
                r["event"].as_str(),
                Some("Instance" | "CallEdge" | "Effects")
            )
        })
        .collect()
}

#[test]
fn incompatible_binding_keeps_the_address_and_blocks_only_execution() {
    let declarations = r#"
        enum Fault { Bad }
        mutable type Cell { mut Shared<Cell>? Next; }
        int Raise(int n) throws Fault {
            var c = shared Cell(null);
            print("not called");
            throw Fault.Bad;
        }
        int Known() { return 1; }
    "#;
    let main = r#"
        int Main() {
            let source = Raise;
            let f: fn(int) -> int = source;
            let alias = f;
            return Known() + alias(42);
        }
    "#;
    for src in [
        format!("{declarations}{main}"),
        format!("// 源\r\n{main}{declarations}"),
    ] {
        let rows = all_rows(&src, false);
        let address = src.find("Raise;").unwrap();
        let declaration = src.find("Raise(").unwrap();
        let use_site = src.find("alias(42)").unwrap();
        let row = |event: &str, at: usize| {
            rows.iter()
                .find(|r| r["event"] == event && r["start"] == at)
                .unwrap()
        };
        let raw = row("Expression", src.find("source;").unwrap());
        assert_eq!(raw["type"], "fn(int) -> int throws Fault");
        assert_eq!(raw["expected"], "fn(int) -> int");
        assert_eq!(
            row("Declaration", src.find("f: fn").unwrap())["type"],
            "fn(int) -> int"
        );
        let taken = row("CallEdge", address);
        assert_eq!(taken["kind"], "address");
        assert_eq!(taken["declaration"]["start"], declaration);
        assert!(
            !rows
                .iter()
                .any(|r| r["event"] == "CallEdge" && r["start"] == use_site)
        );
        assert_eq!(
            row("Call", use_site)["declaration"]["start"],
            src.find("alias =").unwrap()
        );
        assert_eq!(row("Call", use_site)["valid"], false);
        // The callable name and the invocation start at the same byte.
        let expr = |text: &str| {
            rows.iter()
                .find(|r| {
                    r["event"] == "Expression"
                        && r["start"] == use_site
                        && r["end"] == use_site + text.len()
                })
                .unwrap()
        };
        assert_eq!(expr("alias")["status"], "known");
        assert_eq!(expr("alias(42)")["status"], "blocked");
        assert_eq!(
            row("CallEdge", src.find("Known() +").unwrap())["kind"],
            "direct"
        );
        let effect = row("Effects", src.find("Main").unwrap());
        assert_eq!(effect["status"], "blocked");
        assert_eq!(effect["io"], json!([]));
        assert_eq!(effect["path"][0]["start"], address);
        assert_eq!(row("Effects", declaration)["io"], json!(["stdout"]));
    }
}

#[test]
fn failed_rebinding_does_not_poison_a_later_valid_assignment() {
    let src = r#"
        int Good(int n) { return n; }
        int Bad(bool flag) { print("wrong"); return 0; }
        int Main() {
            var f = Good;
            f = Bad;
            let x = f(1);
            f = Good;
            return x + f(2);
        }"#;
    let rows = events(src, false);
    let edges: Vec<_> = rows.iter().filter(|r| r["kind"] == "indirect").collect();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["start"], src.find("f(2)").unwrap());
    assert_eq!(edges[0]["declaration"]["start"], src.find("Good").unwrap());
    assert!(rows.iter().any(|r| r["event"] == "Effects"
        && r["start"] == src.find("Main").unwrap()
        && r["status"] == "blocked"
        && r["io"] == json!([])));
}

#[test]
fn rejected_result_conversion_preserves_a_valid_invocation() {
    let src = r#"
        int Value() { print("run"); return 3; }
        int Main() { let v: bool = Value(); return 0; }"#;
    let valid = events(&src.replace("v: bool", "v: int "), false);
    assert_eq!(events(src, false), valid);
    let rows = all_rows(src, false);
    let call = src.rfind("Value").unwrap();
    assert!(
        rows.iter()
            .any(|r| r["event"] == "Call" && r["start"] == call && r["valid"] == true)
    );
    assert!(
        rows.iter()
            .any(|r| r["event"] == "Expression" && r["start"] == call && r["status"] == "error")
    );
    assert!(
        valid
            .iter()
            .any(|r| r["kind"] == "direct" && r["start"] == src.rfind("Value").unwrap())
    );
    assert!(valid.iter().any(|r| r["event"] == "Effects"
        && r["start"] == src.find("Main").unwrap()
        && r["status"] == "known"
        && r["io"] == json!(["stdout"])));
    let bad_call = events(&src.replace("Value();", "Value(3);"), false);
    assert!(!bad_call.iter().any(|r| r["event"] == "CallEdge"));
}

#[test]
fn valid_dispatch_survives_a_bad_neighbor_and_a_bad_argument() {
    let src = r#"
        interface Read { int Get(); }
        type Item : Read { pub int Get() { print("read"); return 5; } }
        int Inspect<T>(T t) where T : Read { return t.Get(); }
        int Main() { return Inspect(Item()); }"#;
    let valid = events(src, false);
    assert_eq!(
        valid,
        events(&format!("{src} int Other() {{ return false; }}"), false)
    );
    assert_eq!(valid.len(), 8);
    let dispatch = valid.iter().find(|r| r["kind"] == "dispatch").unwrap();
    assert_eq!(
        dispatch["declaration"]["start"],
        src.find("Get() {").unwrap()
    );
    assert_eq!(dispatch["caller_arguments"], json!(["Item"]));
    let broken = events(
        &src.replace("return Inspect", "Inspect(7); return Inspect"),
        false,
    );
    assert_eq!(broken.iter().filter(|r| r["kind"] == "direct").count(), 1);
    let main = broken
        .iter()
        .find(|r| r["event"] == "Effects" && r["start"] == src.find("Main").unwrap())
        .unwrap();
    assert_eq!(main["status"], "blocked");
    assert_eq!(main["io"], json!(["stdout"]));
}

#[test]
fn address_only_body_has_its_own_edges_but_no_execution_in_parent() {
    let src = r#"
        mutable type Cell { mut Shared<Cell>? Link; }
        int New() { var x = shared Cell(null); print("allocated"); return 1; }
        int Factory() { return New(); }
        int Main() { let maker = Factory; return 0; }"#;
    let rows = events(src, false);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "address").count(), 1);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "direct").count(), 1);
    let main = rows
        .iter()
        .find(|r| r["event"] == "Effects" && r["start"] == src.find("Main").unwrap())
        .unwrap();
    assert_eq!(main["io"], json!([]));
    assert_eq!(main["requires_gc"], true);
    assert_eq!(main["path"].as_array().unwrap().len(), 3);
    assert_eq!(main["path"][0]["start"], src.rfind("Factory").unwrap());
    assert_eq!(main["path"][1]["start"], src.rfind("New").unwrap());
    assert_eq!(main["path"][2]["start"], src.find("shared").unwrap());
}

#[test]
fn lambda_splits_enclosing_owner_and_method_arguments() {
    let src = r#"
        type Box<T> { T Item;
            U Pick<U>(U value) { let f: fn(U) -> U = x => x; return f(value); }
        }
        int Main() {
            let a = Box<string>(""); let b = Box<byte>(b'a');
            return a.Pick<int>(7) + b.Pick<int>(5);
        }"#;
    let rows = events(src, false);
    for owner in ["byte", "string"] {
        assert!(rows.iter().any(|r| r["event"] == "Instance"
            && r["declaration"]["kind"] == "lambda"
            && r["receiver_type"] == ""
            && r["owner_arguments"] == json!([owner])
            && r["type_arguments"] == json!(["int"])));
        assert!(rows.iter().any(|r| r["kind"] == "indirect"
            && r["arguments"] == json!([owner, "int"])
            && r["caller_arguments"] == r["arguments"]));
    }
}

#[test]
fn callback_return_is_resolved_before_selecting_address_dependencies() {
    let src = r#"
        int Value() { return 1; }
        fn() -> int Make() { return Value; }
        int Invoke(fn() -> int f) { return f(); }
        int Main() { let run = Invoke; return run(Make()); }"#;
    let rows = events(src, false);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "indirect").count(), 2);
    assert!(
        rows.iter()
            .all(|r| !r["declaration"].is_null() && r["status"] != "blocked")
    );
    let library = events("pub int Run(fn() -> int f) { return f()+f(); }", true);
    assert_eq!(
        library
            .iter()
            .filter(|r| r["kind"] == "indirect" && r["declaration"].is_null())
            .count(),
        2
    );
    assert!(
        library
            .iter()
            .any(|r| r["event"] == "Effects" && r["status"] == "blocked" && r["path"] == json!([]))
    );
}

#[test]
fn repeated_callback_observes_written_function() {
    let src = r#"
        int A() { return 0; }
        int B() { print("B"); return 1; }
        void Twice(borrow mut fn() -> void f) { f(); f(); }
        int Main() {
            var next = A;
            Twice([mut next] () => { next(); next = B; });
            return 0;
        }"#;
    let rows = events(src, false);
    let at = src.find("next()").unwrap();
    assert_eq!(
        rows.iter()
            .filter(|r| r["kind"] == "indirect" && r["start"] == at)
            .count(),
        2
    );
    assert!(rows.iter().any(|r| r["event"] == "Effects"
        && r["start"] == src.find("Main").unwrap()
        && r["io"] == json!(["stdout"])));
}

#[test]
fn specialization_limits_survive_an_unrelated_error() {
    let src = r#"
        int Expand<T>(T item) { return Expand([item]); }
        int Main() { return Expand(1); }
        int Broken() { return true; }"#;
    let rows = events(src, false);
    assert_eq!(rows.iter().filter(|r| r["event"] == "Instance").count(), 2);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "direct").count(), 1);
    assert!(
        rows.iter()
            .filter(|r| r["event"] == "Effects")
            .all(|r| r["status"] == "blocked")
    );
    let finite = events(
        r#"
        int Repeat<T>(T x, bool done) { if (done) { return 4; } return Repeat(4, true); }
        int Main() { return Repeat(false, false); }
        int Broken() { return true; }"#,
        false,
    );
    assert_eq!(
        finite.iter().filter(|r| r["event"] == "Instance").count(),
        3
    );
    assert_eq!(finite.iter().filter(|r| r["kind"] == "direct").count(), 3);
    assert!(
        finite
            .iter()
            .filter(|r| r["event"] == "Effects")
            .all(|r| r["status"] == "known")
    );
}
