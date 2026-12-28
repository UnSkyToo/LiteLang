use super::*;
use crate::{
    parser,
    workspace::{Input, Request},
};

fn inputs(files: &[(&str, &str, &str)]) -> Snapshot {
    let mut snapshot = Snapshot {
        request: Request {
            project: true,
            ..Request::default()
        },
        root: Default::default(),
        manifest: None,
        targets: BTreeMap::new(),
        selected: vec![],
        files: vec![],
        fingerprint: String::new(),
        diagnostics: vec![],
        truncated: false,
    };
    for (file, &(module, path, text)) in files.iter().enumerate() {
        let parsed = parser::recover(text, file);
        snapshot.truncated |= parsed.truncated;
        snapshot.diagnostics.extend(parsed.diagnostics);
        snapshot.files.push(Input {
            path: path.into(),
            module: module.into(),
            targets: vec!["app".into()],
            bytes: text.as_bytes().into(),
            text: text.into(),
            tree: parsed.program,
            fingerprint: String::new(),
            embedded: false,
            invalid: false,
        });
    }
    snapshot
}

fn checked(snapshot: &Snapshot) -> Index {
    let index = bind(snapshot);
    for s in &index.symbols {
        assert_eq!(snapshot.text(s.span), s.name);
        assert_ne!(s.name, "_");
    }
    let mut seen = BTreeSet::new();
    for u in &index.uses {
        assert!(seen.insert(u.span));
        assert_eq!(snapshot.text(u.span), u.name);
        assert!(!u.typed);
        if let Some(id) = u.definition {
            assert_eq!(index.symbols[id].name, u.name);
        }
        if u.state == "deferred" {
            assert_eq!(u.reason, "receiver_type");
            assert!(matches!(
                u.role.as_str(),
                "read" | "write" | "move" | "field" | "call"
            ));
        }
    }
    index
}

#[test]
fn file_aliases_and_cross_file_calls_keep_union_ids() {
    let s = inputs(&[
        (
            "app",
            "z.lite",
            "import two as x; int Last() { return x.F() + First(); }",
        ),
        ("one", "one/f.lite", "pub int F() { return 1; }"),
        (
            "app",
            "a.lite",
            "import one as x; int First() { return x.F() + Last(); }",
        ),
        ("two", "two/f.lite", "pub int F() { return 2; }"),
    ]);
    let i = checked(&s);
    assert!(i.diagnostics.is_empty());
    for u in i.uses.iter().filter(|u| u.role == "call") {
        let dest = &i.symbols[u.definition.unwrap()];
        let owner = &i.symbols[u.owner.unwrap()];
        let expected = match (owner.qualified.as_str(), u.name.as_str()) {
            ("app.First", "F") => ("one.F", 1),
            ("app.Last", "F") => ("two.F", 3),
            ("app.First", "Last") => ("app.Last", 0),
            ("app.Last", "First") => ("app.First", 2),
            _ => panic!("{u:?}"),
        };
        assert_eq!((dest.qualified.as_str(), dest.span.file), expected);
        assert!(s.text(owner.extent).contains("return"));
    }
    assert_eq!(i.uses.iter().filter(|u| u.role == "call").count(), 4);
}

#[test]
fn first_binding_survives_conflicts_and_sibling_frames_end() {
    let source = "int F(int x) { let x = x; { let x = x; print(x); } \
        if (let y = Some(x)) {} else if (true) { let y = 1; } else {} \
        foreach (let y in [x]) { print(y); } return y; } type F {} enum F { N }";
    let s = inputs(&[("a", "a.lite", source)]);
    let i = checked(&s);
    let first = i.symbols.iter().find(|d| d.name == "F").unwrap().span;
    let param = i
        .symbols
        .iter()
        .find(|d| d.kind == "parameter")
        .unwrap()
        .span;
    assert_eq!(i.diagnostics.len(), 5);
    for d in &i.diagnostics {
        match s.text(d.primary) {
            "F" => assert_eq!(d.related[0].0, first),
            "x" => assert_eq!(d.related[0].0, param),
            "y" => assert_eq!(d.code, "E0103"),
            _ => panic!("{d:?}"),
        }
    }
    assert_eq!(i.references(i.symbol_at(param).unwrap()).count(), 5);
    assert_eq!(
        i.diagnostics.iter().filter(|d| d.code == "E1401").count(),
        1
    );
    assert_eq!(i.scopes.len(), 6);
    for scope in &i.scopes[1..] {
        assert_eq!(scope.parent, Some(i.scopes[0].span));
    }
}

#[test]
fn generic_paths_patterns_and_grouped_names_use_exact_identifier_bytes() {
    let text = "\u{feff}import lib.model as m; // 名称\r\n\
        T Get<borrow T>(List<m.Choice<T>?> xs) where T : m.Reader // {\r\n\
        { return match (xs[0]) { m.Choice<T>.One(x) => (x), m.Choice<T>.Two(y) => \
        ({ print($\"y{(y)}\"); yield y; }) }; }";
    let lib = "pub interface Reader { int Read(int arg); } pub enum Choice<T> { One(T), Two(T) }";
    let s = inputs(&[("a", "main.lite", text), ("lib.model", "lib.lite", lib)]);
    let i = checked(&s);
    assert!(i.diagnostics.is_empty(), "{:?}", i.diagnostics);
    let param = i
        .symbols
        .iter()
        .position(|d| d.kind == "type_parameter" && d.span.file == 0)
        .unwrap();
    assert_eq!(i.references(param).count(), 5);
    assert_eq!(i.uses.iter().filter(|u| u.role == "variant").count(), 2);
    assert_eq!(i.uses.iter().filter(|u| u.name == "y").count(), 2);
    assert_eq!(i.scopes.len(), 3);
    assert!(s.text(i.scopes[0].span).starts_with("{ return"));
    assert_eq!(s.text(i.scopes[1].span), "m.Choice<T>.One(x) => (x)");
    assert_eq!(s.text(i.scopes[2].span), "{ print($\"y{(y)}\"); yield y; }");
    let arg = i.symbols.iter().find(|d| d.name == "arg").unwrap();
    assert_eq!(s.text(arg.scope), "int Read(int arg);");
}

#[test]
fn damaged_import_does_not_hide_real_exports_or_independent_errors() {
    let text = "import bad; import gone; int Main() { return bad.Known() + bad.Hidden() \
        + bad.Unknown() + gone.F() + unknown; }";
    let mut s = inputs(&[
        ("app", "main.lite", text),
        (
            "bad",
            "bad.lite",
            "pub int Known() { return 1; } int Hidden() { return 2; }",
        ),
    ]);
    s.files[1].invalid = true;
    s.diagnostics.push(Diagnostic::new(
        "E0601",
        s.files[0].tree.imports[1].span,
        "gone",
    ));
    s.truncated = true;
    let i = checked(&s);
    assert!(i.truncated);
    assert_eq!(
        i.diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
        ["E0601", "E0604", "E0103"]
    );
    assert_eq!(s.text(i.diagnostics[1].related[0].0), "Hidden");
    for (word, state) in [
        ("Known", "resolved"),
        ("Hidden", "inaccessible"),
        ("Unknown", "error"),
        ("F", "error"),
        ("gone", "resolved"),
        ("unknown", "missing"),
    ] {
        assert_eq!(i.uses.iter().find(|u| u.name == word).unwrap().state, state);
    }
}

#[test]
fn declarations_are_not_inferred_from_receivers() {
    let text = "type R { int A; int F() { return this.A; } } \
        void Test(R r) { let R { A: x } = r; r.A = x; Test(mut r.A); \
        Test(move r); let y = Dictionary<int,int> { x:x }; \
        let z = List<int>.From(move y); r.F(); }";
    let s = inputs(&[("a", "a.lite", text)]);
    let i = checked(&s);
    assert!(i.diagnostics.is_empty(), "{:?}", i.diagnostics);
    let roles = i
        .uses
        .iter()
        .filter(|u| u.state == "deferred")
        .map(|u| (u.name.as_str(), u.role.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        roles,
        [
            ("A", "read"),
            ("A", "field"),
            ("A", "write"),
            ("A", "write"),
            ("From", "call"),
            ("F", "call")
        ]
    );
    assert_eq!(i.uses.iter().filter(|u| u.role == "move").count(), 2);
    assert!(
        i.uses
            .iter()
            .any(|u| u.name == "Dictionary" && u.role == "construct")
    );
}
