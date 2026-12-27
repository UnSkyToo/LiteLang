//! Text and editor output project the same diagnostic records.
use crate::{ast::*, diag::Diagnostic, graph::Dependencies};
use serde_json::{Value, json};
use std::fmt::Write;

fn location(file: &str, span: Span) -> Value {
    json!({ "file": file, "start": span.start, "end": span.end })
}

fn path_step(file: &str, name: &str, span: Span) -> Value {
    json!({"name": name, "site": location(file, span)})
}

fn diagnostic(file: &str, d: &Diagnostic) -> Value {
    let related = d
        .related
        .iter()
        .map(|(span, reason)| {
            let mut item = location(file, *span);
            item["reason"] = json!(reason);
            item
        })
        .collect::<Vec<_>>();
    let suggestions = d
        .suggestions
        .iter()
        .map(|(action, effect)| json!({ "action": action, "effect": effect }))
        .collect::<Vec<_>>();
    let mut result = json!({
        "code": d.code, "severity": "error", "message": d.message,
        "primary": location(file, d.primary), "related": related, "suggestions": suggestions,
    });
    if !d.gc_path.is_empty() {
        result["gc_path"] = Value::Array(
            d.gc_path
                .iter()
                .map(|(name, span)| path_step(file, name, *span))
                .collect(),
        );
    }
    result
}

pub fn errors(file: &str, diagnostics: &[Diagnostic]) -> Value {
    let items = diagnostics
        .iter()
        .map(|d| diagnostic(file, d))
        .collect::<Vec<_>>();
    json!({"version": 1, "ok": false, "diagnostics": items})
}

pub fn text(file: &str, source: &[u8], diagnostics: &[Diagnostic]) -> String {
    let mut starts = vec![0];
    starts.extend(
        source
            .iter()
            .enumerate()
            .filter_map(|(i, c)| (*c == b'\n').then_some(i + 1)),
    );
    let position = |span: Span| {
        let at = span.start.min(source.len());
        let line = starts.partition_point(|&offset| offset <= at);
        let col = String::from_utf8_lossy(&source[starts[line - 1]..at])
            .chars()
            .count()
            + 1;
        format!("{file}:{line}:{col}")
    };
    let mut out = String::new();
    for d in diagnostics {
        writeln!(
            out,
            "{} error[{}] {}",
            position(d.primary),
            d.code,
            d.message
        )
        .unwrap();
        for (span, reason) in &d.related {
            writeln!(out, "  {} {reason}", position(*span)).unwrap();
        }
        for (action, effect) in &d.suggestions {
            writeln!(out, "  {action} — {effect}").unwrap();
        }
    }
    out
}

pub fn status(file: &str, deps: &Dependencies) -> Value {
    let path = deps
        .path("Main")
        .into_iter()
        .map(|step| path_step(file, &step.name, step.span))
        .collect::<Vec<_>>();
    json!({
        "version": 1, "ok": true, "diagnostics": [],
        "requires_gc": deps.requires_gc("Main"), "gc_path": path
    })
}

fn signature(function: &Function, owner: Option<&str>, deps: &Dependencies) -> Value {
    let name = &function.name.text;
    let key = owner
        .map(|t| format!("{t}.{name}"))
        .unwrap_or_else(|| name.clone());
    let params = function
        .params
        .iter()
        .map(|p| {
            let mode = match p.mode {
                Mode::Read => "read",
                Mode::Mut => "mut",
                Mode::Move => "move",
            };
            json!({"name":p.name.text, "mode":mode, "type":p.ty.ty.to_string()})
        })
        .collect::<Vec<_>>();
    let mut result = json!({
        "name":name, "params":params, "return_type": function.ret.ty.to_string(),
        "requires_gc": deps.requires_gc(&key)
    });
    if owner.is_some() {
        result["receiver"] = json!(if function.mutable { "mut" } else { "read" });
    }
    result
}

pub fn api(file: &str, program: &Program, deps: &Dependencies) -> Value {
    let mut out = status(file, deps);
    out["functions"] = Value::Array(
        program
            .functions
            .iter()
            .map(|f| signature(f, None, deps))
            .collect(),
    );
    out["types"] = Value::Array(
        program
            .types
            .iter()
            .map(|t| {
                let fields = t.fields.iter().map(|f| {
            json!({"name": f.name.text, "mutable": f.mutable, "type": f.ty.ty.to_string()})
        }).collect::<Vec<_>>();
                let methods = t
                    .methods
                    .iter()
                    .map(|f| signature(f, Some(&t.name.text), deps))
                    .collect::<Vec<_>>();
                json!({
                    "name": t.name.text, "mutable": t.mutable, "fields": fields, "methods": methods,
                    "shared_only": t.fields.iter().any(|f| matches!(f.ty.ty, Ty::Shared(..)))
                })
            })
            .collect(),
    );
    out
}
