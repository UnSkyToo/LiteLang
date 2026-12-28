//! Read-only navigation over a single frozen analysis. No path is opened here.
//! A selection uses snapshot-local declaration identities. Pagination only
//! affects presentation, never the index handed to change planning.
use crate::{
    analysis::{Analysis, Query},
    ast::*,
    names::Usage,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod context;
mod page;
mod relations;
mod syntax;
mod typed;
pub use typed::typed;
#[cfg(test)]
mod tests;

fn contains(outer: Span, inner: Span) -> bool {
    outer.file == inner.file && outer.start <= inner.start && inner.end <= outer.end
}

fn order(a: &Analysis, span: Span) -> (&str, &str, usize, usize) {
    let f = &a.snapshot.files[span.file];
    (&f.module, &f.path, span.start, span.end)
}

fn file(a: &Analysis, q: &Query) -> Option<FileId> {
    match &q.file {
        Some(path) => a.snapshot.file(&path.replace('\\', "/")),
        None if !a.snapshot.request.project && !a.snapshot.files.is_empty() => Some(0),
        None => None,
    }
}

fn at(a: &Analysis, q: &Query, span: Span) -> bool {
    q.offset.is_some_and(|n| span.start <= n && n < span.end) && file(a, q) == Some(span.file)
}

fn usage<'a>(a: &'a Analysis, q: &Query) -> Option<&'a Usage> {
    a.index.uses.iter().find(|u| at(a, q, u.span))
}

fn sorted(a: &Analysis, mut ids: Vec<usize>) -> Vec<usize> {
    ids.sort_by_key(|&id| {
        let s = &a.index.symbols[id];
        (order(a, s.span), &s.kind, &s.name)
    });
    ids.dedup();
    ids
}

/// Return all exact candidates. Callers requiring a unique, usable declaration
/// must match a singleton. Inaccessible or deferred uses cannot authorize edits.
pub fn select(a: &Analysis, q: &Query) -> Vec<usize> {
    let symbols = &a.index.symbols;
    match (&q.symbol, q.offset) {
        (Some(name), None) if q.file.is_none() => sorted(
            a,
            symbols
                .iter()
                .enumerate()
                .filter(|(_, s)| s.qualified == *name || (!name.contains('.') && s.name == *name))
                .map(|(i, _)| i)
                .collect(),
        ),
        (None, Some(_)) => {
            // A shorthand destructuring target introduces a local at the
            // same bytes as its field selector. Clicking the binding picks it.
            let mut ids: Vec<_> = symbols
                .iter()
                .enumerate()
                .filter(|(_, s)| at(a, q, s.span))
                .map(|(i, _)| i)
                .collect();
            if ids.is_empty() {
                ids.extend(
                    a.index
                        .uses
                        .iter()
                        .filter(|u| at(a, q, u.span) && u.state == "resolved")
                        .filter_map(|u| u.definition),
                );
            }
            sorted(a, ids)
        }
        _ => vec![],
    }
}

pub fn symbol(a: &Analysis, id: usize) -> Value {
    let Some(s) = a.index.symbols.get(id) else {
        return Value::Null;
    };
    let f = &a.snapshot.files[s.span.file];
    json!({"module":f.module,"name":s.name,"kind":s.kind,"qualified":s.qualified,
        "public":s.public,"definition":a.snapshot.location(s.span),"targets":f.targets})
}

fn site(a: &Analysis, u: &Usage) -> Value {
    let mut v = a.snapshot.location(u.span);
    v["role"] = json!(u.role);
    v["targets"] = json!(a.snapshot.files[u.span.file].targets);
    v["source"] = json!(if u.typed { "types" } else { "names" });
    if u.state != "resolved" {
        v["state"] = json!(u.state);
        v["reason"] = json!(u.reason);
    }
    v
}

fn references<'a>(a: &'a Analysis, id: Option<usize>, builtin: Option<&str>) -> Vec<&'a Usage> {
    let mut hits: Vec<_> = a
        .index
        .uses
        .iter()
        .filter(|u| {
            u.state == "resolved"
                && (id.is_some() && u.definition == id
                    || builtin.is_some() && u.builtin.as_deref() == builtin)
        })
        .collect();
    hits.sort_by_key(|u| (order(a, u.span), &u.role));
    hits.dedup_by_key(|u| (u.span, &u.role));
    hits
}

fn inputs(a: &Analysis, include: impl Fn(&str) -> bool) -> Value {
    let mut files: Vec<_> = a
        .snapshot
        .files
        .iter()
        .filter(|f| !f.embedded && include(&f.path))
        .collect();
    files.sort_by_key(|f| (&f.module, &f.path));
    Value::Array(
        files
            .into_iter()
            .map(|f| json!({"file":f.path,"fingerprint":f.fingerprint}))
            .collect(),
    )
}

/// Unpaged commands such as rename and impact may need any editable input.
pub fn envelope(a: &Analysis, q: &Query) -> Value {
    let snap = &a.snapshot;
    let scope = if !snap.request.project {
        "entry"
    } else if snap.request.all {
        "project"
    } else {
        "target"
    };
    let diagnostics = a.diagnostics_json();
    let mut blocked: Vec<_> = diagnostics
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| json!({"reason":d["code"],"location":d["primary"]}))
        .collect();
    if a.truncated || snap.truncated || a.index.truncated {
        blocked.push(json!({"reason":"diagnostics_truncated"}));
    }
    for f in &snap.files {
        if f.invalid {
            blocked.push(json!({"file":f.path,"reason":"invalid_input","targets":f.targets}));
        }
    }
    let mut pending: Vec<_> = a
        .index
        .uses
        .iter()
        .filter(|u| u.state != "resolved")
        .collect();
    pending.sort_by_key(|u| (order(a, u.span), &u.role));
    blocked.extend(pending.into_iter().map(|u| site(a, u)));
    json!({"version":1,"query":q.kind,"snapshot":snap.fingerprint,
        "inputs":inputs(a, |_|true),"diagnostics":diagnostics,
        "coverage":{"scope":scope,"targets":snap.selected,"complete":blocked.is_empty(),"blocked":blocked},
        "page":{"total":0,"returned":0,"truncated":false}})
}

fn lookup(a: &Analysis, q: &Query, out: &mut Value) -> Option<usize> {
    let ids = select(a, q);
    let u = usage(a, q);
    if let Some(u) = u {
        out["use"] = site(a, u);
    }
    match ids.as_slice() {
        [id] => {
            out["resolution"] = json!("resolved");
            out["symbol"] = symbol(a, *id);
            Some(*id)
        }
        [] => {
            if let Some(u) = u {
                if let Some(name) = &u.builtin
                    && u.state == "resolved"
                {
                    out["symbol"] =
                        json!({"kind":"builtin","name":name,"definition":{"builtin":name}});
                    out["resolution"] = json!("resolved");
                } else {
                    out["resolution"] = json!(if u.state == "resolved" {
                        "error"
                    } else {
                        &u.state
                    });
                    out["reason"] = json!(u.reason);
                    if let Some(id) = u.definition {
                        out["candidates"] = json!([symbol(a, id)]);
                    }
                }
            } else {
                out["resolution"] = json!("missing");
                out["reason"] = json!(if q.offset.is_some() {
                    "no_identifier"
                } else {
                    "not_found"
                });
            }
            None
        }
        _ => {
            out["resolution"] = json!("ambiguous");
            out["candidates"] = Value::Array(ids.into_iter().map(|id| symbol(a, id)).collect());
            None
        }
    }
}

fn validate(a: &Analysis, q: &Query) -> Result<(), String> {
    let listing = matches!(q.kind.as_str(), "symbols" | "deps");
    if q.symbol.is_some() && (q.offset.is_some() || q.file.is_some()) {
        return Err("--symbol 与 --file/--offset 互斥".into());
    }
    if q.file.is_some() && q.offset.is_none() && !listing {
        return Err("--file 需要 --offset".into());
    }
    if q.offset.is_some() && a.snapshot.request.project && q.file.is_none() {
        return Err("项目位置查询需要 --file".into());
    }
    if q.file.is_some() && file(a, q).is_none() {
        return Err("--file 不在所选目标的输入中".into());
    }
    if !listing && q.offset.is_none() && q.symbol.is_none() {
        return Err("请指定 --offset 或 --symbol".into());
    }
    if q.name.is_some() && q.kind != "symbols" {
        return Err("--name 只适用于 symbols".into());
    }
    if q.kind != "context" && (q.intent.is_some() || q.level.is_some()) {
        return Err("--intent 和 --level 只适用于 context".into());
    }
    if q.apply || q.to.is_some() || q.patch.is_some() || q.plan_id.is_some() || q.allow_public {
        return Err("只读查询不接受修改参数".into());
    }
    Ok(())
}

pub fn run(a: &Analysis, q: &Query) -> Result<(u8, Value), String> {
    validate(a, q)?;
    let mut out = envelope(a, q);
    let mut rows = page::Rows::default();
    let targeted = q.offset.is_some() || q.symbol.is_some();
    let id = if targeted {
        lookup(a, q, &mut out)
    } else {
        None
    };
    let builtin = out["symbol"]["definition"]["builtin"].as_str();
    let resolved = !targeted || out["resolution"] == "resolved";
    match q.kind.as_str() {
        "definition" => {}
        "resolve" => relations::explain(a, q, id, &mut out),
        "references" => {
            if resolved {
                rows.add(
                    "references",
                    references(a, id, builtin).into_iter().map(|u| site(a, u)),
                );
            }
        }
        "symbols" => {
            let ids = if targeted {
                select(a, q)
            } else {
                sorted(a, (0..a.index.symbols.len()).collect())
            };
            rows.add(
                "symbols",
                ids.into_iter()
                    .filter(|&i| {
                        let s = &a.index.symbols[i];
                        (targeted || q.file.is_none() || Some(s.span.file) == file(a, q))
                            && q.name
                                .as_ref()
                                .is_none_or(|name| *name == s.name || *name == s.qualified)
                    })
                    .map(|i| symbol(a, i)),
            );
        }
        "deps" if resolved => {
            let source = id
                .map(|i| a.index.symbols[i].span.file)
                .or_else(|| q.file.as_ref().and_then(|_| file(a, q)));
            rows.add("modules", relations::modules(a, source));
        }
        "implementations" if resolved => {
            let id = id.ok_or("内置名字没有显式实现声明")?;
            relations::implementations(a, id, &mut rows, false)?;
        }
        "context" => context::collect(a, q, id, &mut out, &mut rows)?,
        "deps" | "implementations" => {}
        _ => return Err(format!("未知的只读查询 {}", q.kind)),
    }
    let success = resolved && out["coverage"]["complete"] == true;
    let out = page::finish(a, q, out, rows)?;
    Ok((u8::from(!success), out))
}
