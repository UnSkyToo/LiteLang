use super::*;

fn delimiter(pos: usize, token: &str) -> Diagnostic {
    let at = Span::new(pos, pos);
    let mut d = Diagnostic::new("E0005", at, "missing delimiter");
    d.recovery = Some("insert_missing_token");
    d.expected.push(token.into());
    d.inserted = Some((at, token.into()));
    d.fixes.push(Fix {
        title: "insert".into(),
        applicability: "automatic",
        effects: vec!["insert_delimiter".into()],
        edits: vec![(at, token.into())],
    });
    d
}

fn migration(start: usize, end: usize) -> Diagnostic {
    let mut d = Diagnostic::new("E1102", Span::new(start, end + 2), "propagation")
        .related(Span::default(), "callee_declaration");
    d.expected_type = Some("Fault".into());
    d.actual_type = d.expected_type.clone();
    d.fixes.push(Fix {
        title: "wrap".into(),
        applicability: "automatic",
        effects: vec!["preserve_propagation".into()],
        edits: vec![
            (Span::new(start, start), "(".into()),
            (Span::new(end, end), ")".into()),
        ],
    });
    d
}

#[test]
fn complete_duplicate_edits_are_applied_only_once() {
    let mut plan = Plan::default();
    let input = "F()?.Size";
    plan.select(
        &[migration(0, 4), migration(0, 4), delimiter(9, ";")],
        &[Some(input)],
    )
    .unwrap();
    assert_eq!(plan.patch(0, input).unwrap(), b"(F()?).Size;");
    assert_eq!(plan.selected.len(), 3);
}

#[test]
fn overlapping_groups_and_mutually_exclusive_choices_abort_the_whole_batch() {
    let mut choices = delimiter(4, ";");
    choices.fixes.push(choices.fixes[0].clone());
    assert!(Plan::default().select(&[choices], &[Some("1234")]).is_err());
    for pair in [
        [delimiter(4, ";"), delimiter(4, ")")],
        [migration(0, 4), migration(2, 9)],
        [migration(0, 4), migration(0, 9)],
    ] {
        let mut plan = Plan::default();
        assert!(plan.select(&pair, &[Some("F()?.G()?.Size")]).is_err());
        assert!(plan.conflicts.contains(&(1, 2)));
    }
}

#[test]
fn propagation_requires_the_existing_question_mark_and_same_error_exit() {
    let mut d = migration(0, 4);
    assert!(
        Plan::default()
            .select(&[d.clone()], &[Some("F().Size")])
            .is_err()
    );
    d.actual_type = Some("Other".into());
    assert!(Plan::default().select(&[d], &[Some("F()?.Size")]).is_err());
}

#[test]
fn reject_partial_groups_out_of_range_unloaded_and_unsafe_edits() {
    let mut incomplete = migration(0, 4);
    incomplete.fixes[0].edits.pop();
    let mut deletion = delimiter(0, ";");
    deletion.fixes[0].edits[0].0.end = 1;
    let mut external = delimiter(0, ";");
    external.fixes[0].edits[0].0.file = 1;
    for d in [
        delimiter(1, ";"),
        delimiter(10, ";"),
        delimiter(0, "move"),
        delimiter(0, "}"),
        incomplete,
        external,
        deletion,
        migration(0, 3),
    ] {
        assert!(Plan::default().select(&[d], &[Some("中"), None]).is_err());
    }
    assert!(
        Plan::default()
            .select(&[delimiter(0, ";")], &[None])
            .is_err()
    );
}

#[test]
fn compare_mapped_causes_and_multiplicities_not_counts_or_message_text() {
    let mut plan = Plan::default();
    let mut other = Diagnostic::new("E0005", Span::new(6, 7), "original");
    other.expected = vec!["expression".into()];
    let before = [delimiter(4, ";"), other.clone()];
    plan.select(&before, &[Some("abcd  ;")]).unwrap();
    other.primary = Span::new(7, 8);
    other.message = "translated".into();
    plan.verify(&before, &[other.clone()]).unwrap();
    assert!(plan.verify(&before, &[]).is_err());
    assert!(
        plan.verify(&before, &[other.clone(), other.clone()])
            .is_err()
    );
    assert!(plan.verify(&before, &before).is_err());
    let mut changed = other.clone();
    changed.primary.file = 1;
    assert!(plan.verify(&before, &[changed]).is_err());
    other.expected = vec!["type".into()];
    assert!(plan.verify(&before, &[other]).is_err());
}
