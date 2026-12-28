use super::*;
use std::collections::VecDeque;

pub(super) fn mode(m: Mode) -> &'static str {
    match m {
        Mode::Read => "read",
        Mode::Mut => "mut",
        Mode::Move => "move",
    }
}

pub(super) fn bound(b: &InterfaceRef) -> String {
    if b.args.is_empty() {
        display_name(&b.text)
    } else {
        Ty::Generic(
            b.text.clone(),
            b.args.iter().map(|a| a.ty.clone()).collect(),
        )
        .to_string()
    }
}

fn generics(v: &mut Value, params: &[Name], borrowed: &[Name], clauses: &[Constraint]) {
    v["type_parameters"] = Value::Array(
        params
            .iter()
            .map(|n| {
                let kind = if borrowed.iter().any(|b| b.text == n.text) {
                    "borrow"
                } else {
                    "value"
                };
                json!({"name":n.text,"constraint":kind})
            })
            .collect(),
    );
    v["constraints"]=Value::Array(clauses.iter().map(|c|json!({
        "parameter":c.parameter.text,"bounds":c.bounds.iter().map(bound).collect::<Vec<_>>()
    })).collect());
}

fn key(p: &Program, span: Span) -> Option<String> {
    if let Some(f) = p.functions.iter().find(|f| f.name.span == span) {
        return Some(f.name.text.clone());
    }
    p.types.iter().find_map(|t| {
        t.methods
            .iter()
            .find(|f| f.name.span == span)
            .map(|m| format!("{}.{}", t.name.text, m.name.text))
    })
}

/// Use the original signature even if checking failed. Do not turn missing
/// effect information into a claim that a function is pure.
pub(super) fn contract(a: &Analysis, id: usize) -> Value {
    let s = &a.index.symbols[id];
    let file = &a.snapshot.files[s.span.file];
    let p = &file.tree;
    let mut v = json!({"public":s.public});
    let functions = || {
        p.functions
            .iter()
            .chain(p.types.iter().flat_map(|t| &t.methods))
            .chain(p.interfaces.iter().flat_map(|i| &i.methods))
    };
    if let Some(f) = functions().find(|f| f.name.span == s.span) {
        generics(&mut v, &f.type_params, &f.borrowed, &f.constraints);
        v["params"]=Value::Array(f.params.iter().map(|p|json!({"name":p.name.text,
            "mode":mode(p.mode),"type":p.ty.ty.to_string(),"definition":a.snapshot.location(p.name.span)})).collect());
        v["return_type"] = json!(f.ret.ty.to_string());
        v["throws"] = json!(f.throws.as_ref().map(|t| t.ty.to_string()));
        if s.kind == "method" {
            v["receiver"] = json!(if f.mutable { "mut" } else { "read" });
        }
        if !f.error_params.is_empty() {
            v["incomplete"] = json!(true);
        }
        let mut summaries = BTreeMap::new();
        for target in &file.targets {
            let summary=a.checked.get(target).and_then(|c|{
                let name=key(&c.program,s.span)?;
                Some(json!({"effects":c.deps.effects(&name),"conditional_effects":c.deps.conditional(&name),
                    "io":c.deps.io(&name),"requires_gc":c.deps.requires_gc(&name)}))
            });
            summaries.insert(target, summary);
        }
        if let Some(Some(summary)) = summaries.values().next()
            && summaries
                .values()
                .all(|other| other.as_ref() == Some(summary))
        {
            for (k, item) in summary.as_object().unwrap() {
                v[k] = item.clone();
            }
        } else {
            v["effects"] = Value::Null;
            v["by_target"] = json!(summaries);
        }
    } else if let Some(t) = p.types.iter().find(|t| t.name.span == s.span) {
        generics(&mut v, &t.type_params, &[], &t.constraints);
        v["implements"] = json!(t.implements.iter().map(bound).collect::<Vec<_>>());
        v["key"] = json!(t.key);
        v["mutable"] = json!(t.mutable);
        v["unique"] = json!(t.unique);
        v["public_constructor"] = json!(t.constructor.is_some());
    } else if let Some(i) = p.interfaces.iter().find(|i| i.name.span == s.span) {
        generics(&mut v, &i.type_params, &[], &i.constraints);
    } else if let Some(e) = p.enums.iter().find(|e| e.name.span == s.span) {
        generics(&mut v, &e.type_params, &[], &e.constraints);
        v["key"] = json!(e.key);
    } else if let Some(param) = functions()
        .flat_map(|f| &f.params)
        .find(|p| p.name.span == s.span)
    {
        v["type"] = json!(param.ty.ty.to_string());
        v["mode"] = json!(mode(param.mode));
    } else if let Some(field) = p
        .types
        .iter()
        .flat_map(|t| &t.fields)
        .find(|f| f.name.span == s.span)
    {
        v["type"] = json!(field.ty.ty.to_string());
        v["mutable"] = json!(field.mutable);
    } else if let Some(case) = p
        .enums
        .iter()
        .flat_map(|e| &e.variants)
        .find(|c| c.name.span == s.span)
    {
        v["payload"] = json!(case.payload.as_ref().map(|t| t.ty.to_string()));
    } else if s.kind == "local" {
        v["scope"] = a.snapshot.location(s.scope);
        let types: BTreeMap<_, _> = file
            .targets
            .iter()
            .map(|target| {
                let ty = a
                    .evidence(target)
                    .and_then(|(_, facts)| {
                        facts.locals.get(&s.span).or_else(|| {
                            a.index
                                .references(id)
                                .find_map(|u| facts.types.get(&u.span))
                        })
                    })
                    .filter(|t| **t != Ty::Error);
                (target, ty.map(ToString::to_string))
            })
            .collect();
        if let Some(ty) = types.values().next()
            && types.values().all(|t| t == ty)
        {
            v["type"] = json!(ty);
        } else {
            v["type"] = Value::Null;
            v["by_target"] = json!(types);
        }
    }
    v
}

fn described(a: &Analysis, id: usize) -> Value {
    let mut v = symbol(a, id);
    v["contract"] = contract(a, id);
    v
}

fn match_sites(a: &Analysis, members: &[usize]) -> Vec<Value> {
    let uses: BTreeMap<_, _> = a
        .index
        .uses
        .iter()
        .filter(|u| u.state == "resolved" && u.definition.is_some_and(|id| members.contains(&id)))
        .map(|u| (u.span, u))
        .collect();
    let evidence = syntax::Evidence::collect(a, uses.keys().map(|s| s.file).collect());
    let mut matches = BTreeMap::<_, Vec<Value>>::new();
    for (span, pattern) in evidence.patterns {
        let start = Span::at(pattern.file, pattern.start, pattern.start);
        if let Some((_, u)) = uses
            .range(start..)
            .next()
            .filter(|(s, _)| contains(pattern, **s))
        {
            let mut item = site(a, u);
            item["variant"] = json!(u.name);
            matches.entry(span).or_default().push(item);
        }
    }
    let mut matches: Vec<_> = matches.into_iter().collect();
    matches.sort_by_key(|(s, _)| order(a, *s));
    matches
        .into_iter()
        .map(|(span, patterns)| {
            let mut v = a.snapshot.location(span);
            v["patterns"] = Value::Array(patterns);
            v["targets"] = json!(a.snapshot.files[span.file].targets);
            v
        })
        .collect()
}

/// These names merit review before choosing a replacement. Only the
/// separate rename command can establish capture for a particular new name.
fn occupied(a: &Analysis, id: usize) -> Vec<usize> {
    let d = &a.index.symbols[id];
    let module = &a.snapshot.files[d.span.file].module;
    let mut result = vec![];
    for (i, other) in a.index.symbols.iter().enumerate() {
        if i == id || a.snapshot.files[other.span.file].module != *module {
            continue;
        }
        let relevant = match d.kind.as_str() {
            "function" => matches!(
                other.kind.as_str(),
                "function" | "type" | "enum" | "interface" | "alias"
            ),
            "local" | "parameter" => match other.kind.as_str() {
                "alias" => other.span.file == d.span.file,
                "local" | "parameter" | "type_parameter" => {
                    contains(d.scope, other.scope) || contains(other.scope, d.scope)
                }
                _ => false,
            },
            _ => false,
        };
        if relevant {
            result.push(i);
        }
    }
    sorted(a, result)
}

fn reference(a: &Analysis, u: &Usage, evidence: &syntax::Evidence, expanded: bool) -> Value {
    let mut v = site(a, u);
    let mut snippet = u.span;
    if let Some(owner) = u.owner {
        v["caller"] = json!(a.index.symbols[owner].qualified);
    }
    if let Some(call) = evidence.calls.get(&u.span) {
        snippet = call.span;
        v["call"] = a.snapshot.location(call.span);
        v["arguments"] = Value::Array(
            call.args
                .iter()
                .map(|arg| {
                    json!({
                        "mode":mode(arg.mode),"site":a.snapshot.location(arg.span)
                    })
                })
                .collect(),
        );
        v["error_handling"] = json!(call.handling);
        if let Some(mapping) = call.mapping {
            v["mapping"] = json!({"name":mapping.text,"site":a.snapshot.location(mapping.span)});
        }
    }
    if expanded {
        v["snippet"] = json!({"site":a.snapshot.location(snippet),"text":a.snapshot.text(snippet)});
    }
    v
}

// Keep a shortest evidence path to each reachable declaration. The visited
// set is per direction, so mutual recursion terminates without hiding callers.
fn paths(a: &Analysis, root: usize, reverse: bool) -> Vec<Value> {
    let mut edges = BTreeMap::<usize, Vec<(usize, Span)>>::new();
    for u in &a.index.uses {
        if u.role == "call"
            && u.state == "resolved"
            && let (Some(src), Some(dst)) = (u.owner, u.definition)
        {
            let (from, to) = if reverse { (dst, src) } else { (src, dst) };
            edges.entry(from).or_default().push((to, u.span));
        }
    }
    for list in edges.values_mut() {
        list.sort_by_key(|(_, span)| order(a, *span));
    }
    let mut work = VecDeque::from([root]);
    let mut parents = BTreeMap::new();
    while let Some(src) = work.pop_front() {
        for &(dst, span) in edges.get(&src).into_iter().flatten() {
            if dst != root
                && let std::collections::btree_map::Entry::Vacant(entry) = parents.entry(dst)
            {
                entry.insert((src, span));
                work.push_back(dst);
            }
        }
    }
    sorted(a, parents.keys().copied().collect())
        .into_iter()
        .map(|id| {
            let mut path = vec![];
            let mut current = id;
            while let Some(&(parent, span)) = parents.get(&current) {
                path.push(a.snapshot.location(span));
                current = parent;
            }
            if !reverse {
                path.reverse();
            }
            json!({"symbol":described(a,id),"path":path})
        })
        .collect()
}

pub(super) fn collect(
    a: &Analysis,
    q: &Query,
    id: Option<usize>,
    out: &mut Value,
    rows: &mut page::Rows,
) -> Result<(), String> {
    let intent = q.intent.as_deref().unwrap_or("inspect");
    let level = q.level.as_deref().unwrap_or(if intent == "inspect" {
        "summary"
    } else {
        "direct"
    });
    if !matches!(intent, "inspect" | "change-signature" | "rename" | "extend") {
        return Err("未知 --intent，请使用 inspect、change-signature、rename 或 extend".into());
    }
    if !matches!(level, "summary" | "direct" | "expanded") {
        return Err("未知 --level，请使用 summary、direct 或 expanded".into());
    }
    out["intent"] = json!(intent);
    out["level"] = json!(level);
    if q.json_version == Some(2) && q.offset.is_some() && intent == "inspect" {
        let type_query = Query {
            kind: "type".into(),
            file: q.file.clone(),
            offset: q.offset,
            why: true,
            ..Default::default()
        };
        let (_, mut semantic) = typed(a, &type_query)?;
        if semantic["resolution"] == "resolved" {
            // Preserve identifier resolution (in particular ambiguity) and
            // attach the independently selected value, even on broken calls.
            semantic.as_object_mut().unwrap().remove("resolution");
            out.as_object_mut()
                .unwrap()
                .append(semantic.as_object_mut().unwrap());
        }
    }
    if out["resolution"] != "resolved" {
        return Ok(());
    }
    let expanded = level == "expanded";
    let mut conflicts = vec![];
    if let Some(id) = id {
        let s = &a.index.symbols[id];
        out["contract"] = contract(a, id);
        if intent == "rename" {
            conflicts = occupied(a, id);
            out["rename"] = json!({"scope":a.snapshot.location(s.scope),
                "external_callers_unverified":s.public,"new_name_checked":false,
                "potential_conflicts":conflicts.len()});
        }
        if level == "summary" {
            return Ok(());
        }
        if expanded {
            relations::explain(a, q, Some(id), out);
        }
        if matches!(s.kind.as_str(), "interface" | "enum" | "type") {
            let members = relations::members(a, id);
            rows.add("members", members.iter().map(|&i| described(a, i)));
            if s.kind == "interface" {
                relations::implementations(a, id, rows, expanded)?;
            }
            if s.kind == "enum" && intent == "extend" {
                rows.add("matches", match_sites(a, &members));
            }
            if intent == "extend" {
                return Ok(());
            }
        }
    } else if level == "summary" {
        return Ok(());
    }
    let builtin = out["symbol"]["definition"]["builtin"].as_str();
    let mut hits = references(a, id, builtin);
    if intent == "change-signature" {
        hits.retain(|u| matches!(u.role.as_str(), "call" | "construct"));
    }
    let syntax = if expanded || intent == "change-signature" {
        syntax::Evidence::collect(a, hits.iter().map(|u| u.span.file).collect())
    } else {
        syntax::Evidence::default()
    };
    rows.add(
        "references",
        hits.into_iter().map(|u| reference(a, u, &syntax, expanded)),
    );
    if expanded && let Some(id) = id {
        if intent == "rename" {
            rows.add(
                "potential_conflicts",
                conflicts.into_iter().map(|i| symbol(a, i)),
            );
        }
        let related = sorted(
            a,
            a.index
                .uses
                .iter()
                .filter(|u| u.role == "type" && u.state == "resolved" && u.owner == Some(id))
                .filter_map(|u| u.definition)
                .filter(|&i| i != id)
                .collect(),
        );
        rows.add(
            "related_types",
            related.into_iter().map(|i| described(a, i)),
        );
        rows.add("callers", paths(a, id, true));
        rows.add("callees", paths(a, id, false));
    }
    Ok(())
}
