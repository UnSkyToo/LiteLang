use super::*;

fn analyze(source: &str) -> (Facts, Vec<Diagnostic>) {
    let program = crate::parser::parse(source).unwrap();
    super::super::analyze(&program)
}

fn text(source: &str, site: Span) -> &str {
    &source[site.start..site.end]
}

#[test]
fn previous_iteration_and_conditional_consumption_have_distinct_witnesses() {
    let source = "void Take(move ListBuilder<int> x) {}
        int Main() { var b = ListBuilder<int>();
            foreach (let n in [20, 22]) { Take(move b); continue; }
            return 0; }";
    let (facts, errors) = analyze(source);
    assert_eq!(errors.len(), 1, "{errors:?}");
    let d = &errors[0];
    assert_eq!(d.code, "E0205");
    assert_eq!(d.related[0], (d.primary, "moved_here".into()));
    assert_eq!(d.related[1].1, "loop_back_edge");
    assert_eq!(text(source, d.related[1].0), "[20, 22]");
    assert!(
        facts
            .accesses
            .iter()
            .any(|a| a.site == d.primary && a.action == "possibly_moved")
    );
    assert!(facts.blocks > 2);
    assert!(
        facts
            .accesses
            .iter()
            .any(|a| a.action == "move" && a.related == Some(d.related[1].0))
    );
    assert!(
        facts
            .invalid_calls
            .iter()
            .any(|&site| text(source, site) == "Take(move b)")
    );
    assert!(!facts.calls.contains_key("Main"));

    for (body, state) in [
        ("if (c) { Take(move b); }", "possibly_moved"),
        ("if (c) { Take(move b); } else { Take(move b); }", "moved"),
    ] {
        let source = format!(
            "void Take(move ListBuilder<int> x) {{}}
            void Use(bool c) {{ var b = ListBuilder<int>(); {body} b.Clear(); }}
            int Main() {{ return 0; }}"
        );
        let (facts, errors) = analyze(&source);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, "E0205");
        assert_eq!(errors[0].related.len(), 1);
        assert!(
            facts
                .accesses
                .iter()
                .any(|a| a.action == state && a.site == errors[0].primary)
        );
    }
}

#[test]
fn call_preparation_failure_precedes_transfer_and_cancels_only_pending_receivers() {
    let source = "enum Fault { Bad }
        int Step() throws Fault { throw Fault.Bad; }
        int Take(move ListBuilder<int> a, int n) throws Fault {
            if (n == 0) { throw Fault.Bad; }
            return a.Count;
        }
        void Run(mut ListBuilder<int> b) throws Fault {
            var x = ListBuilder<int>();
            b.Add(Take(move x, Step()?)?);
        }
        int Main() { return 0; }";
    let facts = crate::check(source, true).unwrap().facts;
    let pending: Vec<_> = facts
        .cleanups
        .iter()
        .filter(|c| c.exit == "propagate")
        .collect();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(text(source, pending[0].site), "Step()?");
    assert_eq!(text(source, pending[0].definition), "x");
    assert_eq!(pending[0].action, "drop_pending");
    let parameter: Vec<_> = facts
        .cleanups
        .iter()
        .filter(|c| c.action == "drop_parameter")
        .map(|c| (c.exit, text(source, c.definition)))
        .collect();
    assert_eq!(parameter, [("throw", "a"), ("return", "a")]);
    let receiver: Vec<_> = facts
        .accesses
        .iter()
        .filter(|a| a.path == "b" && a.site.start == source.find("b.Add").unwrap())
        .map(|a| (a.action, a.related.map(|s| text(source, s))))
        .collect();
    assert_eq!(
        receiver.iter().map(|a| a.0).collect::<Vec<_>>(),
        ["read", "reserve", "cancel", "cancel", "activate", "release"]
    );
    assert_eq!(receiver[2].1, Some("Step()?"));
    assert_eq!(receiver[3].1, Some("Take(move x, Step()?)?"));
}

#[test]
fn failed_construction_releases_only_initialized_prefix_in_reverse_order() {
    let source = "enum Fault { Bad }
        type Row { string Name; List<string> Values; }
        string Get() throws Fault { throw Fault.Bad; }
        Row Make() throws Fault {
            let old = [3];
            return Row(Get()?, [Get()?, Get()?]);
        }
        int Main() { return 0; }";
    let facts = crate::check(source, true).unwrap().facts;
    let mut exits = BTreeMap::new();
    for item in &facts.cleanups {
        if item.exit == "propagate" {
            exits
                .entry(item.site)
                .or_insert_with(Vec::new)
                .push(item.action);
        }
    }
    let exits: Vec<_> = exits.values().collect();
    assert_eq!(exits.len(), 3);
    assert_eq!(*exits[0], ["drop"]);
    for path in &exits[1..] {
        assert_eq!(**path, ["drop_partial", "drop_field", "drop"]);
    }
}

#[test]
fn destructuring_preserves_declared_drop_order_even_for_reordered_patterns() {
    let source = "unique type Pair { ListBuilder<int> A; ListBuilder<int> B; }
        int Main() {
            let p = Pair(ListBuilder<int>(), ListBuilder<int>());
            let Pair { B: _, A: _ } = move p;
            return 0;
        }";
    let facts = crate::check(source, true).unwrap().facts;
    let fields: Vec<_> = facts
        .cleanups
        .iter()
        .map(|c| {
            assert_eq!(c.action, "drop_ignored");
            assert_eq!(text(source, c.definition), "p");
            &source[c.site.start - 3..c.site.end]
        })
        .collect();
    assert_eq!(fields, ["B: _", "A: _"]);
    assert_eq!(
        facts
            .accesses
            .iter()
            .filter(|a| a.action == "discard")
            .map(|a| a.path.as_str())
            .collect::<Vec<_>>(),
        ["p.B", "p.A"]
    );
    let named = source.replace("B: _, A: _", "B: second, A: first");
    let facts = crate::check(&named, true).unwrap().facts;
    assert_eq!(
        facts
            .cleanups
            .iter()
            .map(|c| text(&named, c.definition))
            .collect::<Vec<_>>(),
        ["second", "first"]
    );
}

#[test]
fn inner_yield_releases_its_locals_but_keeps_outer_preparation() {
    let source = "int Main() {
        var b = ListBuilder<int>();
        b.Add({ let result = [42]; yield result[0]; });
        return b[0];
    }";
    let facts = crate::check(source, true).unwrap().facts;
    let drops: Vec<_> = facts
        .cleanups
        .iter()
        .map(|c| (c.exit, text(source, c.definition)))
        .collect();
    assert_eq!(drops, [("yield", "result"), ("return", "b")]);
    assert!(!facts.accesses.iter().any(|a| a.action == "cancel"));
    assert_eq!(
        facts
            .accesses
            .iter()
            .filter(|a| a.action == "activate")
            .count(),
        1
    );
}

#[test]
fn failed_reinitialization_does_not_restore_a_consumed_binding() {
    let source = "void Take(move ListBuilder<int> x) {}
        int Main() { var b = ListBuilder<int>(); Take(move b); b = false; b.Clear(); return 0; }";
    let (facts, errors) = analyze(source);
    assert!(errors.iter().any(|e| e.code == "E0104"));
    assert!(
        errors
            .iter()
            .any(|e| e.code == "E0205" && e.primary.start == source.find("b.Clear").unwrap())
    );
    assert!(!facts.accesses.iter().any(|a| a.action == "reinitialize"));
}

#[test]
fn foreach_pattern_payloads_stay_borrowed_but_explicit_copies_have_owners() {
    let source = r#"enum Entry { Text(string), End }
        string Find(List<Entry?> values) {
            foreach (let entry in values) {
                if (let item = entry) {
                    match (item) {
                        Entry.Text(text) => {
                            let copy = text;
                            if (text == "yes") { return copy; }
                        }
                        Entry.End => { break; }
                    }
                }
            }
            return "no";
        }
        int Main() { return Find([Some(Entry.Text("yes"))]).ByteLength; }"#;
    let facts = crate::check(source, true).unwrap().facts;
    let owners: Vec<_> = facts
        .cleanups
        .iter()
        .map(|c| (c.exit, text(source, c.definition)))
        .collect();
    assert_eq!(
        owners,
        [
            ("return", "copy"),
            ("arm", "copy"),
            ("call", r#"[Some(Entry.Text("yes"))]"#)
        ]
    );
}

#[test]
fn nested_argument_temporaries_release_in_reverse_order_only_in_their_call() {
    let source = "int N(List<int> xs) { return xs.Count; }
        int Sum(List<int> a, int n, List<int> b) { return a.Count + n + b.Count; }
        int Main() { return Sum([1], N([2]), [3]); }";
    let facts = crate::check(source, true).unwrap().facts;
    let temps: Vec<_> = facts
        .cleanups
        .iter()
        .map(|c| (text(source, c.site), text(source, c.definition)))
        .collect();
    assert_eq!(
        temps,
        [
            ("N([2])", "[2]"),
            ("Sum([1], N([2]), [3])", "[3]"),
            ("Sum([1], N([2]), [3])", "[1]")
        ]
    );
}

#[test]
fn exit_cleanup_tracks_availability_and_actual_loop_targets() {
    let source = "void Take(move ListBuilder<int> b) {}
        void F(bool c) {
            var b = ListBuilder<int>();
            if (c) { Take(move b); }
            if (c) { return; }
            b = ListBuilder<int>();
            foreach (let n in [1, 2]) {
                let x = [n];
                if (n == 1) { continue; }
                break;
            }
        }
        int Main() { return 0; }";
    let facts = crate::check(source, true).unwrap().facts;
    let drops: Vec<_> = facts
        .cleanups
        .iter()
        .filter(|c| c.action != "drop_temporary")
        .map(|c| (text(source, c.definition), c.exit, c.action))
        .collect();
    assert_eq!(
        drops,
        [
            ("b", "fallthrough", "drop_parameter"),
            ("b", "return", "drop_if_owned"),
            ("b", "replace", "drop_if_owned"),
            ("x", "continue", "drop"),
            ("x", "break", "drop"),
            ("b", "fallthrough", "drop"),
        ]
    );
}
