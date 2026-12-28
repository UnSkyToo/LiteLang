use super::*;
use crate::{
    analysis::{Query, analyze},
    workspace::{Overlay, Request},
};

fn sample(text: &str, no_gc: bool) -> Analysis {
    let request = Request {
        entry: "examples/add.lite".into(),
        no_gc,
        ..Default::default()
    };
    analyze(
        &request,
        &Overlay::from([("add.lite".into(), text.as_bytes().to_vec())]),
    )
    .unwrap()
}

#[test]
fn references_survive_reanalysis_and_advice_but_not_reordered_errors_or_options() {
    let src = "int Other(){return 4200;} int Main(){return true;}";
    let a = sample(src, false);
    let v1 = a.diagnostics_json();
    let item = &diagnostics_v2(&a)[0];
    assert_eq!(item["code"], "E0104");
    assert_eq!(item["reason"], "return_type_mismatch");
    assert_eq!(item["targets"], json!(["add.lite"]));
    assert_eq!(item["id"], 1);
    assert!(v1[0].get("diagnostic_ref").is_none());
    assert!(v1[0].get("reason").is_none());
    assert_eq!(item["primary"], v1[0]["primary"]);
    let token = item["diagnostic_ref"].as_str().unwrap();
    let q = Query {
        kind: "explain".into(),
        diagnostic: Some(token.into()),
        ..Default::default()
    };
    let mut again = sample(src, false);
    again.diagnostics[0].fixes.push(crate::diag::Fix {
        title: "preview".into(),
        applicability: "requires_context",
        effects: vec![],
        edits: vec![],
    });
    assert_eq!(diagnostics_v2(&again), {
        let mut expected = diagnostics_v2(&a);
        expected[0]["fixes"] = again.diagnostics_json()[0]["fixes"].clone();
        expected
    });
    assert_eq!(crate::query::typed(&again, &q).unwrap().0, 1);
    let changed = sample(&src.replace("4200", "true"), false);
    let after = diagnostics_v2(&changed);
    assert_eq!(after[0]["id"], item["id"]);
    assert_eq!(after[1]["primary"], item["primary"]);
    assert_eq!(after[1]["message"], item["message"]);
    // A change in display order alone must never make the token for one
    // diagnostic refer to a different diagnostic on this same snapshot.
    let mut reordered = sample(&src.replace("4200", "true"), false);
    reordered.diagnostics.reverse();
    let reversed = diagnostics_v2(&reordered);
    assert_eq!(reversed[0]["id"], 1);
    assert_eq!(reversed[0]["diagnostic_ref"], after[1]["diagnostic_ref"]);
    assert_eq!(reversed[1]["diagnostic_ref"], after[0]["diagnostic_ref"]);
    for changed in [
        changed,
        sample(src, true),
        sample(&src.replace("4200", "4199"), false),
    ] {
        assert!(
            diagnostics_v2(&changed)
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["diagnostic_ref"] != token)
        );
        assert!(crate::query::typed(&changed, &q).is_err());
    }
}

#[test]
fn conflict_in_nested_type_points_to_the_relevant_parameter() {
    let src =
        "void Both<U,T>(U key, List<T> a, List<T> b){} int Main(){Both(1,[b'A'],[2]);return 0;}";
    let a = sample(src, true);
    let d = &diagnostics_v2(&a)[0];
    assert_eq!(d["reason"], "inference_conflict");
    assert_eq!(d["type_parameter"]["start"], src.find("T>").unwrap());
    assert_eq!(d["inference"][0]["type"], "byte");
    assert_eq!(d["inference"][1]["type"], "int");
}

#[test]
fn inference_keeps_symmetric_evidence_and_missing_parameter_separate() {
    for (args, types) in [("b'A', 66", ["byte", "int"]), ("66, b'A'", ["int", "byte"])] {
        let src = format!("T Pick<T>(T a,T b){{return a;}} int Main(){{return Pick({args});}}");
        let a = sample(&src, true);
        let d = &diagnostics_v2(&a)[0];
        assert_eq!(d["reason"], "inference_conflict");
        assert_eq!(d["type_parameter"]["start"], 7);
        assert!(d.get("expected_type").is_none());
        assert!(d.get("actual_type").is_none());
        for (i, spelling) in args.split(", ").enumerate() {
            assert_eq!(d["inference"][i]["type"], types[i]);
            assert_eq!(
                d["inference"][i]["site"]["start"],
                src.find(spelling).unwrap()
            );
        }
        assert!(a.diagnostics_json()[0].get("expected_type").is_some());
    }
    let missing = sample(
        "List<T> Empty<T>(){return [];} int Main(){let xs: List<int> = Empty(); return 0;}",
        true,
    );
    let d = &diagnostics_v2(&missing)[0];
    assert_eq!(d["code"], "E1002");
    assert_eq!(d["reason"], "missing_inference");
    assert_eq!(d["type_parameter"]["start"], 14);
    assert!(d.get("inference").is_none());
}

#[test]
fn errors_use_the_exact_syntax_role_and_keep_loop_evidence() {
    let src = "int Main(){var b = ListBuilder<string>(); b.Add(true); return true;}";
    let a = sample(src, true);
    let report = diagnostics_v2(&a);
    assert_eq!(report[0]["reason"], "argument_type_mismatch");
    assert_eq!(report[0]["actual_type"], "bool");
    assert_eq!(report[0]["expected_type"], "string");
    assert_eq!(report[1]["reason"], "return_type_mismatch");
    assert_ne!(report[0]["diagnostic_ref"], report[1]["diagnostic_ref"]);
    let a = sample(
        "void Take(move ListBuilder<int> b){} int Main(){var b=ListBuilder<int>(); foreach(let x in [1,2]){ Take(move b); } return 0;}",
        true,
    );
    let d = &diagnostics_v2(&a)[0];
    assert_eq!(d["code"], "E0205");
    assert_eq!(d["reason"], "use_after_move_on_back_edge");
    assert_eq!(d["related"][0]["reason"], "moved_here");
    assert_eq!(d["related"][1]["reason"], "loop_back_edge");
}

#[test]
fn distinct_targets_and_equal_length_dependency_changes_invalidate_references() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/v05/report")
        .join(format!("snapshot-{}", std::process::id()));
    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
    std::fs::create_dir(&root).unwrap();
    for dir in ["a", "b", "common", "second"] {
        std::fs::create_dir_all(root.join("src").join(dir)).unwrap();
    }
    let manifest = "[project]\nname=\"test\"\nsource=\"src\"\n[targets]\na=\"a\"\nb=\"b\"\n";
    let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
    write("lite.toml", manifest);
    write(
        "src/a/main.lite",
        "import common; int Main(){return common.Bad();}",
    );
    write("src/b/main.lite", "import common; int Main(){return true;}");
    write("src/common/util.lite", "pub int Bad(){return true;}");
    write("src/second/util.lite", "pub int Bad(){return true;}");
    let read = |all: bool| {
        let request = Request {
            entry: root.join("lite.toml").to_str().unwrap().to_owned(),
            project: true,
            target: (!all).then(|| "a".into()),
            all,
            ..Default::default()
        };
        let a = analyze(&request, &Overlay::new()).unwrap();
        diagnostics_v2(&a)
    };
    let report = read(true);
    assert_eq!(report[0]["targets"], json!(["b"]));
    assert_eq!(report[1]["targets"], json!(["a", "b"]));
    let single = read(false);
    assert_eq!(single[0]["targets"], json!(["a"]));
    assert_ne!(single[0]["diagnostic_ref"], report[1]["diagnostic_ref"]);
    write(
        "src/a/main.lite",
        "import second; int Main(){return second.Bad();}",
    );
    let changed = read(true);
    assert_eq!(changed[0]["primary"], report[0]["primary"]);
    assert_eq!(changed[0]["targets"], report[0]["targets"]);
    assert_eq!(changed[1]["targets"], json!(["b"]));
    assert_eq!(changed[2]["targets"], json!(["a"]));
    assert_ne!(changed[0]["diagnostic_ref"], report[0]["diagnostic_ref"]);
    write("lite.toml", &format!("{manifest}# new\n"));
    let updated = read(true);
    assert_ne!(changed[0]["diagnostic_ref"], updated[0]["diagnostic_ref"]);
    std::fs::remove_dir_all(root).unwrap();
}
