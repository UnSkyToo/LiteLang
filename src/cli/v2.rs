//! JSON v2 presentation. Neither the page nor its cursor is a source of
//! semantic facts or an input to the edit transaction.
use super::*;
use lite::{query, workspace::Snapshot};
use std::collections::BTreeMap;

mod page;

pub(super) enum Failure {
    Tool(String),
    Budget(usize),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Tool(message)
    }
}

impl Failure {
    pub(super) fn message(self) -> String {
        match self {
            Self::Tool(message) => message,
            Self::Budget(n) => format!("--max-bytes 太小，本页至少需要 {n} 字节（含末尾 LF）"),
        }
    }

    pub(super) fn report(self, kind: &str) -> Value {
        let mut out = json!({"version":2, "command":kind, "ok":false, "resolution":"error"});
        let reason = match &self {
            Self::Budget(bytes) => {
                out["required_bytes"] = json!(bytes);
                "budget_too_small"
            }
            Self::Tool(message) if message.contains("游标") => "invalid_cursor",
            Self::Tool(message) if message.contains("过期") => "stale_reference",
            Self::Tool(_) => "tool_error",
        };
        let message = self.message();
        out["diagnostics"] = json!([{"code":"E9001","reason":reason,"severity":"error",
            "message":message,"primary":Snapshot::manifest_location(&message),
            "related":[],"suggestions":[]}]);
        out
    }
}

fn validate(request: &Request, q: &Query) -> Result<(), String> {
    if q.cursor.is_some() && q.max_bytes.is_none() {
        return Err("续页游标需要原查询的 --max-bytes".into());
    }
    if q.apply && q.max_bytes.is_some() {
        return Err("--apply 需要完整复核，不能与 --max-bytes 或 --cursor 同用".into());
    }
    if q.level
        .as_deref()
        .is_some_and(|s| !matches!(s, "summary" | "direct" | "expanded"))
    {
        return Err("无效的 --level".into());
    }
    if q.kind == "explain" || q.intent.as_deref() == Some("fix") {
        if q.offset.is_some() || q.span.is_some() || q.symbol.is_some() || q.file.is_some() {
            return Err("诊断查询不接受其他定位参数".into());
        }
        if q.diagnostic.is_none()
            && (q.kind != "explain"
                || request.project
                || request.no_gc
                || request.entry.ends_with(".lite"))
        {
            return Err("查询具体诊断需要 --diagnostic，查询通用规则用 explain E1002".into());
        }
    }
    if q.offset.is_some() && q.span.is_some() {
        return Err("--span 和 --offset 互斥".into());
    }
    if matches!(q.kind.as_str(), "type" | "ownership") && q.offset.is_none() && q.span.is_none() {
        return Err("请指定 --offset 或 --span".into());
    }
    if request.project && (q.offset.is_some() || q.span.is_some()) && q.file.is_none() {
        return Err("项目位置查询需要 --file".into());
    }
    Ok(())
}

fn selection(s: &Snapshot, q: &Query) -> Result<Value, String> {
    if let Some(d) = &q.diagnostic {
        return Ok(json!({"diagnostic_ref":d}));
    }
    if let Some(name) = &q.symbol {
        return Ok(json!({"symbol":name}));
    }
    if q.file.is_none() && q.offset.is_none() && q.span.is_none() {
        return Ok(Value::Null);
    }
    let file = match q.file.as_deref() {
        Some(path) => s.file(path).and_then(|id| s.files.get(id)),
        None => s.files.first(),
    }
    .ok_or("--file 不在所选目标的输入中")?;
    if let Some((start, end)) = q.span {
        if file.invalid || file.text.get(start..end).is_none() {
            return Err("--span 越界或切开了 UTF-8 字符".into());
        }
        Ok(json!({"file":file.path,"start":start,"end":end}))
    } else if let Some(offset) = q.offset {
        if offset > file.bytes.len() || !file.invalid && !file.text.is_char_boundary(offset) {
            return Err("--offset 越界或切开了 UTF-8 字符".into());
        }
        Ok(json!({"file":file.path,"offset":offset}))
    } else {
        Ok(json!({"file":file.path}))
    }
}

pub(super) fn execute(request: Request, q: Query, probe: bool) -> Result<(u8, Value), Failure> {
    validate(&request, &q)?;
    let kind = q.kind.as_str();
    if kind == "explain" && q.diagnostic.is_none() {
        let result = report::explain(&request.entry)?;
        let out = json!({"version":2,"command":kind,"ok":true,
            "selection":{"code":request.entry},"resolution":"resolved",
            "result":result,"diagnostics":[]});
        return Ok((0, page::finish(out, None, &q)?));
    }

    let mut a = analysis::analyze(&request, &Overlay::new())?;
    fix::classify(&mut a.diagnostics);
    let selected = selection(&a.snapshot, &q)?;
    let full = Query {
        max_bytes: None,
        cursor: None,
        ..q.clone()
    };
    let typed =
        matches!(kind, "type" | "ownership" | "explain") || q.intent.as_deref() == Some("fix");
    let (mut status, mut result) = match kind {
        _ if typed => query::typed(&a, &full)?,
        "check" | "build" | "api" => project(kind, &a)?,
        "fix" => fix::project(&a, q.apply)?,
        "rename" => rename::run(&a, &full)?,
        "impact" => impact::run(&a, &full)?,
        _ => query::run(&a, &full)?,
    };
    // An applied fix reports the remaining errors. Retain the original
    // snapshot on the ChangeSet and never attach old refs to new positions.
    if kind == "fix" && result["applied"] == true {
        let edits = crate::changes::overlay(&a, &result["changeset"])?;
        let mut current = analysis::analyze(&request, &Overlay::new())?;
        if current.snapshot.manifest != a.snapshot.manifest
            || current.snapshot.files.len() != a.snapshot.files.len()
            || !current
                .snapshot
                .files
                .iter()
                .zip(&a.snapshot.files)
                .all(|(now, old)| {
                    now.path == old.path && now.bytes == *edits.get(&old.path).unwrap_or(&old.bytes)
                })
        {
            return Err(Failure::Tool("修复后快照已变更，请重新检查".into()));
        }
        result["original"]["diagnostics"] = report::diagnostics_v2(&a);
        result["original"]["snapshot"] = json!(a.snapshot.fingerprint);
        result["original"]["inputs"] = result["inputs"].take();
        fix::classify(&mut current.diagnostics);
        a = current;
    }
    let mut coverage = result
        .as_object_mut()
        .and_then(|o| o.remove("coverage"))
        .unwrap_or_else(|| query::envelope(&a, &full)["coverage"].take());
    if typed && coverage["complete"] != true {
        status = status.max(1);
    }
    let mut diagnostics = report::diagnostics_v2(&a);
    if !typed {
        let fields = result.as_object_mut().expect("command report");
        for key in ["query", "version", "snapshot", "page", "inputs"] {
            fields.remove(key);
        }
        if let Some(mut old) = fields.remove("diagnostics") {
            if q.patch.is_some() {
                fields.insert("after_diagnostics".into(), old);
                fields.insert("before_diagnostics".into(), diagnostics.clone());
            } else if status == 2
                && let Some(items) = old.as_array_mut()
            {
                diagnostics
                    .as_array_mut()
                    .unwrap()
                    .extend(items.drain(..).filter(|d| d["code"] == "E9002"));
            }
        }
    }
    let resolution = result.get("resolution").cloned().unwrap_or_else(|| {
        if typed && result["selected"].is_null() && q.diagnostic.is_none() {
            json!("missing")
        } else {
            json!("resolved")
        }
    });
    let mut out = json!({"version":2,"command":kind,"query":kind,"ok":status==0,
        "snapshot":a.snapshot.fingerprint,"targets":a.snapshot.selected,
        "selection":selected,"resolution":resolution});
    summarize(&mut coverage, &diagnostics, &result["after_diagnostics"]);
    out["coverage"] = coverage;
    out["diagnostics"] = diagnostics;
    out["result"] = result;
    let out = page::finish(out, Some(&a.snapshot), &q)?;
    if kind == "build" && status == 0 {
        build(&a, probe, &out["result"])?;
    }
    Ok((status, out))
}

// The v1 coverage projection already includes unresolved uses and truncated
// analysis. A diagnostic shared by several targets is one blocked location,
// and contributes once to each target it actually affected.
fn summarize(coverage: &mut Value, diagnostics: &Value, after: &Value) {
    let blocked = coverage["blocked"].as_array_mut().unwrap();
    let mut candidate = 0;
    for (index, item) in blocked.iter_mut().enumerate() {
        let d = if item["phase"] == "after" {
            candidate += 1;
            &after[candidate - 1]
        } else {
            &diagnostics[index]
        };
        if item["targets"].is_null()
            && d["targets"].is_array()
            && item["location"] == d["primary"]
            && item["reason"] == d["code"]
        {
            item["targets"] = d["targets"].clone();
        }
    }
    coverage["blocked_total"] = json!(blocked.len());
    for (key, counts) in blocked_counts(coverage) {
        coverage[key] = Value::Object(
            counts
                .into_iter()
                .map(|(name, total)| (name, json!({"total":total,"returned":total,"omitted":0})))
                .collect(),
        );
    }
}

fn blocked_counts(coverage: &Value) -> [(&'static str, BTreeMap<String, u64>); 2] {
    let mut reasons = BTreeMap::new();
    let mut targets = BTreeMap::new();
    for item in coverage["blocked"].as_array().unwrap() {
        let reason = item["reason"].as_str().unwrap_or("unknown");
        *reasons.entry(reason.to_owned()).or_default() += 1;
        for name in item["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            *targets.entry(name.to_owned()).or_default() += 1;
        }
    }
    [
        ("blocked_by_reason", reasons),
        ("blocked_by_target", targets),
    ]
}
