//! Match locations across snapshots only after checking file membership and
//! the exact bytes used for the second analysis. IDs never cross snapshots.
use super::positions::Positions;
use lite::{
    CheckedProgram,
    analysis::Analysis,
    ast::{Function, Span},
    names::Index,
    workspace::Overlay,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

pub(super) fn inputs(a: &Analysis, b: &Analysis, overlay: &Overlay) -> Result<(), String> {
    let old = &a.snapshot;
    let new = &b.snapshot;
    if old.root != new.root
        || old.manifest != new.manifest
        || old.targets != new.targets
        || old.selected != new.selected
        || old.files.len() != new.files.len()
        || !old.files.iter().zip(&new.files).all(|(x, y)| {
            x.path == y.path
                && x.module == y.module
                && x.targets == y.targets
                && x.embedded == y.embedded
                && overlay.get(&x.path).unwrap_or(&x.bytes) == &y.bytes
        })
    {
        return Err("改名复查期间输入或目标发生变化，请重新预览".into());
    }
    Ok(())
}

pub(super) fn blocked(a: &Analysis) -> Option<Value> {
    let s = &a.snapshot;
    if let Some(d) = a.index.diagnostics.first() {
        return Some(json!({
            "reason": d.code, "location":s.location(d.primary), "message":d.message,
            "related":d.related.iter().map(|(pos,_)|s.location(*pos)).collect::<Vec<_>>()
        }));
    }
    if !a.ok() || a.index.truncated || s.truncated {
        return Some(json!({"reason":"source_errors_or_truncation"}));
    }
    if let Some(file) = s.files.iter().find(|f| f.invalid || f.targets.is_empty()) {
        return Some(json!({"reason":"invalid_input","file":file.path}));
    }
    if let Some(import) = a.index.imports.iter().find(|i| i.state != "resolved") {
        return Some(json!({"reason":"incomplete_import","location":s.location(import.span)}));
    }
    if s.selected.is_empty() || s.selected.iter().any(|t| !a.checked.contains_key(t)) {
        return Some(json!({"reason":"unchecked_target"}));
    }
    if let Some(u) = a.index.uses.iter().find(|u| {
        u.state != "resolved"
            || u.definition.is_some() == u.builtin.is_some()
            || u.definition.is_some_and(|i| i >= a.index.symbols.len())
            || u.owner.is_some_and(|i| i >= a.index.symbols.len())
    }) {
        return Some(
            json!({"reason":"incomplete_binding","location":s.location(u.span),
            "name":u.name,"state":u.state,"detail":u.reason}),
        );
    }
    None
}

pub(super) fn verify(
    a: &Analysis,
    b: &Analysis,
    edits: &Positions,
    id: usize,
    to: &str,
) -> Result<(), Value> {
    bindings(&a.index, &b.index, edits, id, to)
        .map_err(|span| json!({"reason":"binding_changed","location":a.snapshot.location(span)}))?;
    for (target, before) in &a.checked {
        if !b
            .checked
            .get(target)
            .is_some_and(|after| contracts(before, after, edits))
        {
            return Err(json!({"reason":"contract_changed","target":target}));
        }
    }
    Ok(())
}

fn bindings(a: &Index, b: &Index, edits: &Positions, id: usize, to: &str) -> Result<(), Span> {
    let mut declarations = b
        .symbols
        .iter()
        .map(|s| (s.span, s))
        .collect::<BTreeMap<_, _>>();
    if declarations.len() != b.symbols.len() {
        return Err(a.symbols[id].span);
    }
    for (i, old) in a.symbols.iter().enumerate() {
        let new = declarations
            .remove(&edits.declaration(old.span))
            .ok_or(old.span)?;
        let expected = if i == id { to } else { &old.name };
        if new.name != expected
            || new.kind != old.kind
            || new.public != old.public
            || new.scope != edits.span(old.scope)
            || new.extent != edits.declaration(old.extent)
        {
            return Err(old.span);
        }
    }
    if !declarations.is_empty() {
        return Err(a.symbols[id].span);
    }

    // Compare as a multiset, since a location may carry several facts.
    let mut uses = BTreeMap::new();
    let target = |i: usize| b.symbols[i].span;
    for u in &b.uses {
        let key = (
            u.span,
            u.role.as_str(),
            u.name.as_str(),
            u.definition.map(target),
            u.builtin.as_deref(),
            u.owner.map(target),
        );
        *uses.entry(key).or_insert(0usize) += 1;
    }
    let mapped = |i: usize| edits.declaration(a.symbols[i].span);
    for u in &a.uses {
        let name = if u.definition == Some(id) {
            to
        } else {
            &u.name
        };
        let key = (
            edits.usage(u.span),
            u.role.as_str(),
            name,
            u.definition.map(mapped),
            u.builtin.as_deref(),
            u.owner.map(mapped),
        );
        let count = uses.get_mut(&key).ok_or(u.span)?;
        *count = count.checked_sub(1).ok_or(u.span)?;
    }
    if a.uses.len() != b.uses.len() {
        return Err(a.symbols[id].span);
    }
    Ok(())
}

fn contracts(before: &CheckedProgram, after: &CheckedProgram, edits: &Positions) -> bool {
    fn same<T: Eq>(a: &HashMap<Span, T>, b: &HashMap<Span, T>, edits: &Positions) -> bool {
        a.len() == b.len() && a.iter().all(|(s, t)| b.get(&edits.span(*s)) == Some(t))
    }
    fn functions(p: &CheckedProgram) -> impl Iterator<Item = (&Function, String)> {
        p.program
            .functions
            .iter()
            .map(|f| (f, f.name.text.clone()))
            .chain(p.program.types.iter().flat_map(|t| {
                t.methods
                    .iter()
                    .map(|f| (f, format!("{}.{}", t.name.text, f.name.text)))
            }))
    }
    let (a, b) = (&before.facts, &after.facts);
    // The shared index can merge identical uses across targets. Check each
    // target's type-dependent bindings independently as well.
    if a.resolved.len() != b.resolved.len()
        || a.builtins.len() != b.builtins.len()
        || !a.resolved.iter().all(|(site, def)| {
            b.resolved.get(&edits.usage(*site)) == Some(&edits.declaration(*def))
        })
        || !a
            .builtins
            .iter()
            .all(|(site, name)| b.builtins.get(&edits.usage(*site)) == Some(name))
    {
        return false;
    }
    if !same(&a.types, &b.types, edits)
        || !same(&a.throws, &b.throws, edits)
        || !same(&a.type_args, &b.type_args, edits)
        || a.dispatch.len() != b.dispatch.len()
        || !a.dispatch.iter().all(|(s, x)| {
            b.dispatch.get(&edits.span(*s)).is_some_and(|y| {
                x.receiver == y.receiver && x.method == y.method && x.interface == y.interface
            })
        })
    {
        return false;
    }
    let mut new = functions(after)
        .map(|(f, key)| (f.name.span, (f, key)))
        .collect::<BTreeMap<_, _>>();
    for (x, old_key) in functions(before) {
        let Some((y, new_key)) = new.remove(&edits.span(x.name.span)) else {
            return false;
        };
        if x.mutable != y.mutable
            || x.ret.ty != y.ret.ty
            || x.throws.as_ref().map(|t| &t.ty) != y.throws.as_ref().map(|t| &t.ty)
            || x.params.len() != y.params.len()
            || !x
                .params
                .iter()
                .zip(&y.params)
                .all(|(p, q)| p.mode == q.mode && p.ty.ty == q.ty.ty)
            || before.deps.io(&old_key) != after.deps.io(&new_key)
            || before.deps.effects(&old_key) != after.deps.effects(&new_key)
            || before.deps.conditional(&old_key) != after.deps.conditional(&new_key)
            || before.deps.requires_gc(&old_key) != after.deps.requires_gc(&new_key)
        {
            return false;
        }
    }
    new.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite::names::{Symbol, Usage};

    #[test]
    fn accepts_renumbering_but_rejects_rebinding_at_unedited_sites() {
        let symbol = |start, name: &str| {
            let span = Span::new(start, start + 1);
            Symbol {
                name: name.into(),
                qualified: name.into(),
                kind: "local".into(),
                public: false,
                span,
                extent: span,
                scope: Span::new(0, 60),
            }
        };
        let a = Index {
            symbols: vec![symbol(1, "x"), symbol(4, "y"), symbol(10, "y")],
            uses: vec![Usage {
                name: "y".into(),
                span: Span::new(19, 20),
                role: "read".into(),
                state: "resolved".into(),
                reason: String::new(),
                definition: Some(1),
                owner: None,
                builtin: None,
                typed: false,
            }],
            ..Default::default()
        };
        let mut b = a.clone();
        b.symbols[0].name = "z".into();
        b.symbols.swap(1, 2);
        b.uses[0].definition = Some(2);
        let edits = Positions::new(vec![a.symbols[0].span], "z", None).unwrap();
        assert_eq!(bindings(&a, &b, &edits, 0, "z"), Ok(()));
        b.uses[0].definition = Some(1);
        assert_eq!(bindings(&a, &b, &edits, 0, "z"), Err(a.uses[0].span));
    }
}
