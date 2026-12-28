//! Pagination happens after sorting and merging identities. A row is never
//! split, including its locations, argument evidence and target set.
use super::*;

#[derive(Default)]
pub(super) struct Rows(Vec<(&'static str, Vec<Value>)>);

impl Rows {
    pub fn add(&mut self, key: &'static str, items: impl IntoIterator<Item = Value>) {
        self.0.push((key, items.into_iter().collect()));
    }
}

fn cursor(a: &Analysis, q: &Query, next: usize) -> Result<String, String> {
    let s = &a.snapshot;
    let key = json!([
        1,
        env!("CARGO_PKG_VERSION"),
        s.root,
        s.fingerprint,
        s.selected,
        s.request.entry,
        s.request.project,
        s.request.all,
        s.request.target,
        s.request.no_gc,
        s.request.api,
        q.kind,
        q.file,
        q.offset,
        q.symbol,
        q.name,
        q.intent,
        q.level,
        q.max_bytes,
        next
    ]);
    Ok(format!(
        "{next}.{}",
        crate::fingerprint(key.to_string().as_bytes())?
    ))
}

fn files<'a>(v: &'a Value, result: &mut BTreeSet<&'a str>) {
    match v {
        Value::Object(fields) => {
            if let Some(file) = v["file"].as_str() {
                result.insert(file);
            }
            if let Some(paths) = v["files"].as_array() {
                result.extend(paths.iter().filter_map(Value::as_str));
            }
            for child in fields.values() {
                files(child, result);
            }
        }
        Value::Array(items) => {
            for child in items {
                files(child, result);
            }
        }
        _ => {}
    }
}

fn size(v: &Value) -> usize {
    // CLI prints compact serde_json and exactly one final LF.
    v.to_string().len() + 1
}

pub(super) fn finish(
    a: &Analysis,
    q: &Query,
    mut head: Value,
    rows: Rows,
) -> Result<Value, String> {
    head["inputs"].take();
    let total = if rows.0.is_empty() {
        usize::from(head["resolution"] == "resolved")
    } else {
        rows.0.iter().map(|(_, v)| v.len()).sum()
    };
    let start = if let Some(token) = &q.cursor {
        let invalid = "续页游标无效，或快照与查询选项已变更";
        let n = token
            .split_once('.')
            .and_then(|(n, _)| n.parse::<usize>().ok())
            .ok_or(invalid)?;
        if n == 0 || n >= total || *token != cursor(a, q, n)? {
            return Err(invalid.into());
        }
        n
    } else {
        0
    };
    let decorate = |mut out: Value, end: usize| -> Result<Value, String> {
        out["page"] = json!({"total":total,"returned":end-start,"truncated":end<total});
        if end < total {
            out["page"]["next_cursor"] = json!(cursor(a, q, end)?);
        }
        let mut paths = BTreeSet::new();
        if (q.offset.is_some() || q.file.is_some())
            && let Some(id) = file(a, q)
        {
            paths.insert(a.snapshot.files[id].path.as_str());
        }
        files(&out, &mut paths);
        let listed = inputs(a, |path| paths.contains(path));
        out["inputs"] = listed;
        Ok(out)
    };
    let Some(limit) = q.max_bytes else {
        for (name, items) in rows.0 {
            head[name] = Value::Array(items);
        }
        return decorate(head, total);
    };
    let render = |end: usize| -> Result<Value, String> {
        let mut out = head.clone();
        let mut base = 0;
        for (name, items) in &rows.0 {
            let lo = start.saturating_sub(base).min(items.len());
            let hi = end.saturating_sub(base).min(items.len());
            out[*name] = Value::Array(items[lo..hi].to_vec());
            base += items.len();
        }
        decorate(out, end)
    };
    // Cap the probe by the row bytes alone. Small pages of a large index
    // should not clone and serialize the entire remaining symbol table.
    let mut hi = total;
    let mut bytes = 0;
    for (i, item) in rows
        .0
        .iter()
        .flat_map(|(_, items)| items)
        .enumerate()
        .skip(start)
    {
        bytes += item.to_string().len();
        if bytes > limit {
            hi = i + 1;
            break;
        }
    }
    // The final page drops next_cursor and may be smaller than a prefix.
    // All non-final prefixes grow monotonically, including their input sets.
    let probe = render(hi)?;
    let mut required = size(&probe);
    if required <= limit {
        return Ok(probe);
    }
    drop(probe);
    let mut lo = start;
    while hi - lo > 1 {
        let end = lo + (hi - lo) / 2;
        let bytes = size(&render(end)?);
        if bytes <= limit {
            lo = end;
        } else {
            hi = end;
            required = required.min(bytes);
        }
    }
    if lo == start {
        return Err(format!(
            "--max-bytes 太小，本页至少需要 {required} 字节（含末尾 LF）"
        ));
    }
    render(lo)
}
