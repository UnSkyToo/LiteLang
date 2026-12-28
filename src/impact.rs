//! Read-only impact queries. A supplied ChangeSet is never a write plan.
use lite::{
    analysis::{self, Analysis, Query},
    query, workspace,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod diff;
mod evidence;
mod paths;
mod source;
#[cfg(test)]
mod tests;
mod typed;

pub fn run(a: &Analysis, q: &Query) -> Result<(u8, Value), String> {
    if q.apply || q.allow_public || q.to.is_some() || q.plan_id.is_some() {
        return Err("impact 只读，不接受写入或改名选项".into());
    }
    if (q.cursor.is_some() && q.json_version != Some(2))
        || q.intent.is_some()
        || q.level.is_some()
        || q.name.is_some()
        || q.diagnostic.is_some()
        || q.why
        || q.span.is_some()
    {
        return Err("impact 不支持游标、上下文或名称筛选选项".into());
    }
    let mut out = query::envelope(a, q);
    let mut count = 0;
    if q.patch.is_none() || q.offset.is_some() || q.symbol.is_some() || q.file.is_some() {
        count += paths::collect(a, q, &mut out)?;
    }
    if let Some(path) = &q.patch {
        let bytes = std::fs::read(path).map_err(|e| format!("无法读取补丁 {path}，{e}"))?;
        let patch: Value =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
                .map_err(|e| format!("无效的 ChangeSet JSON，{e}"))?;
        let overlay = crate::changes::overlay(a, &patch)?;
        let mut after = candidate(&a.snapshot, &overlay)?;
        out["unreachable_edits"] = json!(
            overlay
                .keys()
                .filter(|p| after.snapshot.file(p).is_none())
                .collect::<Vec<_>>()
        );
        crate::fix::classify(&mut after.diagnostics);
        // Re-read the base, including dependencies omitted by the candidate.
        let disk = workspace::snapshot(&a.snapshot.request, &Default::default())?;
        if disk.fingerprint != a.snapshot.fingerprint
            || disk.root != a.snapshot.root
            || after.snapshot.root != a.snapshot.root
            || after.snapshot.selected != a.snapshot.selected
            || after.snapshot.manifest != a.snapshot.manifest
            || after.snapshot.files.iter().any(|f| {
                a.snapshot.file(&f.path).is_some_and(|id| {
                    &f.bytes != overlay.get(&f.path).unwrap_or(&a.snapshot.files[id].bytes)
                })
            })
        {
            return Err("候选复查期间基准快照已变更".into());
        }
        // A changed import can bring new inputs into the candidate which
        // are not covered by the original snapshot's fingerprint.
        if after
            .snapshot
            .files
            .iter()
            .any(|f| a.snapshot.file(&f.path).is_none())
        {
            let active = overlay
                .iter()
                .filter(|(k, _)| after.snapshot.file(k).is_some())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if workspace::snapshot(&a.snapshot.request, &active)?.fingerprint
                != after.snapshot.fingerprint
            {
                return Err("候选复查期间新增依赖已变更".into());
            }
        }
        if out.get("symbol").is_some() {
            out["potential_calls"] = out["actual_calls"].take();
        }
        out["mode"] = json!("patch");
        count += compare(a, &after, q, &patch, &overlay, &mut out);
    } else {
        out["mode"] = json!("potential");
    }
    out["page"] = json!({"total":count,"returned":count,"truncated":false});
    if q.json_version != Some(2)
        && let Some(limit) = q.max_bytes
    {
        let required = out.to_string().len() + 1;
        if limit < required {
            return Err(format!(
                "impact 完整报告至少需要 {required} 字节（含末尾 LF）"
            ));
        }
    }
    let complete = a.ok()
        && out["after_ok"] != false
        && out["coverage"]["complete"] == true
        && (out.get("resolution").is_none() || out["resolution"] == "resolved");
    Ok((u8::from(!complete), out))
}

// A validated multi-file patch can remove the only import of another
// edited file. The loader accepts overlays for reachable files only. On
// that path, discover the closure in waves, following a changed file's
// imports only after its replacement has actually been parsed.
fn candidate(base: &workspace::Snapshot, edits: &workspace::Overlay) -> Result<Analysis, String> {
    let error = match analysis::analyze(&base.request, edits) {
        Err(e) if edits.len() > 1 => e,
        result => return result,
    };
    let mut active = workspace::Overlay::new();
    loop {
        let snapshot = workspace::snapshot(&base.request, &active)?;
        let mut pending = snapshot
            .selected
            .iter()
            .map(|t| &snapshot.targets[t])
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        let count = active.len();
        while let Some(module) = pending.pop() {
            if !seen.insert(module) {
                continue;
            }
            for file in snapshot.files.iter().filter(|f| f.module == *module) {
                if let Some(bytes) = edits.get(&file.path)
                    && !active.contains_key(&file.path)
                {
                    active.insert(file.path.clone(), bytes.clone());
                } else {
                    pending.extend(file.tree.imports.iter().map(|i| &i.text));
                }
            }
        }
        if active.len() == edits.len() {
            return Err(error);
        }
        if active.len() == count {
            let after = analysis::analyze(&base.request, &active)?;
            if edits
                .keys()
                .any(|p| !active.contains_key(p) && after.snapshot.file(p).is_some())
            {
                return Err(error);
            }
            return Ok(after);
        }
    }
}

fn compare(
    before: &Analysis,
    after: &Analysis,
    q: &Query,
    patch: &Value,
    overlay: &workspace::Overlay,
    out: &mut Value,
) -> usize {
    let edits = diff::Edits::new(patch);
    let mut candidate = query::envelope(after, q);
    if q.json_version == Some(2) {
        out["diagnostics"] = lite::report::diagnostics_v2(before);
        candidate["diagnostics"] = lite::report::diagnostics_v2(after);
    }
    let delta = edits.diagnostics(&out["diagnostics"], &candidate["diagnostics"]);
    out["diagnostic_changes"] = delta;
    out["diagnostic_changes"]["complete"] = json!(!before.truncated && !after.truncated);
    out["before_ok"] = json!(before.ok());
    out["after_ok"] = json!(after.ok());
    out["before_diagnostics"] = out["diagnostics"].take();
    out["diagnostics"] = candidate["diagnostics"].take();
    out["after_snapshot"] = candidate["snapshot"].take();
    out["after_inputs"] = candidate["inputs"].take();
    out["before_coverage"] = out["coverage"].clone();
    out["after_coverage"] = candidate["coverage"].take();
    if out["after_coverage"]["complete"] != true {
        out["coverage"]["complete"] = json!(false);
        let mut blocks = out["after_coverage"]["blocked"].clone();
        for row in blocks.as_array_mut().unwrap() {
            row["phase"] = json!("after");
        }
        out["coverage"]["blocked"]
            .as_array_mut()
            .unwrap()
            .append(blocks.as_array_mut().unwrap());
    }
    let mut count = 0;
    for (section, collect) in [
        ("members", source::members as fn(&Analysis) -> Vec<Value>),
        ("imports", source::imports),
        ("declarations", source::declarations),
        ("contracts", source::contracts),
        ("bindings", source::bindings),
        ("calls", source::calls),
    ] {
        let delta = edits.compare(collect(before), collect(after));
        count += delta.len();
        out[section] = Value::Array(delta);
    }
    let mut targets = BTreeSet::new();
    let mut retest = BTreeSet::new();
    let mut effects = vec![];
    let mut capabilities = vec![];
    let mut calls = vec![];
    let mut unknown = vec![];
    let mut compared = vec![];
    let mut checks = vec![];
    let mut instances = vec![];
    let mut known_calls = vec![];
    let old_members = source::members_at_calls(&before.snapshot);
    let new_members = source::members_at_calls(&after.snapshot);
    for key in ["types", "permissions", "costs"] {
        out[key] = json!([]);
    }
    if after.diagnostics.iter().any(|d| d.code == "E0501") {
        retest.insert("gc");
    }
    for name in &before.snapshot.selected {
        let old = before.checked.get(name);
        let new = after.checked.get(name);
        let check = |a: &Analysis| {
            json!({
                "checked":a.checked.contains_key(name),
                "diagnostics":a.target_diagnostics.get(name).map(Vec::len),
                "partial":a.partial.contains_key(name)
            })
        };
        checks.push(json!({"target":name,"before":check(before),"after":check(after)}));
        let changed = [before, after].iter().any(|a| {
            a.snapshot
                .files
                .iter()
                .any(|f| f.targets.contains(name) && overlay.contains_key(&f.path))
        });
        if changed {
            targets.insert(name);
            retest.extend(["data", "resource_lifetime"]);
            if [old, new].iter().flatten().any(|p| {
                p.roots
                    .iter()
                    .any(|r| p.deps.io(r).iter().any(|s| s == "stdout"))
            }) {
                retest.insert("output_protocol");
            }
        } else if old.is_some() && new.is_some() {
            // No edit was reachable from this target in either graph.
            compared.push(name);
            continue;
        }
        let left = old.map(|p| typed::ProgramFacts::new(&before.snapshot, name, p, &old_members));
        let right = new.map(|p| typed::ProgramFacts::new(&after.snapshot, name, p, &new_members));
        let previous = evidence::Evidence::new(before, name, &old_members);
        let current = evidence::Evidence::new(after, name, &new_members);
        count += previous.compare(&current, &edits, out);
        let (Some(left), Some(right)) = (&left, &right) else {
            // Expose concrete instances on a successful side without ever
            // claiming that they were added to or removed from an empty set.
            for (valid, missing, known) in [("before", "after", left), ("after", "before", right)] {
                if let Some(known) = known {
                    let one_side = |item: Value| {
                        json!({
                            (valid):item, (missing):{"target":name,"status":"blocked","reason":"check_failed"}
                        })
                    };
                    instances.extend(known.instances().into_iter().map(one_side));
                    known_calls.extend(known.calls().into_iter().map(one_side));
                }
            }
            let summary = |p: &lite::CheckedProgram| {
                p.roots
                    .iter()
                    .map(|name| {
                        json!({
                            "entry":name,"effects":p.deps.effects(name),"io":p.deps.io(name),
                            "requires_gc":if p.deps.requires_gc(name) {Some(true)} else {p.deps.unknown_indirect(name).is_none().then_some(false)},
                            "status":if p.deps.unknown_indirect(name).is_some() {"blocked"} else {"known"}
                        })
                    })
                    .collect::<Vec<_>>()
            };
            unknown.push(
                json!({"target":name,"before_checked":old.is_some(),"after_checked":new.is_some(),
                "before":old.map(summary),"after":new.map(summary),
                "reason":"check_failed","effects":null,"io":null,"requires_gc":null,
                "capabilities":null,"actual_calls":null}),
            );
            continue;
        };
        compared.push(name);
        instances.extend(edits.compare(left.instances(), right.instances()));
        effects.extend(edits.compare(left.summaries(), right.summaries()));
        capabilities.extend(edits.compare(left.capabilities(), right.capabilities()));
        calls.extend(edits.compare(left.calls(), right.calls()));
    }
    if effects.iter().any(|v| {
        v["before"]["requires_gc"] != v["after"]["requires_gc"]
            && (v["before"]["requires_gc"] == true || v["after"]["requires_gc"] == true)
    }) {
        retest.insert("gc");
    }
    if effects.iter().any(|row| {
        ["effects", "io", "conditional_effects"]
            .iter()
            .any(|field| {
                let tags = |side: &str| {
                    row[side][*field]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                };
                tags("before") != tags("after")
            })
    }) {
        retest.insert("external_effects");
    }
    for (section, rows) in [
        ("effects", effects),
        ("capabilities", capabilities),
        ("actual_calls", calls),
    ] {
        count += rows.len();
        out[section] = if compared.is_empty() {
            Value::Null
        } else {
            Value::Array(rows)
        };
    }
    out["checked_targets"] = json!(compared);
    if out["costs"].as_array().is_some_and(|rows| !rows.is_empty()) {
        retest.insert("allocation_and_copy");
    }
    if out["permissions"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        retest.insert("ownership");
    }
    count += instances.len() + known_calls.len();
    out["checks"] = Value::Array(checks);
    out["instances"] = Value::Array(instances);
    out["known_calls"] = Value::Array(known_calls);
    out["unknown"] = Value::Array(unknown);
    out["affected_targets"] = json!(targets);
    out["behavior_verified"] = json!(false);
    out["execution"] = json!("not_run");
    out["retest"] = json!(retest);
    count
        + out["diagnostic_changes"]["added"].as_array().unwrap().len()
        + out["diagnostic_changes"]["removed"]
            .as_array()
            .unwrap()
            .len()
}
