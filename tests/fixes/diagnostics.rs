use super::*;

#[test]
fn a16_syntax_and_type_errors_survive_in_either_order() {
    let bad = "int Bad() { return true; }";
    let main = "int Main() { let x = ; return 0; }";
    for (source, types, syntax) in [
        (format!("{bad} {main}"), 0, 1),
        (format!("{main} {bad}"), 1, 0),
    ] {
        let case = Case::new(&source);
        let mut codes = ["E0005"; 2];
        codes[types] = "E0104";
        let check = case.check_build(&codes);
        let d = errors(&check);
        let at = source.find("true").unwrap();
        assert_eq!(d[types]["primary"], span(MAIN, at, at + 4));
        assert_eq!(d[types]["expected_type"], "int");
        assert_eq!(d[types]["actual_type"], "bool");
        let at = source.find("= ;").unwrap() + 2;
        assert_eq!(d[syntax]["primary"], span(MAIN, at, at + 1));
        assert_eq!(d[syntax]["fixes"], json!([]));
        case.expect(MAIN, &source);
    }
}

#[test]
fn a16_error_bindings_suppress_only_dependent_diagnostics() {
    let source = "int Main() { let x = ; let y = x + 2; let z = ; return unknownA + unknownB; }";
    let check = Case::new(source).check_build(&["E0005", "E0005", "E0103", "E0103"]);
    let d = errors(&check);
    for (i, (at, _)) in source.match_indices("= ;").enumerate() {
        assert_eq!(d[i]["primary"], span(MAIN, at + 2, at + 3));
        assert_eq!(d[i]["fixes"], json!([]));
    }
    for (i, name) in ["unknownA", "unknownB"].iter().enumerate() {
        let at = source.find(name).unwrap();
        assert_eq!(d[i + 2]["primary"], span(MAIN, at, at + name.len()));
    }
}

#[test]
fn a16_identical_offsets_in_distinct_modules_are_distinct_roots() {
    let source = "import beta; import alpha; int Main() { return alpha.F() + beta.F(); }";
    let body = "pub int F() { return 1 + ; }";
    let case = Case::new(source);
    case.write("alpha.lite", body);
    case.write("beta.lite", body);
    let check = case.check_build(&["E0005", "E0005"]);
    let at = body.find(';').unwrap();
    for (d, file) in errors(&check).iter().zip(["alpha.lite", "beta.lite"]) {
        assert_eq!(d["primary"], span(file, at, at + 1));
        assert_eq!(d["fixes"], json!([]));
        case.expect(file, body);
    }
    case.no_automatic_fix(source, "E0005");
    for file in ["alpha.lite", "beta.lite"] {
        case.expect(file, body);
    }
}

#[test]
fn a16_both_incomplete_matches_keep_their_own_locations() {
    let source = "enum Kind { Old, New }
int Main() {
    match (Kind.Old) { Kind.Old => {} }
    return match (Kind.Old) { Kind.Old => 1 };
}";
    let case = Case::new(source);
    let result = case.check_build(&["E0701", "E0701"]);
    for (d, (at, _)) in errors(&result).iter().zip(source.match_indices("match (")) {
        assert_eq!(d["primary"]["start"], at);
        assert_eq!(d["missing_variants"], json!(["New"]));
    }
    case.no_automatic_fix(source, "E0701");
}

#[test]
fn a16_broken_public_signature_is_not_an_api() {
    let source = "pub int Missing(int ) { return 0; }\nint Main() { return 0; }\n";
    let case = Case::new(source);
    let result = case.report(&["api", MAIN], 1);
    assert_eq!(errors(&result)[0]["code"], "E0005");
    case.expect(MAIN, source);
}
