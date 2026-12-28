use super::*;
use crate::workspace::{Input, Request, Snapshot};

// A names-only snapshot exercises partial evidence without a type checker
// silently completing the very bindings being tested.
fn fixture(src: &str) -> Analysis {
    let fingerprint = crate::fingerprint(src.as_bytes()).unwrap();
    let file = Input {
        path: "main.lite".into(),
        module: "main".into(),
        targets: vec!["main.lite".into()],
        bytes: src.as_bytes().into(),
        text: src.into(),
        tree: crate::parser::parse(src).unwrap(),
        fingerprint: fingerprint.clone(),
        embedded: false,
        invalid: false,
    };
    let snapshot = Snapshot {
        request: Request {
            entry: file.path.clone(),
            ..Request::default()
        },
        root: Default::default(),
        manifest: None,
        targets: BTreeMap::from([(file.path.clone(), file.module.clone())]),
        selected: file.targets.clone(),
        files: vec![file],
        fingerprint,
        truncated: false,
        diagnostics: vec![],
    };
    let index = crate::names::bind(&snapshot);
    Analysis {
        snapshot,
        diagnostics: index.diagnostics.clone(),
        index,
        truncated: false,
        checked: BTreeMap::new(),
        partial: BTreeMap::new(),
        types: Default::default(),
        target_diagnostics: BTreeMap::new(),
    }
}

fn context(name: &str, intent: &str) -> Query {
    Query {
        kind: "context".into(),
        symbol: Some(name.into()),
        intent: Some(intent.into()),
        ..Query::default()
    }
}

#[test]
fn receiver_is_blocked_until_type_evidence_arrives() {
    let src = "type Item { int Read(){return 1;} } int Main(){return Item().Read();}";
    let a = fixture(src);
    let q = Query {
        kind: "resolve".into(),
        offset: src.rfind("Read"),
        ..Query::default()
    };
    assert!(select(&a, &q).is_empty());
    let (code, v) = run(&a, &q).unwrap();
    assert_eq!(code, 1);
    assert_eq!(v["resolution"], "deferred");
    assert_eq!(v["coverage"]["blocked"][0]["reason"], "receiver_type");
    assert!(v["symbol"].is_null());
}

#[test]
fn context_uses_call_ast_and_bounds_complete_json_including_lf() {
    let a = fixture(
        "enum Fault { Bad } int Read(mut int i) throws Fault { return i; }
    int Work(mut int i) throws Fault { return Read(mut i)?(Fault.Bad); }
    int Main() { var n=2; return match (Read(mut n)) { Ok(x) => x, Err(_) => 0 }; }",
    );
    let mut q = context("main.Read", "change-signature");
    let (status, v) = run(&a, &q).unwrap();
    assert_eq!(status, 0, "{v}");
    assert_eq!(v["contract"]["params"][0]["mode"], "mut");
    assert_eq!(v["contract"]["throws"], "Fault");
    assert!(v["contract"]["effects"].is_null());
    assert_eq!(v["references"][0]["arguments"][0]["mode"], "mut");
    assert_eq!(v["references"][0]["error_handling"], "map");
    assert_eq!(v["references"][0]["mapping"]["name"], "Fault.Bad");
    assert_eq!(v["references"][1]["error_handling"], "match");
    q.max_bytes = Some(v.to_string().len() + 1);
    assert_eq!(run(&a, &q).unwrap().1, v);
    q.max_bytes = Some(v.to_string().len());
    let (_, page) = run(&a, &q).unwrap();
    assert_eq!(page["page"]["returned"], 1);
    assert_eq!(page["page"]["truncated"], true);
    q.cursor = Some(page["page"]["next_cursor"].as_str().unwrap().into());
    let next = run(&a, &q).unwrap().1;
    assert_eq!(next["references"][0], v["references"][1]);
    q.cursor.as_mut().unwrap().push('0');
    assert!(run(&a, &q).is_err());
}

#[test]
fn extend_groups_match_patterns_without_counting_variant_construction() {
    let src = "enum A { X, Y } enum B { X, Y }
        int Main() { let value=A.X; return match (value) { A.X => 1, A.Y => 0 }; }";
    let a = fixture(src);
    let (status, v) = run(&a, &context("main.A", "extend")).unwrap();
    assert_eq!(status, 0, "{v}");
    assert_eq!(v["members"].as_array().unwrap().len(), 2);
    assert_eq!(v["matches"].as_array().unwrap().len(), 1);
    assert_eq!(v["matches"][0]["start"], src.find("match").unwrap());
    assert_eq!(v["matches"][0]["patterns"][1]["variant"], "Y");
    assert_eq!(
        run(&a, &context("main.B", "extend")).unwrap().1["matches"],
        json!([])
    );
    let (_, ambiguous) = run(&a, &context("X", "inspect")).unwrap();
    assert_eq!(ambiguous["resolution"], "ambiguous");
    assert_eq!(ambiguous["candidates"][1]["qualified"], "main.B.X");
}
