use super::*;
use crate::names::Import;
use crate::parser::lexer::{Lexer, TokenKind};

fn import(a: &Analysis, edge: &Import) -> Value {
    let mut v = a.snapshot.location(edge.span);
    v["path"] = json!(edge.path);
    v["alias"] = json!(edge.alias);
    v["state"] = json!(edge.state);
    v["targets"] = json!(a.snapshot.files[edge.span.file].targets);
    v
}

pub(super) fn modules(a: &Analysis, source: Option<FileId>) -> Vec<Value> {
    let mut modules = BTreeMap::<&str, BTreeSet<&str>>::new();
    let mut edges = BTreeMap::<&str, Vec<&Import>>::new();
    for f in &a.snapshot.files {
        modules.entry(&f.module).or_default().insert(&f.path);
    }
    for edge in &a.index.imports {
        edges
            .entry(&a.snapshot.files[edge.span.file].module)
            .or_default()
            .push(edge);
    }
    for imports in edges.values_mut() {
        imports.sort_by_key(|e| order(a, e.span));
    }
    let mut result = vec![];
    for (name, paths) in modules {
        if source.is_some_and(|id| a.snapshot.files[id].module != name) {
            continue;
        }
        let mut transitive = BTreeSet::new();
        let mut work = vec![name];
        while let Some(next) = work.pop() {
            for edge in edges.get(next).into_iter().flatten() {
                if edge.state == "resolved"
                    && edge.path != name
                    && transitive.insert(edge.path.as_str())
                {
                    work.push(&edge.path);
                }
            }
        }
        let imports: Vec<_> = edges
            .get(name)
            .into_iter()
            .flatten()
            .map(|e| import(a, e))
            .collect();
        let targets: BTreeSet<_> = a
            .snapshot
            .files
            .iter()
            .filter(|f| f.module == name)
            .flat_map(|f| &f.targets)
            .collect();
        result.push(json!({"module":name,"files":paths,"imports":imports,"transitive":transitive,"targets":targets}));
    }
    result
}

/// Show scopes containing the token, inner first. Only the recorded binding
/// supplies the destination, even when lookup stopped on an inaccessible name.
pub(super) fn explain(a: &Analysis, q: &Query, id: Option<usize>, out: &mut Value) {
    let hit = usage(a, q);
    let Some(span) = hit
        .map(|u| u.span)
        .or_else(|| id.map(|i| a.index.symbols[i].span))
    else {
        return;
    };
    let mut scopes: Vec<_> = a
        .index
        .scopes
        .iter()
        .filter(|s| contains(s.span, span))
        .collect();
    scopes.sort_by_key(|s| s.span.end - s.span.start);
    let mut path: Vec<_> = scopes
        .into_iter()
        .map(|s| json!({"kind":s.kind,"scope":a.snapshot.location(s.span)}))
        .collect();
    let f = &a.snapshot.files[span.file];
    path.push(json!({"file":f.path,"module":f.module}));
    let dest = id
        .or_else(|| {
            hit.filter(|_| out["resolution"] != "ambiguous")
                .and_then(|u| u.definition)
        })
        .map(|i| &a.index.symbols[i]);
    let alias = dest.filter(|s| s.kind == "alias").or_else(|| {
        let before = a
            .index
            .uses
            .iter()
            .filter(|u| u.span.file == span.file && u.span.end <= span.start)
            .max_by_key(|u| u.span.end)?;
        if before.role != "qualifier" || hit.is_none() {
            return None;
        }
        // An earlier qualifier in a recovered expression need not belong
        // to this identifier. Accept exactly one dot plus trivia.
        let mut gap = Lexer::new(f.text.get(before.span.end..span.start)?, span.file);
        if gap.next_token().ok()?.text != "." || gap.next_token().ok()?.kind != TokenKind::Eof {
            return None;
        }
        Some(&a.index.symbols[before.definition?])
    });
    if let Some(alias) = alias
        && let Some(edge) = a.index.imports.iter().find(|edge| {
            edge.span.file == alias.span.file
                && edge.alias == alias.name
                && f.tree
                    .aliases
                    .get(&edge.span)
                    .map_or_else(|| contains(edge.span, alias.span), |n| n.span == alias.span)
        })
    {
        path.push(
            json!({"import":import(a,edge),"alias_definition":a.snapshot.location(alias.span)}),
        );
    }
    if let Some(s) = dest {
        path.push(json!({"kind":s.kind,"scope":a.snapshot.location(s.scope),
            "module":a.snapshot.files[s.span.file].module,"definition":a.snapshot.location(s.span),
            "public":s.public}));
    }
    out["lookup"] = Value::Array(path);
}

pub(super) fn members(a: &Analysis, id: usize) -> Vec<usize> {
    let owner = &a.index.symbols[id];
    sorted(
        a,
        a.index
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.scope == owner.extent && matches!(s.kind.as_str(), "variant" | "method" | "field")
            })
            .map(|(i, _)| i)
            .collect(),
    )
}

/// Restrict method lookup to an explicit interface edge identified by its
/// bound path. A structural lookalike or a where bound is never an edge.
pub(super) fn implementations(
    a: &Analysis,
    id: usize,
    rows: &mut page::Rows,
    expanded: bool,
) -> Result<(), String> {
    let selected = &a.index.symbols[id];
    let (interface, method) = match selected.kind.as_str() {
        "interface" => (id, None),
        "method" => {
            let owner = a
                .index
                .symbols
                .iter()
                .position(|s| s.kind == "interface" && s.extent == selected.scope)
                .ok_or("请选择接口或接口方法")?;
            (owner, Some(&selected.name))
        }
        _ => return Err("请选择接口或接口方法".into()),
    };
    let owner = &a.index.symbols[interface];
    let mut results = Vec::new();
    let refs = references(a, Some(interface), None);
    for file in &a.snapshot.files {
        for t in &file.tree.types {
            for clause in &t.implements {
                let Some(edge) = refs.iter().find(|u| contains(clause.span, u.span)) else {
                    continue;
                };
                let Some(ty) = a.index.symbol_at(t.name.span) else {
                    continue;
                };
                let methods: Vec<_> = t
                    .methods
                    .iter()
                    .filter(|m| method.is_none_or(|n| n == &m.name.text))
                    .filter_map(|m| a.index.symbol_at(m.name.span))
                    .filter(|&i| {
                        a.index.symbols.iter().any(|s| {
                            s.scope == owner.extent
                                && s.kind == "method"
                                && s.name == a.index.symbols[i].name
                        })
                    })
                    .map(|i| {
                        let mut v = symbol(a, i);
                        if expanded {
                            v["contract"] = context::contract(a, i);
                        }
                        v
                    })
                    .collect();
                let mut record = symbol(a, ty);
                record["site"] = site(a, edge);
                if !clause.args.is_empty() {
                    record["interface"] = json!(context::bound(clause));
                }
                record["methods"] = Value::Array(methods);
                results.push((edge.span, record));
            }
        }
    }
    results.sort_by_key(|(span, _)| order(a, *span));
    rows.add("implementations", results.into_iter().map(|(_, r)| r));
    // Monomorphisation records the actual call edge at the original AST span.
    // Preserve caller instances separately when a generic has multiple uses.
    let mut dispatches = Vec::new();
    let calls = syntax::Evidence::collect(
        a,
        a.checked
            .values()
            .flat_map(|p| p.facts.dispatch.keys().map(|s| s.file))
            .collect(),
    );
    let call_names: BTreeMap<_, _> = calls
        .calls
        .iter()
        .map(|(name, call)| (call.span, *name))
        .collect();
    for (target, p) in &a.checked {
        let Some(i) = p
            .program
            .interfaces
            .iter()
            .find(|i| i.name.span == owner.span)
        else {
            continue;
        };
        for (caller, calls) in &p.native.facts.calls {
            for (callee, span) in calls {
                let origin = Span::at(span.file, span.start, span.end);
                let Some(dispatch) = p.facts.dispatch.get(&origin) else {
                    continue;
                };
                let source = call_names
                    .get(&origin)
                    .and_then(|s| p.facts.contracts.get(s))
                    .map_or_else(
                        || dispatch.interface == i.name.text,
                        |contracts| {
                            i.methods.iter().any(|m| {
                                m.name.text == dispatch.method && contracts.contains(&m.name.span)
                            })
                        },
                    );
                if !source || method.is_some_and(|m| *m != dispatch.method) {
                    continue;
                }
                let Some(instance) = p.native.instances.iter().find(|x| x.symbol == *callee) else {
                    continue;
                };
                let Some((record, method)) = instance.declaration.rsplit_once('.') else {
                    continue;
                };
                let definition = p
                    .program
                    .types
                    .iter()
                    .find(|t| t.name.text == record)
                    .and_then(|t| t.methods.iter().find(|m| m.name.text == method))
                    .map(|m| a.snapshot.location(m.name.span));
                let caller_args =
                    p.native
                        .instances
                        .iter()
                        .find(|x| x.symbol == *caller)
                        .map(|x| {
                            x.arguments
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                        });
                let item = json!({"target":target,"site":a.snapshot.location(origin),"method":dispatch.method,
                    "caller_instance":caller,"caller_type_arguments":caller_args,
                    "instance":callee,"declaration":display_name(&instance.declaration),"definition":definition,
                    "type_arguments":instance.arguments.iter().map(ToString::to_string).collect::<Vec<_>>()});
                dispatches.push((*span, target, caller, callee, item));
            }
        }
    }
    dispatches.sort_by_key(|(span, t, c, d, _)| (order(a, *span), *t, *c, *d));
    rows.add("instances", dispatches.into_iter().map(|(_, _, _, _, v)| v));
    Ok(())
}
