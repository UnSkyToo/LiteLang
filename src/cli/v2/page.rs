//! A single cursor traverses all variable-length sections. Keep each row
//! intact and count the bytes of the actual compact JSON plus the CLI's LF.
use super::*;
use std::collections::BTreeSet;

struct Section {
    path: String,
    rows: Vec<Value>,
}

fn extract(value: &mut Value, path: &str, sections: &mut Vec<Section>) {
    match value {
        Value::Array(rows) if !rows.is_empty() => sections.push(Section {
            path: path.to_owned(),
            rows: std::mem::take(rows),
        }),
        Value::Object(fields) => {
            for (key, child) in fields {
                let key = key.replace('~', "~0").replace('/', "~1");
                let path = format!("{path}/{key}");
                if !matches!(
                    path.as_str(),
                    "/result/selected" | "/result/symbol" | "/result/use"
                ) {
                    extract(child, &path, sections);
                }
            }
        }
        _ => (),
    }
}

fn referenced<'a>(node: &'a Value, files: &mut BTreeSet<&'a str>) {
    match node {
        Value::Object(fields) => {
            if let Some(file) = node["file"].as_str() {
                files.insert(file);
            }
            if let Some(paths) = node["files"].as_array() {
                files.extend(paths.iter().filter_map(Value::as_str));
            }
            for value in fields.values() {
                referenced(value, files);
            }
        }
        Value::Array(items) => {
            for item in items {
                referenced(item, files);
            }
        }
        _ => (),
    }
}

fn inputs(s: &Snapshot, value: &Value, inventory: bool) -> Value {
    let mut paths = BTreeSet::new();
    if !inventory {
        referenced(value, &mut paths);
    }
    Value::Array(
        s.files
            .iter()
            .filter(|f| inventory || paths.contains(f.path.as_str()))
            .map(|f| {
                let mut row =
                    json!({"file":f.path,"fingerprint":f.fingerprint,"embedded":f.embedded});
                if inventory {
                    row["targets"] = json!(f.targets);
                    row["bytes"] = json!(f.bytes.len());
                }
                row
            })
            .collect(),
    )
}

fn token(key: &str, index: usize) -> Result<String, String> {
    let digest = lite::fingerprint(format!("{key}/{index}").as_bytes())?;
    Ok(format!("{index}.{digest}"))
}

fn start(q: &Query, key: &str, total: usize) -> Result<usize, String> {
    let Some(cursor) = &q.cursor else {
        return Ok(0);
    };
    let invalid = "续页游标无效，或快照与查询选项已变更";
    let index = cursor
        .split_once('.')
        .and_then(|(index, _)| index.parse().ok())
        .filter(|n| *n > 0 && *n < total)
        .ok_or(invalid)?;
    if *cursor != token(key, index)? {
        return Err(invalid.into());
    }
    Ok(index)
}

fn measure(value: &Value) -> usize {
    value.to_string().len() + 1
}

fn count(out: &mut Value, start: usize, end: usize, total: usize) {
    out["page"] = json!({"start":start,"total":total,"returned":end-start,
        "omitted":total-(end-start),"truncated":end<total});
    if let Some(c) = out.get_mut("coverage") {
        let n = c["blocked"].as_array().unwrap().len();
        c["blocked_returned"] = json!(n);
        c["blocked_omitted"] = json!(c["blocked_total"].as_u64().unwrap() - n as u64);
        if start > 0 || end < total {
            for (key, counts) in blocked_counts(c) {
                for (name, group) in c[key].as_object_mut().unwrap() {
                    let returned = counts.get(name).copied().unwrap_or_default();
                    group["returned"] = json!(returned);
                    group["omitted"] = json!(group["total"].as_u64().unwrap() - returned);
                }
            }
        }
    }
}

// A sliced ChangeSet would be valid input to impact with a different meaning.
// Export individual preview edits instead. Never expose an apply token on a
// partial page, including the last page reached via a continuation.
fn preview(out: &mut Value) {
    let result = &mut out["result"];
    if result["changeset"].is_null() {
        return;
    }
    let fields = result.as_object_mut().unwrap();
    fields.remove("plan_id");
    let mut changes = fields.remove("changeset").unwrap();
    let mut edits = Vec::new();
    for file in changes["files"].as_array_mut().unwrap() {
        let path = file["file"].clone();
        let fingerprint = file["original_fingerprint"].clone();
        for mut edit in file["edits"].as_array_mut().unwrap().drain(..) {
            edit["file"] = path.clone();
            edit["original_fingerprint"] = fingerprint.clone();
            edits.push(edit);
        }
    }
    fields.insert("edits".into(), Value::Array(edits));
}

// Project APIs group declarations under modules. Per-target facts likewise
// nest evidence under each target. In a paged response these collections
// need their own rows. A JSON Pointer refers to the full, ordered response,
// so two equal declarations or targets cannot steal each other's details.
fn nested(node: &mut Value, path: &str, inside_row: bool, details: &mut Vec<Value>) {
    match node {
        Value::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                nested(item, &format!("{path}/{i}"), true, details);
            }
        }
        Value::Object(fields) => {
            for (name, value) in fields {
                let field = name.replace('~', "~0").replace('/', "~1");
                let pointer = format!("{path}/{field}");
                nested(value, &pointer, inside_row, details);
                if inside_row
                    && matches!(
                        name.as_str(),
                        "imports"
                            | "functions"
                            | "interfaces"
                            | "types"
                            | "enums"
                            | "methods"
                            | "variants"
                            | "fields"
                            | "evidence"
                            | "callers"
                            | "snippets"
                            | "accesses"
                            | "cleanups"
                            | "gc_path"
                            | "related"
                            | "candidates"
                            | "paths"
                    )
                    && let Some(items) = value.as_array_mut()
                    && items.len() > 1
                {
                    let total = items.len();
                    for (index, item) in items.drain(..).enumerate() {
                        let mut row = json!({"path":pointer,"index":index});
                        row["item"] = item;
                        details.push(row);
                    }
                    *value = json!({"detail_path":pointer,"total":total});
                }
            }
        }
        _ => (),
    }
}

// Keep the direct cause before unrelated failures, retaining every id.
fn prioritize(out: &mut Value) {
    let selected = &out["result"]["selected"];
    let site = if selected.is_null() {
        &out["selection"]
    } else {
        selected
    };
    let reference = out["selection"]["diagnostic_ref"]
        .as_str()
        .or_else(|| out["result"]["diagnostic"]["diagnostic_ref"].as_str());
    let index = out["diagnostics"].as_array().unwrap().iter().position(|d| {
        if let Some(reference) = reference {
            return d["diagnostic_ref"] == reference;
        }
        let p = &d["primary"];
        let at = site["offset"].as_u64().or_else(|| site["start"].as_u64());
        p["file"] == site["file"]
            && at.is_some_and(|at| {
                p["start"].as_u64().is_some_and(|start| start <= at)
                    && p["end"].as_u64().is_some_and(|end| at < end)
            })
    });
    if let Some(index) = index {
        out["diagnostics"].as_array_mut().unwrap()[..=index].rotate_right(1);
    }
}

fn sections(out: &mut Value, inventory: bool) -> Vec<Section> {
    let mut sections = vec![];
    extract(&mut out["result"], "/result", &mut sections);
    sections.sort_by_key(|s| s.path != "/result/evidence");
    // Show one diagnostic up front and leave the remainder for continuation
    // after the evidence and command-specific rows.
    let diagnostics = out["diagnostics"].as_array_mut().unwrap();
    if !diagnostics.is_empty() {
        let tail = diagnostics.split_off(1);
        sections.insert(
            0,
            Section {
                path: "/diagnostics".into(),
                rows: std::mem::take(diagnostics),
            },
        );
        sections.push(Section {
            path: "/diagnostics".into(),
            rows: tail,
        });
    }
    if let Some(c) = out.get_mut("coverage") {
        extract(&mut c["blocked"], "/coverage/blocked", &mut sections);
    }
    if inventory {
        extract(&mut out["inputs"], "/inputs", &mut sections);
    }
    sections
}

pub(super) fn finish(mut out: Value, s: Option<&Snapshot>, q: &Query) -> Result<Value, Failure> {
    let inventory = matches!(
        q.kind.as_str(),
        "check" | "api" | "build" | "impact" | "rename" | "fix"
    );
    prioritize(&mut out);
    out["diagnostics_total"] = json!(out["diagnostics"].as_array().unwrap().len());
    if let Some(s) = s {
        out["inputs"] = inputs(s, &out, inventory);
    }
    let mut rows = sections(&mut out, inventory);
    let total = rows.iter().map(|r| r.rows.len()).sum();
    for section in &mut rows {
        out.pointer_mut(&section.path)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .append(&mut section.rows);
    }
    count(&mut out, 0, total, total);
    let Some(limit) = q.max_bytes else {
        return Ok(out);
    };
    let bytes = serde_json::to_vec(&out).expect("JSON command report");
    let required = bytes.len() + 1;
    if q.cursor.is_none() && required <= limit {
        return Ok(out);
    }
    if q.kind == "build" && out["ok"] == true {
        if q.cursor.is_some() {
            return Err(Failure::Tool("构建不接受续页游标".into()));
        }
        return Err(Failure::Budget(required));
    }
    let identity = json!([
        2,
        env!("CARGO_PKG_VERSION"),
        s.map(|s| (
            &s.request.entry,
            s.request.project,
            s.request.all,
            &s.request.target,
            s.request.no_gc,
            s.request.api
        )),
        q.kind,
        q.file,
        q.offset,
        q.span,
        q.symbol,
        q.why,
        q.diagnostic,
        q.name,
        q.intent,
        q.level,
        q.to,
        q.patch,
        q.allow_public,
        q.max_bytes,
        lite::fingerprint(&bytes)?
    ]);
    drop(bytes);
    let key = lite::fingerprint(identity.to_string().as_bytes())?;
    preview(&mut out);
    let mut details = Vec::new();
    nested(&mut out["result"], "/result", false, &mut details);
    nested(&mut out["diagnostics"], "/diagnostics", false, &mut details);
    if !inventory && s.is_some() {
        out["inputs"] = json!([]);
    }
    let mut rows = sections(&mut out, inventory);
    if !details.is_empty() {
        out["details"] = json!([]);
        rows.push(Section {
            path: "/details".into(),
            rows: details,
        });
    }
    let total = rows.iter().map(|r| r.rows.len()).sum();
    let start = start(q, &key, total)?;
    if total == 0 {
        return Err(Failure::Budget(required));
    }

    let render = |end: usize| -> Result<Value, Failure> {
        let mut page = out.clone();
        let mut base = 0;
        for section in &rows {
            let lo = start.saturating_sub(base).min(section.rows.len());
            let hi = end.saturating_sub(base).min(section.rows.len());
            if lo < hi {
                page.pointer_mut(&section.path)
                    .unwrap()
                    .as_array_mut()
                    .unwrap()
                    .extend_from_slice(&section.rows[lo..hi]);
            }
            base += section.rows.len();
        }
        count(&mut page, start, end, total);
        if end < total {
            page["page"]["next_cursor"] = json!(token(&key, end)?);
        }
        if let Some(s) = s
            && !inventory
        {
            page["inputs"] = inputs(s, &page, false);
        }
        Ok(page)
    };
    // Bound the largest probe by the rows alone. Try the final page first
    // since dropping the cursor can make it smaller than the previous prefix.
    let mut bytes = 0;
    let mut hi = total;
    for (i, row) in rows.iter().flat_map(|r| &r.rows).enumerate().skip(start) {
        bytes += measure(row);
        if bytes > limit {
            hi = i + 1;
            break;
        }
    }
    let probe = render(hi)?;
    let mut minimum = measure(&probe);
    if minimum <= limit {
        return Ok(probe);
    }
    let mut lo = start;
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        let size = measure(&render(mid)?);
        if size <= limit {
            lo = mid;
        } else {
            hi = mid;
            minimum = minimum.min(size);
        }
    }
    if lo == start {
        if start == 0 {
            minimum = minimum.min(required);
        }
        return Err(Failure::Budget(minimum));
    }
    render(lo)
}
