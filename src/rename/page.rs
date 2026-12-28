//! The exported ChangeSet is always whole. A budgeted page instead shows
//! individual edits, which cannot be mistaken for a ready-to-use ChangeSet.
use super::*;

fn cursor(q: &Query, plan: &Value, start: usize) -> Result<String, String> {
    let data = json!([
        "rename-page",
        1,
        plan,
        q.file,
        q.offset,
        q.symbol,
        q.max_bytes,
        q.allow_public,
        start
    ]);
    Ok(format!(
        "{start}.{}",
        lite::fingerprint(data.to_string().as_bytes())?
    ))
}

fn size(v: &Value) -> usize {
    v.to_string().len() + 1
}

pub(super) fn finish(q: &Query, mut out: Value) -> Result<Value, String> {
    if q.json_version == Some(2) {
        // Only the v2 adapter knows the final envelope size. It must handle
        // presentation options before dispatching a write.
        if q.apply && (q.cursor.is_some() || q.max_bytes.is_some()) {
            return Err("应用改名需要完整计划，不能使用分页参数".into());
        }
        return Ok(out);
    }
    let total: usize = out["changeset"]["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| f["edits"].as_array().map_or(0, Vec::len))
        .sum();
    out["page"] = json!({"total":total,"returned":total,"truncated":false});
    let invalid = "改名预览游标无效或已过期";
    let Some(limit) = q.max_bytes else {
        if q.cursor.is_some() {
            return Err(invalid.into());
        }
        return Ok(out);
    };
    let mut required = size(&out);
    if q.cursor.is_none() && required <= limit {
        return Ok(out);
    }
    let small = |n| format!("--max-bytes 太小，本页至少需要 {n} 字节（含末尾 LF）");
    if total == 0 || out["plan_id"].is_null() {
        return Err(small(required));
    }
    let start = if let Some(token) = &q.cursor {
        let n = token
            .split_once('.')
            .and_then(|(p, _)| p.parse::<usize>().ok())
            .ok_or(invalid)?;
        if n == 0 || n >= total || *token != cursor(q, &out["plan_id"], n)? {
            return Err(invalid.into());
        }
        required = usize::MAX;
        n
    } else {
        0
    };
    let mut rows = Vec::with_capacity(total);
    let mut changes = out.as_object_mut().unwrap().remove("changeset").unwrap();
    for f in changes["files"].as_array_mut().unwrap() {
        let path = f["file"].clone();
        for mut edit in f["edits"].as_array_mut().unwrap().drain(..) {
            edit["file"] = path.clone();
            rows.push(edit);
        }
    }
    let render = |end: usize| -> Result<Value, String> {
        let mut page = out.clone();
        page["edits"] = Value::Array(rows[start..end].to_vec());
        page["page"] = json!({"total":total,"returned":end-start,"truncated":end<total});
        if end < total {
            page["page"]["next_cursor"] = json!(cursor(q, &out["plan_id"], end)?);
        }
        Ok(page)
    };
    // The final page drops the cursor, so try it before searching prefixes.
    let last = render(total)?;
    required = required.min(size(&last));
    if required <= limit {
        return Ok(last);
    }
    let (mut lo, mut hi) = (start, total);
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
        return Err(small(required));
    }
    render(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_readable_and_bound_to_the_full_plan() {
        let edits = (0..40)
            .map(|n| json!({"start":n,"end":n+1,"replacement":"value"}))
            .collect::<Vec<_>>();
        let mut out = json!({"plan_id":"plan","changeset":{
            "files":[{"file":"测试.lite","edits":edits}]
        }});
        let mut q = Query {
            max_bytes: Some(600),
            ..Default::default()
        };
        let mut seen = 0;
        loop {
            let page = finish(&q, out.clone()).unwrap();
            assert!(size(&page) <= 600);
            assert_eq!(page["plan_id"], "plan");
            assert!(page["changeset"].is_null());
            for edit in page["edits"].as_array().unwrap() {
                assert_eq!(edit["start"], seen);
                seen += 1;
            }
            let Some(next) = page["page"]["next_cursor"].as_str() else {
                break;
            };
            q.cursor = Some(next.to_owned());
        }
        assert_eq!(seen, 40);
        out["plan_id"] = json!("other");
        assert!(finish(&q, out).is_err());
    }
}
