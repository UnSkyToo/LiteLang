use super::*;

const READER: &str = r#"pub type Fault { pub int Code; }
pub type Item { pub int Size; }
pub Item Read(bool fail) throws Fault {
    print("read");
    if (fail) { throw Fault(7); }
    return Item(42);
}"#;

const OLD: &str = r#"import helper;
bool Mark(bool fail) { print("arg"); return fail; }
int Size(bool fail) throws helper.Fault {
    return helper.Read(Mark(fail))?.Size;
}
int Run(bool fail) {
    return match (Size(fail)) { Ok(n) => n, Err(e) => e.Code };
}
int Main() {
    let a = Run(false);
    let b = Run(true);
    print($"{a} {b}");
    return 0;
}"#;

const CALL: &str = "helper.Read(Mark(fail))?";

pub(super) fn legacy() -> Case {
    let case = Case::new(OLD);
    case.write(HELPER, READER);
    case
}

#[test]
fn a17_legacy_access_has_one_root_and_one_group_of_two_insertions() {
    let case = legacy();
    let check = case.check_build(&["E1102"]);
    let preview = case.preview(1);
    assert_eq!(check["diagnostics"], preview["diagnostics"]);
    let fix = automatic(&errors(&preview)[0]);
    assert_eq!(preview["groups"].as_array().unwrap().len(), 1);
    assert_eq!(preview["groups"][0]["edits"], fix["edits"]);
    let at = OLD.find(CALL).unwrap();
    let edits = fix["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert!(edits.contains(&insertion(MAIN, at, "(")));
    assert!(edits.contains(&insertion(MAIN, at + CALL.len(), ")")));
    case.expect(MAIN, OLD);
    case.expect(HELPER, READER);
    case.apply(0);
    case.expect(MAIN, &OLD.replace(CALL, &format!("({CALL})")));
    case.expect(HELPER, READER);
    case.report(&["check", MAIN, "--no-gc"], 0);
}

#[test]
fn a17_space_after_propagation_still_requires_parentheses() {
    let source = OLD.replace("?.Size", "? .Size");
    let case = Case::new(&source);
    case.write(HELPER, READER);
    case.check_build(&["E1102"]);
    case.write(MAIN, &source.replace(CALL, &format!("({CALL})")));
    case.report(&["check", MAIN], 0);
}

#[test]
fn a17_no_implicit_error_mapping_or_optional_unwrap() {
    let source = "import helper;
enum Outer { Read(helper.Fault), Other(helper.Fault) }
int Size() throws Outer { return helper.Read(false)?.Size; }
int Main() { return 0; }";
    let case = Case::new(source);
    case.write(HELPER, READER);
    case.no_automatic_fix(source, "E1102");
    case.expect(HELPER, READER);

    let optional = READER
        .replace("pub Item Read", "pub Item? Read")
        .replace("return Item(42);", "return Some(Item(42));");
    let case = Case::new(OLD);
    case.write(HELPER, &optional);
    // An optional success type still leaves a policy decision after propagation.
    case.no_automatic_fix(OLD, "E0801");
    case.expect(HELPER, &optional);
    case.write(
        MAIN,
        &OLD.replace(CALL, &format!("({CALL})?"))
            .replace("?.Size;", "?.Size ?? 0;"),
    );
    case.report(&["check", MAIN], 0);
}

// The right-hand side of ?? must be a plain int, so a left-associative parse
// fails type checking. A present value must skip both fallback calls.
pub(super) const OPTIONAL: &str = r#"type Item { int Size; }
Item? Read(bool present) {
    print("read");
    if (present) { return Some(Item(42)); }
    return None;
}
int Choose(bool first, bool second) {
    return Read(first)?.Size ?? Read(second)?.Size ?? 1 + 2 * 3;
}
int Main() {
    let a = Choose(true, false);
    let b = Choose(false, false);
    print($"{a} {b}");
    return 0;
}"#;

#[test]
fn a17_optional_access_and_right_associative_fallback_are_already_valid() {
    let case = Case::new(OPTIONAL);
    let stamp = case.mark(MAIN);
    case.report(&["check", MAIN, "--no-gc"], 0);
    case.preview(0);
    case.apply(0);
    case.unchanged(MAIN, OPTIONAL, stamp);
}
