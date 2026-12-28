use super::*;

#[test]
fn a07_second_and_third_conflicts_always_point_to_the_first_declaration() {
    let first = "\u{feff}// 最先\r\nint Score() { return 42; }";
    let a = "src/cmd/app/Z.lite";
    let b = "src/cmd/app/a.lite";
    let c = "src/cmd/app/甲.lite";
    for (second, third) in [
        (
            "int Score(int x) { return x; }",
            "int Score<T>(T x) { return 0; }",
        ),
        ("type Score { int N; }", "enum Score { Red }"),
        (
            "interface Score { int Read(); }",
            "type Score { int Value; }",
        ),
    ] {
        let case = Case::new(ANSWER);
        let mut before = None;
        for files in [
            [(c, third), (b, second), (a, first)],
            [(a, first), (b, second), (c, third)],
        ] {
            for (file, src) in files {
                case.write(file, src);
            }
            let v = case.project("check", &[], 1);
            let duplicates: Vec<_> = array(&v["diagnostics"])
                .iter()
                .filter(|d| d["code"] == "E0101")
                .collect();
            assert_eq!(duplicates.len(), 2, "{v}");
            for (d, (file, text)) in duplicates.iter().zip([(b, second), (c, third)]) {
                assert_eq!(d["primary"], site(file, text, "Score"));
                related(d, site(a, first, "Score"));
            }
            // Recreating a file may change its physical identity and hence
            // the snapshot, even when the ordered diagnostics stay identical.
            if let Some(previous) = before {
                assert_eq!(previous, v["diagnostics"]);
            }
            before = Some(v["diagnostics"].clone());
            for (file, _) in files {
                fs::remove_file(case.dir.join(file)).unwrap();
            }
        }
    }
}

#[test]
fn a07_same_scope_repetition_is_not_nested_shadowing() {
    for src in [
        "int Run(int val) { let val = 3; return val; }",
        "int Run() { let val = 1; var val = 2; return val; }",
        "type R { int val; int val() { return 1; } }",
        "type R { int val(int x) { return x; } int val() { return 1; } }",
    ] {
        let text = format!("{src}\n{ANSWER}");
        let case = Case::new(&text);
        let v = case.file("check", &text, &[], 1);
        let second = src.match_indices("val").nth(1).unwrap().0;
        related(
            diagnostic(&v, &["E0101"], span("main.lite", second, 3)),
            site("main.lite", src, "val"),
        );
    }
}

#[test]
fn a07_inner_binding_points_to_visible_parameter_or_local_without_automatic_fix() {
    for body in [
        "if (true) { let item = item + 1; }",
        "{ var item = 7; }",
        "let next = { let item = 2; yield item; };",
        "if (let item = Some(5)) { let copy = item; }",
        "foreach (let item in [1,2]) { let copy = item; }",
        "let Pair { Left: item, Right: _ } = Pair(1,2);",
        "match (Choice.Yes(2)) { Choice.Yes(item) => { let copy = item; } Choice.No => {} }",
    ] {
        // The deconstruction also lives in a nested block.
        for head in ["int Run(int item) {", "int Run() { let item = 4;"] {
            let prefix = format!(
                "\u{feff}// 作用域\r\ntype Pair {{ int Left; int Right; }} enum Choice {{ Yes(int), No }}\r\n{head} {{ "
            );
            let text = format!("{prefix}{body} }} return item; }} {ANSWER}");
            let case = Case::new(&text);
            let v = case.project("check", &[], 1);
            let d = diagnostic(
                &v,
                &["E1401"],
                span(MAIN, prefix.len() + body.find("item").unwrap(), 4),
            );
            related(d, site(MAIN, &prefix, "item"));
            assert!(
                array(&d["fixes"])
                    .iter()
                    .all(|f| f["applicability"] != "automatic")
            );
        }
    }
}

#[test]
fn a07_initializers_else_and_loop_exit_cannot_see_new_bindings() {
    for (body, marker) in [
        ("let val = val + 1;", "val +"),
        ("let prior = val; let val = 1;", "val;"),
        (
            "if (let val = Some(42)) {} else { let copy = val; }",
            "val;",
        ),
        ("foreach (let val in [1]) {} let copy = val;", "val;"),
        ("foreach (let val in val) {}", "val)"),
        ("let Pair { Left: val, Right: _ } = Pair(val, 2);", "val, 2"),
        (
            "match (Some(1)) { Option<int>.Some(val) => {} Option<int>.None => { let copy = val; } }",
            "val;",
        ),
    ] {
        let text =
            format!("type Pair {{ int Left; int Right; }} int Main() {{ {body} return 0; }}");
        let case = Case::new(&text);
        let v = case.file("check", &text, &[], 1);
        diagnostic(
            &v,
            &["E0103"],
            span("main.lite", text.rfind(marker).unwrap(), 3),
        );
    }
    let text = "int Score() { return 42; } int Main() { let Score = 1; return Score(); }";
    let v = Case::new(text).file("check", text, &[], 1);
    diagnostic(
        &v,
        &["E0108"],
        span("main.lite", text.rfind("Score").unwrap(), 5),
    );
}

const SCOPES: &str = "\u{feff}// 名称\r\n
type Pair { int Left; int Right; int Read(int Left) { return this.Left + Left; } }
enum Pick { Left(int), Right(int) }
int Total(int seed) {
    var sum = seed;
    if (let n = Some(1)) { sum += n; }
    foreach (let n in [2]) { sum += n; }
    match (Pick.Left(3)) {
        Pick.Left(n) => { sum += n; }
        Pick.Right(n) => { sum += n; }
    }
    { let Pair { Left: n, Right: _ } = Pair(4,0); sum += n; }
    { let n = 5; sum += n; }
    { let n = 6; sum += n; }
    return sum;
}
int Main() { return Total(21); }";

#[test]
fn a07_definitions_are_lexical_even_with_identical_sibling_names() {
    let case = Case::new(SCOPES);
    case.check();
    case.definition(
        MAIN,
        SCOPES.rfind("seed").unwrap(),
        site(MAIN, SCOPES, "seed"),
    );
    case.definition(
        MAIN,
        SCOPES.find("this.Left").unwrap() + 5,
        site(MAIN, SCOPES, "Left"),
    );
    case.definition(
        MAIN,
        SCOPES.find("+ Left").unwrap() + 2,
        span(MAIN, SCOPES.find("Left)").unwrap(), 4),
    );
    let uses: Vec<_> = SCOPES
        .match_indices("sum += n")
        .map(|(start, _)| start + 7)
        .collect();
    assert_eq!(uses.len(), 7);
    for (at, marker) in uses.into_iter().zip([
        "let n =",
        "let n in",
        "Pick.Left(n)",
        "Pick.Right(n)",
        "Left: n",
        "let n = 5",
        "let n = 6",
    ]) {
        let start = SCOPES.find(marker).unwrap() + marker.find('n').unwrap();
        case.definition(MAIN, at, span(MAIN, start, 1));
    }
}

pub(super) const OWNERS: &str = r#"
void Take(move StringBuilder data) {}
int Main() {
    var outer = StringBuilder();
    outer.Append("abc" + "d");
    var step = 0;
    while (step < 8) {
        var inner = StringBuilder();
        inner.Append("a" + "b");
        Take(move inner);
        step += 1;
    }
    outer.Append("retained");
    Take(move outer);
    return 42;
}"#;

#[test]
fn a07_inner_owner_transfer_does_not_consume_outer_or_hide_a_move() {
    let case = Case::new(OWNERS);
    case.check();
    let wrong = OWNERS.replace("inner", "outer");
    case.write(MAIN, &wrong);
    let v = case.project("check", &[], 1);
    let d = diagnostic(
        &v,
        &["E1401"],
        span(MAIN, wrong.rfind("outer =").unwrap(), 5),
    );
    related(d, site(MAIN, &wrong, "outer"));
    let moved = OWNERS.replace(
        "Take(move inner);",
        "Take(move inner); inner.Append(\"again\");",
    );
    case.write(MAIN, &moved);
    let v = case.project("check", &[], 1);
    let d = diagnostic(&v, &["E0205"], span(MAIN, moved.rfind("inner").unwrap(), 5));
    related(d, span(MAIN, moved.find("move inner").unwrap() + 5, 5));
}
