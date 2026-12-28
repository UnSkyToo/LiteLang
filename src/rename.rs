//! Restricted rename. Only edits reconstructed from this analysis may reach
//! the file transaction. A plan ID identifies a preview, never its authority.
mod page;
mod positions;
mod proof;

use lite::{
    analysis::{self, Analysis, Query},
    names::Symbol,
    parser::lexer::{Lexer, TokenKind},
    query,
    workspace::Snapshot,
};
use positions::Positions;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const STALE: &str = "改名计划已过期或与请求不符，请重新预览";

pub fn run(a: &Analysis, q: &Query) -> Result<(u8, Value), String> {
    if q.patch.is_some()
        || q.intent.is_some()
        || q.level.is_some()
        || q.name.is_some()
        || q.diagnostic.is_some()
        || q.span.is_some()
        || q.why
    {
        return Err("rename 不接受外部补丁或其他查询的专用参数".into());
    }
    if q.apply != q.plan_id.is_some() || q.plan_id.as_deref() == Some("") {
        return Err("应用改名需要同时指定 --apply 和 --plan-id".into());
    }
    let to = q.to.as_deref().ok_or("rename 需要 --to 新名称")?;
    // Allow exactly one token. The real parser and binder below decide which
    // words are reserved, including context-dependent ones.
    if to == "_"
        || !Lexer::new(to, 0)
            .next_token()
            .is_ok_and(|t| t.kind == TokenKind::Word && t.text == to)
    {
        return Err("--to 需要一个有效标识符".into());
    }

    let selected = query::select(a, q);
    let &[id] = selected.as_slice() else {
        // Reuse definition's argument checks, builtin handling and candidates.
        let (_, mut out) = query::run(
            a,
            &Query {
                kind: "definition".into(),
                file: q.file.clone(),
                offset: q.offset,
                symbol: q.symbol.clone(),
                ..Default::default()
            },
        )?;
        out["query"] = json!("rename");
        out["to"] = json!(to);
        return refuse(q, out, json!({"reason":"no_unique_user_declaration"}));
    };
    let s = &a.snapshot;
    let d = &a.index.symbols[id];
    let mut out = query::envelope(a, q);
    out["resolution"] = json!("resolved");
    out["symbol"] = query::symbol(a, id);
    out["to"] = json!(to);
    out["applied"] = json!(false);
    if !supported(s, d, to) {
        return refuse(
            q,
            out,
            json!({"reason":"unsupported_declaration","location":s.location(d.span)}),
        );
    }
    if d.name == to {
        return refuse(q, out, json!({"reason":"unchanged_name"}));
    }
    if let Some(problem) = proof::blocked(a) {
        if out["coverage"]["complete"] == true {
            out["coverage"]["complete"] = json!(false);
            out["coverage"]["blocked"] = json!([problem]);
        }
        return refuse(q, out, problem);
    }
    let positions = edits(a, id, to)?;
    let changes = changeset(s, &positions);
    let request = &s.request;
    let key = json!([
        "rename",
        q.json_version.unwrap_or(1),
        env!("CARGO_PKG_VERSION"),
        s.root,
        s.selected,
        request.project,
        request.target,
        request.all,
        request.no_gc,
        request.api,
        s.location(d.span),
        d.kind,
        d.name,
        to,
        changes
    ]);
    let plan = lite::fingerprint(key.to_string().as_bytes())?;
    if q.plan_id.as_ref().is_some_and(|given| *given != plan) {
        return Err(STALE.into());
    }

    let overlay = crate::changes::overlay(a, &changes)?;
    let after = analysis::analyze(request, &overlay)?;
    proof::inputs(a, &after, &overlay)?;
    if let Some(problem) = proof::blocked(&after) {
        out["candidate_diagnostics"] = after.diagnostics_json();
        out["changeset"] = changes;
        return refuse(q, out, json!({"reason":"rename_conflict","detail":problem}));
    }
    if let Err(problem) = proof::verify(a, &after, &positions, id, to) {
        return refuse(q, out, problem);
    }

    let unselected: Vec<_> = s
        .targets
        .keys()
        .filter(|t| !s.selected.contains(t))
        .collect();
    let public = d.public && d.kind == "function";
    let mut blocked = vec![];
    if request.project && !unselected.is_empty() {
        blocked.push(json!({"reason":"unselected_targets","targets":unselected}));
    }
    if public {
        out["external_callers"] = json!("unverified");
        if !request.project {
            blocked.push(json!({"reason":"public_function_requires_project"}));
        } else if !q.allow_public {
            blocked
                .push(json!({"reason":"public_confirmation_required","option":"--allow-public"}));
        }
    }
    let can_apply = blocked.is_empty();
    out["affected_targets"] = json!(
        positions
            .files
            .keys()
            .flat_map(|&file| &s.files[file].targets)
            .collect::<BTreeSet<_>>()
    );
    out["plan_id"] = json!(plan);
    out["apply_blocked"] = Value::Array(blocked);
    out["applied"] = json!(q.apply && can_apply);
    out["changeset"] = changes;
    // Validate the cursor and response budget before any file can be written.
    let out = page::finish(q, out)?;
    if q.apply && can_apply {
        crate::changes::commit(a, &overlay)?;
    }
    Ok((u8::from(q.apply && !can_apply), out))
}

fn refuse(q: &Query, mut out: Value, problem: Value) -> Result<(u8, Value), String> {
    // No plan can have been issued for this failed proof. In particular, a
    // byte offset from a stale preview may no longer select any declaration.
    if q.apply || q.cursor.is_some() {
        return Err(STALE.into());
    }
    out["applied"] = json!(false);
    out["apply_blocked"] = json!([problem]);
    Ok((1, page::finish(q, out)?))
}

fn supported(s: &Snapshot, d: &Symbol, to: &str) -> bool {
    let Some(file) = s.files.get(d.span.file) else {
        return false;
    };
    if file.embedded {
        return false;
    }
    match d.kind.as_str() {
        "local" => true,
        "parameter" => !file
            .tree
            .interfaces
            .iter()
            .flat_map(|i| &i.methods)
            .chain(file.tree.functions.iter().filter(|f| f.external))
            .any(|f| f.params.iter().any(|p| p.name.span == d.span)),
        "function" => {
            d.name != "Main"
                && to != "Main"
                && file
                    .tree
                    .functions
                    .iter()
                    .any(|f| f.name.span == d.span && !f.external)
        }
        _ => false,
    }
}

fn edits(a: &Analysis, id: usize, to: &str) -> Result<Positions, String> {
    let d = &a.index.symbols[id];
    let spans = std::iter::once(d.span)
        .chain(a.index.references(id).map(|u| u.span))
        .collect::<Vec<_>>();
    for &span in &spans {
        if a.snapshot.text(span) != d.name || a.snapshot.files[span.file].embedded {
            return Err("改名位置与原始标识符不符，已停止".into());
        }
    }
    let shorthand = (d.kind == "local"
        && a.index
            .uses
            .iter()
            .any(|u| u.span == d.span && u.role == "field"))
    .then_some((d.span, d.name.as_str()));
    Positions::new(spans, to, shorthand)
}

fn changeset(s: &Snapshot, positions: &Positions) -> Value {
    let mut files: Vec<_> = positions
        .files
        .iter()
        .map(|(&id, edits)| (&s.files[id], edits))
        .collect();
    files.sort_by_key(|(f, _)| (&f.module, &f.path));
    let files = files
        .into_iter()
        .map(|(f, edits)| {
            let edits = edits
                .iter()
                .map(|e| {
                    json!({
                        "start":e.old.start, "end":e.old.end,
                        "replacement":e.replacement, "group":"rename"
                    })
                })
                .collect::<Vec<_>>();
            json!({"file":f.path,"original_fingerprint":f.fingerprint,"edits":edits})
        })
        .collect::<Vec<_>>();
    json!({"version":1,"base_snapshot":s.fingerprint,"files":files})
}
