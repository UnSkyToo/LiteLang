use super::*;
use crate::{
    analysis::analyze,
    workspace::{Overlay, Request},
};

fn analyze_text(src: &str) -> Analysis {
    let request = Request {
        entry: "examples/add.lite".into(),
        no_gc: true,
        ..Default::default()
    };
    analyze(
        &request,
        &Overlay::from([("add.lite".into(), src.as_bytes().to_vec())]),
    )
    .unwrap()
}

fn at(kind: &str, offset: usize) -> Query {
    Query {
        kind: kind.into(),
        offset: Some(offset),
        why: kind == "type",
        ..Default::default()
    }
}

fn rule<'a>(out: &'a Value, rule: &str) -> &'a Value {
    out["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule"] == rule)
        .unwrap_or_else(|| panic!("missing {rule}: {out}"))
}

#[test]
fn byte_coordinates_select_exact_operand_operator_and_parent() {
    let src =
        "int Id(int x){return x;} int Main(){let text=\"中文\";return Id(Id(1) // + 2\n + 3);}";
    let a = analyze_text(src);
    assert!(a.ok(), "{:?}", a.diagnostics);
    let plus = src.rfind('+').unwrap();
    let call = src.find("Id(1)").unwrap();
    let (_, operand) = typed(&a, &at("type", call + 3)).unwrap();
    assert_eq!(operand["selected"]["role"], "argument");
    assert_eq!(operand["selected"]["parent"]["start"], call);
    assert_eq!(operand["selected"]["parent"]["end"], call + 5);
    let (code, op) = typed(&a, &at("type", plus)).unwrap();
    assert_eq!(code, 0, "{op}");
    assert_eq!(op["selected"]["role"], "operator");
    assert_eq!(op["selected"]["expression"]["start"], call);
    assert_eq!(op["actual"]["type"], "int");
    for off in [plus - 1, src.find('+').unwrap(), src.len()] {
        assert_eq!(
            typed(&a, &at("type", off)).unwrap().1["resolution"],
            "missing"
        );
    }
    let exact = |x, y| Query {
        kind: "type".into(),
        span: Some((x, y)),
        ..Default::default()
    };
    assert_eq!(
        typed(&a, &exact(call, call + 5)).unwrap().1["call"]["site"]["end"],
        call + 5
    );
    assert_eq!(
        typed(&a, &exact(call, call + 4)).unwrap().1["resolution"],
        "missing"
    );
    let han = src.find('中').unwrap();
    assert!(typed(&a, &exact(han, han + 1)).is_err());
    assert!(typed(&a, &at("type", han + 2)).is_err());
    assert_eq!(
        typed(&a, &at("type", han)).unwrap().1["actual"]["type"],
        "string"
    );
}

#[test]
fn partial_target_keeps_legal_conversion_but_rejects_bad_arity() {
    let src = "type Box<T> {\n    T Value;\n    T Get() { return this.Value; }\n}\nint Other() { return true; }\nint Main() {\n    let box = Box<byte>(b'*');\n    return box.Get();\n}\n";
    let a = analyze_text(src);
    assert!(!a.ok());
    let (code, v) = typed(&a, &at("type", 152)).unwrap();
    assert_eq!(code, 1);
    assert_eq!(v["call"]["valid"], true, "{v}");
    assert_eq!(v["call"]["declaration"]["start"], 33);
    assert_eq!(v["actual"]["type"], "byte");
    assert_eq!(v["expected"]["type"], "int");
    assert_eq!(v["conversion"]["kind"], "numeric_widening");
    assert!(v["diagnostic"].is_null());
    let b = analyze_text(&src.replace("box.Get()", "box.Get(1)"));
    let (_, v) = typed(&b, &at("type", 152)).unwrap();
    assert_eq!(v["call"]["valid"], false);
    assert_eq!(v["call"]["declaration"]["start"], 33);
    assert!(v["converted"].is_null());
}

#[test]
fn conflict_never_claims_an_argument_is_a_requirement_and_ref_expires() {
    let src = "T Pick<T>(T a, T b) { return a; }\n\nint Other() { return 4200; }\n\nint Main() {\n    let value = Pick(b'A', 66);\n    return value;\n}\n";
    for (src, types) in [
        (src.to_owned(), ["byte", "int"]),
        (src.replace("b'A', 66", "66, b'A'"), ["int", "byte"]),
    ] {
        let a = analyze_text(&src);
        let q = Query {
            kind: "type".into(),
            span: Some((94, 108)),
            why: true,
            ..Default::default()
        };
        let (code, v) = typed(&a, &q).unwrap();
        assert_eq!(code, 1);
        assert_eq!(v["diagnostic"]["reason"], "inference_conflict", "{v}");
        assert_eq!(rule(&v, "type_parameter")["declaration"]["start"], 7);
        let contributors = v["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["rule"] == "argument_inference")
            .map(|e| e["type"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(contributors, types);
        let mut query = Query {
            kind: "explain".into(),
            diagnostic: Some(v["diagnostic"]["diagnostic_ref"].as_str().unwrap().into()),
            ..Default::default()
        };
        let (_, why) = typed(&a, &query).unwrap();
        assert_eq!(why["expected"]["status"], "blocked");
        assert_eq!(why["actual"]["type"], types[1]);
        assert!(why["converted"].is_null());
        query.kind = "context".into();
        query.intent = Some("fix".into());
        let (_, ctx) = typed(&a, &query).unwrap();
        assert_eq!(ctx["contract"]["params"][0]["type"], "T");
        assert_eq!(ctx["callers"][0]["site"]["start"], 94);
        assert!(ctx["snippets"].as_array().unwrap().len() >= 3);
        let changed = analyze_text(&src.replace("4200", "true"));
        assert!(typed(&changed, &query).unwrap_err().contains("过期"));
    }
}

#[test]
fn all_contracts_are_navigable_with_one_execution_edge() {
    for bounds in ["A, B", "B, A"] {
        let src = format!(
            "interface A {{ int Read(); }}\ninterface B {{ int Read(); }}\ntype X : A, B {{ pub int Read() {{ return 42; }} }}\nint Run<T>(T x) where T : {bounds} {{ return x.Read(); }}\nint Main() {{ return Run(X()); }}\n"
        );
        let a = analyze_text(&src);
        assert!(a.ok(), "{:?}", a.diagnostics);
        let off = src.rfind("Read").unwrap();
        let (_, v) = typed(&a, &at("type", off)).unwrap();
        assert_eq!(v["call"]["contracts"].as_array().unwrap().len(), 2);
        assert_eq!(v["instances"].as_array().unwrap().len(), 1);
        assert_eq!(v["instances"][0]["declaration"], "X.Read");
        let (status, v) = run(&a, &at("resolve", off)).unwrap();
        assert_eq!(status, 1);
        assert_eq!(v["resolution"], "ambiguous");
        assert_eq!(v["candidates"].as_array().unwrap().len(), 2);
        assert!(v["symbol"].is_null());
        for (site, _) in src.match_indices("Read").take(2) {
            let (_, r) = run(&a, &at("references", site)).unwrap();
            assert_eq!(r["references"][0]["start"], off);
            let (_, i) = run(&a, &at("implementations", site)).unwrap();
            assert_eq!(i["instances"].as_array().unwrap().len(), 1, "{i}");
        }
    }
}

#[test]
fn loop_and_receiver_events_preserve_their_order() {
    let src = "void Take(move ListBuilder<int> b, int n) {\n    print($\"{n}\");\n}\n\nint Main() {\n    var b = ListBuilder<int>();\n    foreach (let n in [20, 22]) {\n        Take(move b, n);\n    }\n    return 42;\n}\n";
    let a = analyze_text(src);
    let (code, v) = typed(&a, &at("ownership", 163)).unwrap();
    assert_eq!(code, 1);
    assert_eq!(v["diagnostic"]["code"], "E0205", "{v}");
    assert_eq!(rule(&v, "previous_iteration_move")["site"]["start"], 163);
    assert_eq!(rule(&v, "current_iteration_use")["site"]["start"], 163);
    assert!(rule(&v, "loop_back_edge")["site"]["start"].is_number());
    let src = "int Main(){var b=ListBuilder<int>();b.Add(b.Count);return 42;}";
    let a = analyze_text(src);
    let (code, v) = typed(&a, &at("ownership", src.find("Add").unwrap())).unwrap();
    assert_eq!(code, 0, "{v}");
    let actions = v["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["action"].as_str().unwrap())
        .collect::<Vec<_>>();
    let pos = |action| actions.iter().position(|a| *a == action).unwrap();
    assert!(pos("reserve") < pos("activate") && pos("activate") < pos("release"));
}

#[test]
fn failed_builtin_argument_has_receiver_evidence() {
    let src = "int Main(){var inputs=ListBuilder<string>();inputs.Add(true);return 0;}";
    let a = analyze_text(src);
    let (_, v) = typed(&a, &at("type", src.find("true").unwrap())).unwrap();
    assert_eq!(v["actual"]["type"], "bool");
    assert_eq!(v["expected"]["type"], "string");
    assert_eq!(v["conversion"]["reason"], "no_implicit_conversion");
    assert!(v["converted"].is_null());
    assert_eq!(v["call"]["member"], "ListBuilder<string>.Add");
    assert_eq!(v["call"]["valid"], false);
    assert_eq!(
        rule(&v, "initializer")["start"],
        src.find("ListBuilder").unwrap()
    );
    assert_eq!(rule(&v, "receiver_substitution")["parameter"], "T");
    assert_eq!(rule(&v, "parameter_type")["index"], 0);
    assert_eq!(v["diagnostic"]["reason"], "argument_type_mismatch");
}

#[test]
fn shared_generic_uses_only_each_targets_own_instances() {
    let request = Request {
        entry: "tests/fixtures/v04/selfhost/lite.toml".into(),
        project: true,
        all: true,
        ..Default::default()
    };
    let module = "T Id<T>(T x){return x;} pub T Wrap<T>(T x){return Id(x);}";
    let mut overlay = Overlay::from([(
        "src/syntax/scanner/scan.lite".into(),
        module.as_bytes().to_vec(),
    )]);
    for (target, expr) in [
        ("lexer", "scanner.Wrap(42)"),
        ("parser", "scanner.Wrap(1)+scanner.Wrap(b'A')"),
        ("resolver", "scanner.Wrap(true)"),
    ] {
        overlay.insert(
            format!("src/cmd/{target}/main.lite"),
            format!("import syntax.scanner; int Main(){{return {expr};}}").into_bytes(),
        );
    }
    let a = analyze(&request, &overlay).unwrap();
    assert_eq!(a.checked.len(), 2, "{:?}", a.diagnostics);
    let mut q = at("type", module.rfind("Id").unwrap());
    q.file = Some("src/syntax/scanner/scan.lite".into());
    let (status, v) = typed(&a, &q).unwrap();
    assert_eq!(status, 1);
    let targets = &v["by_target"];
    assert_eq!(targets["lexer"]["instances"].as_array().unwrap().len(), 1);
    assert_eq!(targets["parser"]["instances"].as_array().unwrap().len(), 2);
    assert_eq!(targets["resolver"]["actual"]["type"], "T");
    assert!(targets["resolver"]["instances"].is_null());
    assert_eq!(targets["resolver"]["call"]["valid"], true);
    q.offset = module.find("x;}");
    let (_, v) = typed(&a, &q).unwrap();
    let local = &v["by_target"]["parser"]["specializations"];
    assert_eq!(
        local
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["actual"].as_str().unwrap())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["byte", "int"])
    );
    assert!(v["by_target"]["resolver"]["specializations"].is_null());
}

#[test]
fn method_substitutions_capture_and_dispatch_use_distinct_sites() {
    let src = "interface Sink<T>{mut void Report(T item);}
        mutable type Total : Sink<int>{mut int Sum; pub mut void Report(int item){this.Sum+=item;}}
        type Batch<T>{T Value; void ReportTo<borrow S>(mut S sink,borrow fn(T) -> bool include)
            where S : Sink<T> {if(include(this.Value)){sink.Report(this.Value);}}}
        int Main(){let limit=20;let batch=Batch<int>(21);var total=Total(0);
        batch.ReportTo(mut total,[limit](x)=>x>=limit);return total.Sum;}";
    let a = analyze_text(src);
    assert!(a.ok(), "{:?}", a.diagnostics);
    let offset = src.rfind("ReportTo").unwrap();
    let (_, v) = typed(&a, &at("type", offset)).unwrap();
    assert_eq!(v["call"]["owner_type_arguments"], json!(["int"]));
    assert_eq!(v["call"]["method_type_arguments"], json!(["Total"]));
    assert_eq!(rule(&v, "constraint")["required"], "Sink<int>");
    assert_eq!(
        v["dispatches"][0]["implementation"]["declaration"],
        "Total.Report"
    );
    let capture = src.find("limit]").unwrap();
    assert_eq!(v["captures"][0]["site"]["start"], capture);
    for off in [capture, src.rfind("limit").unwrap()] {
        let (_, body) = typed(&a, &at("type", off)).unwrap();
        assert_eq!(body["definition"]["start"], src.find("limit").unwrap());
        assert_eq!(body["actual"]["type"], "int");
    }
    let (_, callback) = typed(&a, &at("type", src.find("include(").unwrap())).unwrap();
    assert_eq!(callback["instances"][0]["definition"]["start"], capture - 1);
    assert_eq!(callback["instances"][0]["declaration"], "lambda");
    let mut query = at("context", offset);
    query.json_version = Some(2);
    let (_, context) = run(&a, &query).unwrap();
    assert_eq!(context["call"], v["call"]);
    let (_, inner) = typed(&a, &at("type", src.find("Report(this").unwrap())).unwrap();
    assert_eq!(inner["call"]["contracts"][0]["interface"], "Sink<T>");
    let bad = src.replace("[limit]", "");
    let broken = analyze_text(&bad);
    let (_, missing) = typed(&broken, &at("type", bad.rfind("limit").unwrap())).unwrap();
    assert_eq!(missing["diagnostic"]["code"], "E1702");
    assert_eq!(
        missing["captures"][0]["reason"], "missing_capture",
        "{missing}"
    );
    assert!(missing["captures"][0]["mode"].is_null());
}

#[test]
fn argument_conflict_shows_the_earlier_loan_and_release_boundary() {
    let src = "void Put(mut int x,int y){x=y;} int Main(){var n=0;Put(mut n,n);return n;}";
    let a = analyze_text(src);
    let (_, v) = typed(&a, &at("ownership", src.find(",n)").unwrap() + 1)).unwrap();
    assert_eq!(v["ownership"]["code"], "E0204");
    let conflicts = v["accesses"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["action"] == "conflict")
        .count();
    assert_eq!(conflicts, 1, "{v}");
    let first = rule(&v, "conflicting_access");
    assert_eq!(first["mode"], "write");
    assert_eq!(first["site"]["start"], src.find("n,n").unwrap());
    assert_eq!(
        first["borrow_until"]["start"],
        src.find("Put(mut n").unwrap()
    );
}

#[test]
fn contextual_values_are_not_numeric_conversions() {
    let src = "int Main(){let xs: List<int> = [];let y: int? = None; return 0;}";
    let a = analyze_text(src);
    assert!(a.ok(), "{:?}", a.diagnostics);
    for (literal, expected) in [("[]", "List<int>"), ("None", "Option<int>")] {
        let (status, v) = typed(&a, &at("type", src.find(literal).unwrap())).unwrap();
        assert_eq!(status, 0, "{v}");
        assert_eq!(v["actual"]["origin"], "context");
        assert_eq!(v["expected"]["type"], expected);
        assert_eq!(v["conversion"]["kind"], "contextual");
        assert!(v["conversion"]["from"].is_null());
    }
}
