//! Potential impact uses reverse edges. Keep direct review sites separate
//! from transitive callers and module reachability.
use lite::{
    analysis::{Analysis, Query},
    ast::Span,
    query,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn order(a: &Analysis, span: Span) -> (&str, &str, usize, usize) {
    let f = &a.snapshot.files[span.file];
    (&f.module, &f.path, span.start, span.end)
}

pub(super) fn collect(a: &Analysis, q: &Query, out: &mut Value) -> Result<usize, String> {
    let refs = Query {
        kind: "references".into(),
        patch: None,
        cursor: None,
        max_bytes: None,
        ..q.clone()
    };
    let (_, mut info) = query::run(a, &refs)?;
    for key in [
        "symbol",
        "resolution",
        "reason",
        "candidates",
        "use",
        "references",
    ] {
        if let Some(v) = info.get_mut(key) {
            out[key] = v.take();
        }
    }
    if out["resolution"] != "resolved" {
        return Ok(0);
    }
    let count = out["references"].as_array().map_or(0, Vec::len);
    let ids = query::select(a, q);
    let [id] = ids.as_slice() else {
        return Ok(count);
    };
    let s = &a.index.symbols[*id];
    let f = &a.snapshot.files[s.span.file];
    out["affected_targets"] = json!(f.targets);
    let mut relations = vec![];
    let mut roots = vec![(*id, vec![])];
    let mut related = BTreeSet::new();
    // Link only methods on a type that explicitly names this interface.
    // An arbitrary method with a matching name cannot form an edge.
    for file in &a.snapshot.files {
        for t in &file.tree.types {
            for clause in &t.implements {
                let Some(interface) = a
                    .index
                    .uses
                    .iter()
                    .find(|u| {
                        u.span.file == clause.span.file
                            && u.span.start >= clause.span.start
                            && u.span.end <= clause.span.end
                            && u.state == "resolved"
                            && u.definition
                                .is_some_and(|i| a.index.symbols[i].kind == "interface")
                    })
                    .and_then(|u| u.definition)
                else {
                    continue;
                };
                let contract = &a.index.symbols[interface];
                let Some(ty) = a.index.symbol_at(t.name.span) else {
                    continue;
                };
                let selected_type = ty == *id || interface == *id;
                if !selected_type
                    && (s.kind != "method" || (s.scope != t.span && s.scope != contract.extent))
                {
                    continue;
                }
                let mut methods = vec![];
                for method in &t.methods {
                    if !selected_type && s.name != method.name.text {
                        continue;
                    }
                    let Some(implementation) = a.index.symbol_at(method.name.span) else {
                        continue;
                    };
                    let Some(required) = a.index.symbols.iter().position(|d| {
                        d.kind == "method"
                            && d.scope == contract.extent
                            && d.name == method.name.text
                    }) else {
                        continue;
                    };
                    methods.push(json!({"contract":query::symbol(a,required),"implementation":query::symbol(a,implementation)}));
                    related.insert((method.name.span, contract.span));
                    if interface == *id || *id == required {
                        roots.push((implementation,vec![json!({"relation":"implements","site":a.snapshot.location(clause.span),
                            "method":a.snapshot.location(method.name.span)})]));
                    }
                }
                if selected_type || !methods.is_empty() {
                    relations.push(json!({"interface":query::symbol(a,interface),"implementation":query::symbol(a,ty),
                        "contract":super::source::interface_name(clause),
                        "site":a.snapshot.location(clause.span),"methods":methods}));
                }
            }
        }
    }
    let mut actual = vec![];
    if !related.is_empty() || matches!(s.kind.as_str(), "function" | "method") {
        let members = super::source::members_at_calls(&a.snapshot);
        for (target, p) in &a.checked {
            let facts = super::typed::ProgramFacts::new(&a.snapshot, target, p, &members);
            actual.extend(facts.calls_matching(|method, interface| {
                method == s.span
                    || interface.is_some_and(|contract| related.contains(&(method, contract)))
            }));
        }
    }
    let paths = callers(a, roots);
    let deps = dependencies(a, &f.module);
    let total = count + relations.len() + actual.len() + paths.len() + deps.len();
    out["implementations"] = Value::Array(relations);
    out["actual_calls"] = Value::Array(actual);
    out["callers"] = Value::Array(paths);
    out["reverse_dependencies"] = Value::Array(deps);
    Ok(total)
}

fn callers(a: &Analysis, roots: Vec<(usize, Vec<Value>)>) -> Vec<Value> {
    let mut reverse = BTreeMap::<usize, Vec<_>>::new();
    for u in &a.index.uses {
        if u.state == "resolved"
            && let (Some(id), Some(owner)) = (u.definition, u.owner)
        {
            reverse
                .entry(id)
                .or_default()
                .push((u.span, owner, &u.role));
        }
    }
    for edges in reverse.values_mut() {
        edges.sort_by_key(|(span, _, role)| (order(a, *span), *role));
    }
    let mut rows = vec![];
    let mut queue = VecDeque::from(roots);
    let mut seen = BTreeSet::new();
    while let Some((id, path)) = queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        for &(span, owner, role) in reverse.get(&id).into_iter().flatten() {
            let mut steps = path.clone();
            steps.push(json!({"relation":role,"site":a.snapshot.location(span),
                "definition":a.snapshot.location(a.index.symbols[id].span)}));
            let row = json!({"site":a.snapshot.location(span),"caller":query::symbol(a,owner),"path":steps,
                "review":if path.is_empty() {"direct"} else {"indirect"}});
            rows.push((span, row));
            if !seen.contains(&owner) {
                queue.push_back((owner, steps));
            }
        }
    }
    rows.sort_by_key(|(span, _)| order(a, *span));
    rows.into_iter().map(|(_, r)| r).collect()
}

fn dependencies(a: &Analysis, module: &str) -> Vec<Value> {
    let mut rows = vec![];
    let mut reverse = BTreeMap::<&str, Vec<_>>::new();
    for i in &a.index.imports {
        if i.state == "resolved" {
            reverse.entry(&i.path).or_default().push(i.span);
        }
    }
    for edges in reverse.values_mut() {
        edges.sort_by_key(|&s| order(a, s));
    }
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::from([(module, Vec::<Value>::new())]);
    while let Some((name, path)) = queue.pop_front() {
        if !seen.insert(name) {
            continue;
        }
        for &span in reverse.get(name).into_iter().flatten() {
            let file = &a.snapshot.files[span.file];
            let mut steps = path.clone();
            steps.push(
                json!({"module":file.module,"imports":name,"site":a.snapshot.location(span)}),
            );
            rows.push((
                span,
                json!({"module":file.module,"targets":file.targets,"path":steps}),
            ));
            if !seen.contains(file.module.as_str()) {
                queue.push_back((&file.module, steps));
            }
        }
    }
    rows.sort_by_key(|(span, _)| order(a, *span));
    rows.into_iter().map(|(_, r)| r).collect()
}
