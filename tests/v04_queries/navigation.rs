use super::*;

pub(super) const ENTRY: &str = "import math;\nimport other;\nint Main() {\n    let x = math.Sum(10, 12);\n    return math.Sum(x, other.Sum(8, 12));\n}\n";
pub(super) const SUM: &str = "pub int Sum(int a, int b) { return a + b; }\n";

pub(super) fn sums() -> Case {
    let case = Case::new(MAIN, ENTRY);
    case.write("math.lite", SUM);
    case.write("other.lite", SUM);
    case
}

fn sum(v: &Value, module: &str) {
    let s = &v["symbol"];
    assert_eq!(v["resolution"], "resolved", "{v}");
    assert_eq!(s["module"], module);
    assert_eq!(s["name"], "Sum");
    assert_eq!(s["kind"], "function");
    location(&s["definition"], &format!("{module}.lite"), 8, 3);
}

fn calls(v: &Value, expected: &[usize]) {
    let hits = array(&v["references"]);
    assert_eq!(hits.len(), expected.len(), "{v}");
    for (hit, &offset) in hits.iter().zip(expected) {
        location(hit, MAIN, offset, 3);
        assert_eq!(hit["role"], "call", "{hit}");
    }
    assert_eq!(v["page"]["returned"], hits.len());
    assert_eq!(v["page"]["truncated"], false);
}

#[test]
fn a15_library_and_cli_agree_with_independent_position_expectations() {
    use lite::analysis::{Query, analyze};
    use lite::workspace::{Overlay, Request};
    let case = sums();
    let request = Request {
        entry: case.0.join(MAIN).to_str().unwrap().to_owned(),
        ..Default::default()
    };
    let analysis = analyze(&request, &Overlay::new()).unwrap();
    for (at, module, positions) in [(57, "math", &[57, 86][..]), (99, "other", &[99][..])] {
        let q = Query {
            kind: "references".into(),
            offset: Some(at),
            ..Default::default()
        };
        let (status, direct) = lite::query::run(&analysis, &q).unwrap();
        assert_eq!(status, 0, "{direct}");
        let cli = case.report(&["references", MAIN, "--offset", &at.to_string()], 0);
        for result in [&direct, &cli] {
            sum(result, module);
            calls(result, positions);
        }
        for field in [
            "symbol",
            "references",
            "coverage",
            "page",
            "inputs",
            "snapshot",
        ] {
            assert_eq!(direct[field], cli[field], "{field}");
        }
    }
}

#[test]
fn a15_definition_and_references_roundtrip_exactly_across_processes() {
    let case = sums();
    for (module, expected) in [("math", &[57, 86][..]), ("other", &[99][..])] {
        let file = format!("{module}.lite");
        let from_decl = case.report(&["references", MAIN, "--file", &file, "--offset", "8"], 0);
        sum(&from_decl, module);
        calls(&from_decl, expected);
        assert_eq!(from_decl["page"]["total"], expected.len());
        assert_ne!(
            fingerprint(&from_decl, MAIN),
            fingerprint(&from_decl, &file)
        );
        for at in expected {
            let n = at.to_string();
            assert_eq!(&ENTRY[*at..*at + 3], "Sum");
            let def = case.report(&["definition", MAIN, "--offset", &n], 0);
            sum(&def, module);
            let refs = case.report(&["references", MAIN, "--offset", &n], 0);
            sum(&refs, module);
            calls(&refs, expected);
            for v in [&def, &refs] {
                assert_eq!(token(&v["snapshot"]), token(&from_decl["snapshot"]));
                coverage(v, "entry", &[MAIN], true);
                assert_eq!(v["diagnostics"], json!([]));
            }
            let out = case.offline(&["definition", MAIN, "--offset", &n], &[0]);
            let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
            assert!(
                text.contains(&format!("{file} [8,11)")) && text.contains("Sum"),
                "{text}"
            );
            let out = case.offline(&["references", MAIN, "--offset", &n], &[0]);
            let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
            for pos in [57, 86, 99] {
                assert_eq!(
                    text.contains(&format!("{MAIN} [{pos},{})", pos + 3)),
                    expected.contains(&pos),
                    "{text}"
                );
            }
        }
    }
    case.offline(
        &["definition", MAIN, "--offset", "57", "--symbol", "math.Sum"],
        &[2],
    );
}

#[test]
fn a15_empty_missing_and_incomplete_are_distinct() {
    let case = sums();
    case.write(
        "math.lite",
        &format!("{SUM}pub int Unused() {{ return 0; }}"),
    );
    let empty = case.report(&["references", MAIN, "--symbol", "math.Unused"], 0);
    assert_eq!(empty["resolution"], "resolved");
    coverage(&empty, "entry", &[MAIN], true);
    calls(&empty, &[]);
    assert_eq!(empty["page"]["total"], 0);
    let missing = case.report(&["references", MAIN, "--symbol", "math.Absent"], 1);
    assert_eq!(missing["resolution"], "missing");

    fs::remove_file(case.0.join("other.lite")).unwrap();
    let partial = case.report(&["references", MAIN, "--offset", "57"], 1);
    sum(&partial, "math");
    coverage(&partial, "entry", &[MAIN], false);
    calls(&partial, &[57, 86]);
    assert!(!array(&partial["diagnostics"]).is_empty());
    case.write("other.lite", SUM);
    let complete = case.report(&["references", MAIN, "--offset", "57"], 0);
    assert_ne!(token(&partial["snapshot"]), token(&complete["snapshot"]));
    coverage(&complete, "entry", &[MAIN], true);
}

#[test]
fn a15_inaccessible_member_is_explained_at_the_use_site() {
    let case = sums();
    case.write("math.lite", &SUM.replace("pub ", "    "));
    let v = case.report(&["resolve", MAIN, "--offset", "57"], 1);
    assert_eq!(v["resolution"], "inaccessible", "{v}");
    let errors: Vec<_> = array(&v["diagnostics"])
        .iter()
        .filter(|d| d["code"] == "E0604")
        .collect();
    assert_eq!(errors.len(), 2, "{v}");
    for (d, at) in errors.into_iter().zip([57, 86]) {
        location(&d["primary"], MAIN, at, 3);
        location(&d["related"][0], "math.lite", 8, 3);
    }
}

#[test]
fn a15_symbols_deps_and_qualified_lookup_keep_namespaces_apart() {
    let case = sums();
    let table = case.report(&["symbols", MAIN, "--name", "Sum"], 0);
    assert_eq!(array(&table["symbols"]).len(), 2, "{table}");
    let items: Vec<_> = array(&table["symbols"])
        .iter()
        .filter(|s| s["name"] == "Sum")
        .collect();
    assert_eq!(items.len(), 2);
    for (s, name) in items.iter().zip(["math", "other"]) {
        assert_eq!(s["module"], name);
        location(&s["definition"], &format!("{name}.lite"), 8, 3);
    }
    let ambiguous = case.report(&["definition", MAIN, "--symbol", "Sum"], 1);
    assert_eq!(ambiguous["resolution"], "ambiguous");
    let candidates = array(&ambiguous["candidates"]);
    assert_eq!(candidates.len(), 2);
    location(&candidates[0]["definition"], "math.lite", 8, 3);
    location(&candidates[1]["definition"], "other.lite", 8, 3);
    let deps = case.report(&["deps", MAIN], 0);
    for (name, at) in [("math", 7), ("other", 20)] {
        assert!(has_location(&deps, MAIN, at, name.len()), "{deps}");
        assert!(contains(&deps, &format!("{name}.lite")), "{deps}");
    }
    let qual = case.report(&["resolve", MAIN, "--offset", "52"], 0);
    assert_eq!(qual["symbol"]["name"], "math");
    let field = case.report(&["resolve", MAIN, "--offset", "59"], 0);
    sum(&field, "math");
    assert_ne!(qual["symbol"]["definition"], field["symbol"]["definition"]);
    assert!(has_location(&field["lookup"], MAIN, 7, 4), "{field}");
    assert!(has_location(&field["lookup"], "math.lite", 8, 3), "{field}");
}

#[test]
fn a15_deps_distinguish_transitive_reachability_from_import_sites() {
    let case = Case::project();
    let v = case.all("deps", &[], 0);
    let modules = array(&v["modules"]);
    let find = |module: &str| modules.iter().find(|m| m["module"] == module).unwrap();
    let beta = find("cmd.beta");
    assert_eq!(beta["files"], json!([B]));
    assert_eq!(beta["transitive"], json!(["bridge", "first", "other"]));
    let imports = array(&beta["imports"]);
    assert_eq!(imports.len(), 2);
    location(&imports[0], B, 7, 5);
    assert_eq!(imports[0]["path"], "other");
    assert_eq!(imports[0]["alias"], "math");
    location(&imports[1], B, BETA.find("bridge").unwrap(), 6);
    assert_eq!(find("first")["targets"], json!(["alpha", "beta"]));
    assert_eq!(find("other")["targets"], json!(["beta"]));
}

#[test]
fn a15_whitespace_comments_strings_and_exclusive_end_do_not_snap_to_names() {
    let case = Case::project();
    for at in [
        ALPHA.find("Next(0)").unwrap(),
        ALPHA.find("Next {").unwrap(),
        ALPHA.find("Next(10)").unwrap() + 4,
        ALPHA.find(" = ").unwrap(),
    ] {
        let missing = case.all("definition", &["--file", A, "--offset", &at.to_string()], 1);
        assert_eq!(missing["resolution"], "missing", "{missing}");
    }
    let v = case.all("references", &["--symbol", "other.Next"], 0);
    let hits = array(&v["references"]);
    assert_eq!(hits.len(), 1);
    location(&hits[0], B, BETA.rfind("Next").unwrap(), 4);
}

pub(super) const INTERFACE: &str = "interface Reader { int Read(); }\n\
    type Live : Reader { pub int Read() { return 42; } }\n\
    type Lookalike { pub int Read() { return 7; } }\n\
    int Main() { return Live().Read(); }\n";

#[test]
fn a15_only_explicit_implementations_qualify() {
    let case = Case::new(MAIN, INTERFACE);
    let v = case.report(&["implementations", MAIN, "--offset", "10"], 0);
    let items = array(&v["implementations"]);
    assert_eq!(items.len(), 1, "{v}");
    assert!(contains(&items[0], "Live"), "{v}");
    assert!(!contains(&v["implementations"], "Lookalike"));
    location(
        &items[0]["definition"],
        MAIN,
        INTERFACE.find("Live").unwrap(),
        4,
    );
    location(
        &items[0]["site"],
        MAIN,
        INTERFACE.find("Reader { pub").unwrap(),
        6,
    );
    let at = INTERFACE.find("Read() { return 42").unwrap();
    location(&items[0]["methods"][0]["definition"], MAIN, at, 4);
    let call = INTERFACE.rfind("Read").unwrap().to_string();
    let selected = case.report(&["definition", MAIN, "--offset", &call], 0);
    location(&selected["symbol"]["definition"], MAIN, at, 4);
    assert_eq!(selected["use"]["source"], "types");
}
