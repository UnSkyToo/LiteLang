//! Diagnostic instances are projections of a frozen analysis, not portable
//! ordinal numbers. Rebuilding the same analysis is sufficient to verify a ref.
use super::*;
use crate::analysis::Analysis;

mod roles;
#[cfg(test)]
mod tests;

// Same merge key as analysis::analyze. In particular the CLI may have
// classified fix suggestions on the merged copy only.
fn key(d: &Diagnostic) -> (Span, &str, &str, &[(Span, String)]) {
    (d.primary, d.code, &d.message, &d.related)
}

fn reason(d: &Diagnostic, roles: &roles::Roles) -> &'static str {
    let has = |kind| d.related_site(kind).is_some();
    match d.code {
        "E0005" if d.inserted.is_some() => "missing_token",
        "E0005" if !d.expected.is_empty() => "unexpected_token",
        "E0104" => roles.mismatch(d.primary),
        "E0205" if has("loop_back_edge") => "use_after_move_on_back_edge",
        "E0702" if has("previous_pattern") => "duplicate_pattern",
        "E1002" if has("first_inference") => "inference_conflict",
        "E1002" => "missing_inference",
        "E1202" if !d.missing_fields.is_empty() => "missing_fields",
        "E1501" if has("capability_dependency") => "field_capability_mismatch",
        "E1502" if has("previous_contract") => "conflicting_contracts",
        "E1502" if has("previous_constraint") => "duplicate_constraint",
        "E1502" if has("interface_method") => "interface_method_mismatch",
        "E1502" if has("available_bound") && !d.candidates.is_empty() => {
            "interface_argument_mismatch"
        }
        "E1502" if has("interface_declaration") => "unsatisfied_interface",
        "E1702" if has("previous_capture") => "duplicate_capture",
        "E1702" if has("outer_lambda") => "nested_capture",
        "E1702" if has("lambda") => roles.capture(d.primary),
        "E1703" if has("capture") => "capturing_lambda_escape",
        _ => rules::name(d.code),
    }
}

fn inference(files: &Files<'_>, d: &Diagnostic, item: &mut Value) {
    if let Some(site) = d.related_site("type_parameter") {
        item["type_parameter"] = files.location(site);
    }
    if let Some(first) = d.related_site("first_inference") {
        // Legacy mismatch stores the first piece of evidence in expected_type.
        // Neither argument imposes a requirement on the other in inference.
        item["inference"] = json!([
            {"site":files.location(first), "type":item["expected_type"]},
            {"site":files.location(d.primary), "type":item["actual_type"]},
        ]);
        let fields = item.as_object_mut().unwrap();
        fields.remove("expected_type");
        fields.remove("actual_type");
    }
}

fn reference(a: &Analysis, item: &Value) -> Value {
    let s = &a.snapshot;
    // The workspace fingerprint commits to raw bytes, dependencies, manifest,
    // file identities and selection. Also bind the protocol, options and the
    // diagnostic's own identity. Presentation-only edits never affect a ref.
    let bytes = serde_json::to_vec(&(
        "lite.diagnostic.v2",
        env!("CARGO_PKG_VERSION"),
        &s.fingerprint,
        &s.selected,
        s.request.no_gc,
        s.request.api,
        s.request.project,
        &item["targets"],
        &item["code"],
        &item["reason"],
        &item["primary"],
        &item["related"],
        &item["message"],
    ))
    .expect("diagnostic fields are JSON values");
    // Never substitute the numeric id or a shared error token on hash failure.
    match crate::fingerprint(&bytes) {
        Ok(hash) => json!(format!("d2:{hash}")),
        Err(_) => Value::Null,
    }
}

/// Preserve analysis order, including ties, so a consumer can resolve a
/// reference to the exact diagnostic before paginating its evidence.
pub fn diagnostics_v2(a: &Analysis) -> Value {
    if a.diagnostics.is_empty() {
        return json!([]);
    }
    let mut affected = HashMap::new();
    for target in &a.snapshot.selected {
        if let Some(errors) = a.target_diagnostics.get(target) {
            for d in errors {
                let targets = affected.entry(key(d)).or_insert_with(Vec::new);
                if targets.last() != Some(&target) {
                    targets.push(target);
                }
            }
        }
    }
    let files = Files::Snapshot(&a.snapshot);
    let roles = roles::Roles::collect(a);
    let mut reports = Vec::with_capacity(a.diagnostics.len());
    for (i, d) in a.diagnostics.iter().enumerate() {
        let mut item = files.diagnostic(d, i + 1);
        let targets = affected.get(&key(d)).map_or(&[][..], Vec::as_slice);
        item["targets"] = json!(targets);
        item["reason"] = json!(reason(d, &roles));
        match d.code {
            "E0010" => item["phase"] = json!("lexer"),
            "E0007" => item["phase"] = json!("parser"),
            "E1002" => {
                inference(&files, d, &mut item);
                if item["type_parameter"].is_null()
                    && let Some((first, rest)) = targets.split_first()
                    && let Some(site) = roles.parameter(a, first, d)
                    && rest.iter().all(|t| roles.parameter(a, t, d) == Some(site))
                {
                    item["type_parameter"] = files.location(site);
                }
            }
            _ => {}
        }
        item["diagnostic_ref"] = reference(a, &item);
        reports.push(item);
    }
    Value::Array(reports)
}
