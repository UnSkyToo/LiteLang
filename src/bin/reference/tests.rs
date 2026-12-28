use super::*;

fn stream(bytes: &[u8], status: u8) -> Vec<Value> {
    let mut out = Vec::new();
    assert_eq!(run(bytes, &mut out).unwrap(), status);
    assert_eq!(out.last(), Some(&b'\n'));
    assert!(!out.contains(&b'\r'));
    let events: Vec<Value> = str::from_utf8(&out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let nodes = events.iter().take_while(|e| e["event"] == "Node").count();
    assert_eq!(
        events.last().unwrap(),
        &json!({
            "event":"Summary","version":2,"status":if status==0 {"ok"} else {"error"},
            "bytes":bytes.len(),"nodes":nodes,"errors":events.len()-nodes-1,"truncated":false
        })
    );
    events
}

fn spans<'a>(source: &'a str, events: &[Value], kind: &str) -> Vec<&'a str> {
    events
        .iter()
        .filter(|e| e["kind"] == kind)
        .map(|e| {
            let start = e["start"].as_u64().unwrap() as usize;
            let end = e["end"].as_u64().unwrap() as usize;
            &source[start..end]
        })
        .collect()
}

#[test]
fn comments_do_not_create_braces_or_hide_empty_else() {
    let source = "\u{feff}// import skip;\r\nimport std . io // ;\r\n;\
        void F() // {\n{ if (a) // }\n{} else // if\n{ } if (b) {} else if (c) {} }";
    let events = stream(source.as_bytes(), 0);
    assert_eq!(
        spans(source, &events, "Import"),
        ["import std . io // ;\r\n;"]
    );
    assert_eq!(events[1]["text"], "std.io");
    assert_eq!(
        &spans(source, &events, "Block")[1..],
        ["{}", "{ }", "{}", "{}"]
    );
    let branches: Vec<_> = events
        .iter()
        .filter(|e| e["role"] == "else")
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(branches, ["Block", "If"]);
}

#[test]
fn generic_syntax_retains_spelling_and_distinct_ranges() {
    let source = "Option<a . Item?>? F<T>(move // mut\nPair<T, Shared<Node>?> x) {\
        return m.Read<List<T>>((00042)); }";
    let events = stream(source.as_bytes(), 0);
    assert_eq!(
        spans(source, &events, "Parameter"),
        ["move // mut\nPair<T, Shared<Node>?> x"]
    );
    assert_eq!(
        spans(source, &events, "OptionalType"),
        ["Option<a . Item?>?", "a . Item?", "Shared<Node>?"]
    );
    assert_eq!(
        spans(source, &events, "Type"),
        [
            "Option<a . Item?>",
            "a . Item",
            "Pair<T, Shared<Node>?>",
            "T",
            "Shared<Node>",
            "Node",
            "List<T>",
            "T"
        ]
    );
    assert!(events.iter().any(|e| e["text"] == "a.Item"));
    assert!(spans(source, &events, "Name").contains(&"Read<List<T>>"));
    assert_eq!(spans(source, &events, "Integer"), ["(00042)"]);
    assert!(events.iter().any(|e| e["text"] == "00042"));
}

#[test]
fn v2_aliases_and_borrowed_parameters_use_declaration_sites() {
    let source = "\u{feff}// 位置\r\nimport a . b as // ;\r\n x ; pub interface I { mut void M(); } \
        void F<T, borrow // T\r\n T>() where T : x . I {}";
    let events = stream(source.as_bytes(), 0);
    assert_eq!(
        spans(source, &events, "Import"),
        ["import a . b as // ;\r\n x ;"]
    );
    assert_eq!(events[1]["text"], "a.b");
    assert_eq!(events[2]["role"], "alias");
    assert_eq!(events[2]["text"], "x");
    assert_eq!(events[3]["kind"], "Interface");
    assert_eq!(events[3]["flags"], json!(["pub"]));
    assert_eq!(events[5]["flags"], json!(["mut"]));
    assert_eq!(spans(source, &events, "Block"), ["{}"]);
    let params: Vec<_> = events
        .iter()
        .filter(|e| e["role"] == "type_param")
        .collect();
    assert!(params[0].get("mode").is_none());
    assert_eq!(params[1]["mode"], "borrow");
    assert_eq!(params[1]["text"], "T");
    assert_eq!(params[1]["start"], source.find("borrow").unwrap());
    assert_eq!(params[1]["end"], source.find(">()").unwrap());
    assert_eq!(spans(source, &events, "Constraint"), ["where T : x . I"]);
    assert!(
        events
            .iter()
            .any(|e| e["role"] == "bound" && e["text"] == "x.I")
    );
}

#[test]
fn initializer_followed_by_comparisons_is_not_a_generic_target() {
    let source = "bool F() { return Set<int> { ..xs } < x > (y); }";
    let events = stream(source.as_bytes(), 0);
    assert_eq!(spans(source, &events, "Collection"), ["Set<int> { ..xs }"]);
    assert_eq!(spans(source, &events, "Spread"), ["..xs"]);
    assert_eq!(spans(source, &events, "Binary").len(), 2);
    assert!(
        events
            .iter()
            .any(|e| e["role"] == "type_arg" && e["text"] == "int")
    );
}

#[test]
fn recovery_covers_trivia_without_moving_insertions_or_duplicating_causes() {
    let source = "void F() { return Dictionary { key: // 值\r\n ";
    let events = stream(source.as_bytes(), 1);
    for kind in [
        "Function",
        "Block",
        "Return",
        "Collection",
        "Pair",
        "ErrorExpr",
    ] {
        let node = events.iter().find(|e| e["kind"] == kind).unwrap();
        assert_eq!(node["end"], source.len(), "{kind}");
    }
    for event in events.iter().filter(|e| e.get("inserted").is_some()) {
        assert_eq!(event["inserted"]["start"], source.find(':').unwrap() + 1);
    }
    let source = "void F<T>() where T // :\n ";
    let events = stream(source.as_bytes(), 1);
    assert_eq!(spans(source, &events, "ErrorDecl"), [source]);
    assert_eq!(events[2]["skipped"]["end"], source.len());
    let events = stream(b"int F() { return Set<int>); }", 1);
    assert_eq!(events.last().unwrap()["errors"], 1);
    assert_eq!(events[events.len() - 2]["expected"], json!(["expression"]));
}

#[test]
fn type_gaps_stay_inside_their_own_generic_argument_lists() {
    let source = "type Broken { Pair< , List< >> Items; } int After() {}";
    let events = stream(source.as_bytes(), 1);
    let gaps: Vec<_> = events
        .iter()
        .filter(|e| e["kind"] == "ErrorType")
        .map(|e| {
            (
                e["start"].as_u64().unwrap() as usize,
                e["end"].as_u64().unwrap() as usize,
            )
        })
        .collect();
    let left = source.find(',').unwrap();
    let right = source.find('>').unwrap();
    assert_eq!(gaps, [(left, left), (right, right)]);
    assert_eq!(spans(source, &events, "Function"), ["int After() {}"]);
}

#[test]
fn invalid_utf8_has_no_file_or_partial_prefix() {
    let events = stream(b"// \xf0\x9f", 1);
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0],
        json!({"event":"Diagnostic","code":"E0000","start":3,"end":5,"recovery":"stop"})
    );
}

#[test]
fn missing_expression_and_inserted_token_have_separate_positions() {
    let source = "int F() { let x = ; return 1 // ;\n}";
    let events = stream(source.as_bytes(), 1);
    let at = source.find(';').unwrap();
    assert!(
        events.contains(&json!({"event":"Node","kind":"ErrorExpr","role":"value",
        "start":at,"end":at,"code":"E0005","children":0}))
    );
    let insert = source.find(" //").unwrap();
    assert_eq!(
        events[events.len() - 2],
        json!({"event":"Diagnostic","code":"E0005",
        "start":source.len()-1,"end":source.len(),"expected":[";"],"found":"}",
        "recovery":"insert_missing_token","inserted":{"start":insert,"end":insert,"text":";"}})
    );
}

#[test]
fn grouping_does_not_turn_a_missing_operand_into_skipped_text() {
    let source = "void F() { return ((  )); }";
    let events = stream(source.as_bytes(), 1);
    let at = source.find("))").unwrap();
    assert!(
        events.contains(&json!({"event":"Node","kind":"ErrorExpr","role":"value",
        "start":at,"end":at,"code":"E0005","children":0}))
    );
}

#[test]
fn no_progress_and_flush_failures_override_source_status() {
    struct Broken(usize);
    impl Write for Broken {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len().min(self.0))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    for source in [b"".as_slice(), b"@", b"\xff"] {
        for limit in [0, 2] {
            assert!(run(source, &mut Broken(limit)).is_err());
        }
    }
}
