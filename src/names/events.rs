use super::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

/// Independent name-stage protocol, with source locators instead of IDs.
pub fn write(out: &mut impl Write, snapshot: &Snapshot, index: &Index) -> io::Result<()> {
    let project = snapshot.request.project;
    let mut modules = BTreeMap::<&str, Vec<&str>>::new();
    for f in &snapshot.files {
        modules.entry(&f.module).or_default().push(&f.path);
    }
    let order = |s: Span| {
        let f = &snapshot.files[s.file];
        (f.module.as_str(), f.path.as_str(), s.start, s.end)
    };
    let mut emit = |file: usize, mut data: Value| -> io::Result<()> {
        let input = &snapshot.files[file];
        data["module"] = json!(input.module);
        if project {
            data["targets"] = json!(input.targets);
        }
        writeln!(out, "{data}")
    };
    for (name, files) in &mut modules {
        files.sort();
        let file = snapshot.file(files[0]).unwrap();
        emit(file, json!({"event":"Module","module":name,"files":files}))?;
    }
    let mut imports = index.imports.iter().collect::<Vec<_>>();
    imports.sort_by_key(|i| order(i.span));
    for i in imports {
        let mut data = snapshot.location(i.span);
        data["event"] = json!("Import");
        data["alias"] = json!(i.alias);
        data["path"] = json!(i.path);
        data["state"] = json!(i.state);
        emit(i.span.file, data)?;
    }
    let mut scopes = index.scopes.iter().collect::<Vec<_>>();
    scopes.sort_by_key(|s| (order(s.span), &s.kind));
    for s in scopes {
        let mut data = snapshot.location(s.span);
        data["event"] = json!("Scope");
        data["kind"] = json!(s.kind);
        data["parent"] = s
            .parent
            .map(|p| snapshot.location(p))
            .unwrap_or(Value::Null);
        emit(s.span.file, data)?;
    }
    let mut symbols = index.symbols.iter().collect::<Vec<_>>();
    symbols.sort_by_key(|s| (order(s.span), &s.kind, &s.name));
    for s in symbols {
        let mut data = snapshot.location(s.span);
        data["event"] = json!("Declaration");
        data["kind"] = json!(s.kind);
        data["name"] = json!(s.name);
        data["public"] = json!(s.public);
        data["scope"] = snapshot.location(s.scope);
        emit(s.span.file, data)?;
    }
    let mut uses = index.uses.iter().collect::<Vec<_>>();
    uses.sort_by_key(|s| (order(s.span), &s.role, &s.name));
    let mut deferred = 0usize;
    for u in uses {
        let mut data = snapshot.location(u.span);
        data["event"] = json!("Use");
        data["role"] = json!(u.role);
        data["state"] = json!(u.state);
        if u.state != "resolved" {
            data["reason"] = json!(u.reason);
        }
        if u.state == "deferred" {
            deferred += 1
        }
        if let Some(id) = u.definition {
            let d = &index.symbols[id];
            let mut def = snapshot.location(d.span);
            def["kind"] = json!(d.kind);
            data["definition"] = def;
        } else if let Some(n) = &u.builtin {
            data["definition"] = json!({"builtin":n});
        }
        emit(u.span.file, data)?;
    }
    let mut diagnostics = index.diagnostics.iter().collect::<Vec<_>>();
    diagnostics.sort_by_key(|d| (order(d.primary), d.code));
    let truncated = index.truncated || diagnostics.len() > 500;
    diagnostics.truncate(500);
    for d in &diagnostics {
        let mut data = snapshot.location(d.primary);
        data["event"] = json!("Diagnostic");
        data["code"] = json!(d.code);
        data["related"] = Value::Array(
            d.related
                .iter()
                .map(|(s, _)| snapshot.location(*s))
                .collect(),
        );
        if let Some(action) = d.recovery {
            data["recovery"] = json!(action);
        }
        emit(d.primary.file, data)?;
    }
    let result = json!({"event":"Summary","phase":"names","version":1,
        "status":if diagnostics.is_empty()&&!truncated {"ok"}else{"error"},
        "files":snapshot.files.len(),"modules":modules.len(),"scopes":index.scopes.len(),
        "declarations":index.symbols.len(),"uses":index.uses.len(),"deferred":deferred,
        "errors":diagnostics.len(),"truncated":truncated});
    writeln!(out, "{result}")?;
    out.flush()
}
