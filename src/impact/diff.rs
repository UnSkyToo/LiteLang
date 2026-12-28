//! Match source facts by relative path and mapped byte range. Only the
//! comparison copy is translated. Both sides retain their own coordinates.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Edits(BTreeMap<String, Vec<(usize, usize, usize)>>);

impl Edits {
    // Called only after changes::overlay has validated and applied the edits.
    pub(super) fn new(patch: &Value) -> Self {
        let mut map = Self::default();
        for f in patch["files"].as_array().into_iter().flatten() {
            let Some(file) = f["file"].as_str() else {
                continue;
            };
            let ranges = map.0.entry(file.into()).or_default();
            for e in f["edits"].as_array().into_iter().flatten() {
                if let (Some(start), Some(end), Some(text)) = (
                    e["start"].as_u64(),
                    e["end"].as_u64(),
                    e["replacement"].as_str(),
                ) {
                    ranges.push((start as usize, end as usize, text.len()));
                }
            }
            ranges.sort_unstable();
            ranges.dedup();
        }
        map
    }

    fn translate(&self, file: &str, start: usize, end: usize) -> Option<(usize, usize)> {
        let mut left = start;
        let mut right = end;
        for &(lo, hi, length) in self.0.get(file).into_iter().flatten() {
            if hi <= start {
                left = left - (hi - lo) + length;
                right = right - (hi - lo) + length;
            } else if lo >= end {
                break;
            } else if lo >= start && hi <= end {
                right = right - (hi - lo) + length;
            } else {
                // A replaced subtree gives no evidence of a corresponding
                // child in the new tree. Report removal and addition.
                return None;
            }
        }
        Some((left, right))
    }

    fn remap(&self, value: &mut Value) -> bool {
        match value {
            Value::Object(fields) => {
                if let (Some(path), Some(lo), Some(hi)) = (
                    fields.get("file").and_then(Value::as_str),
                    fields.get("start").and_then(Value::as_u64),
                    fields.get("end").and_then(Value::as_u64),
                ) {
                    let Some((start, end)) = self.translate(path, lo as usize, hi as usize) else {
                        return false;
                    };
                    fields.insert("start".into(), json!(start));
                    fields.insert("end".into(), json!(end));
                }
                fields.values_mut().all(|x| self.remap(x))
            }
            Value::Array(items) => items.iter_mut().all(|x| self.remap(x)),
            _ => true,
        }
    }

    pub(super) fn compare(&self, before: Vec<Value>, after: Vec<Value>) -> Vec<Value> {
        let mut rows = vec![];
        let mut pending = BTreeMap::<_, Vec<_>>::new();
        for new in after {
            pending.entry(key(&new)).or_default().push(new);
        }
        for old in before {
            let mut mapped = old.clone();
            let exact = self.remap(&mut mapped);
            // Map the anchor separately: an unmatchable nested definition
            // may still represent a rebind at an unchanged reference.
            let mut site = old["site"].clone();
            if self.remap(&mut site) {
                mapped["site"] = site;
                if let Some(group) = pending.get_mut(&key(&mapped))
                    && !group.is_empty()
                {
                    if exact && let Some(i) = group.iter().position(|n| n == &mapped) {
                        group.remove(i);
                        continue;
                    }
                    rows.push(json!({"before":old,"after":group.remove(0)}));
                    continue;
                }
            }
            rows.push(json!({"before":old,"after":null}));
        }
        for new in pending.into_values().flatten() {
            rows.push(json!({"before":null,"after":new}));
        }
        rows.sort_by_cached_key(|r| {
            key(if r["after"].is_null() {
                &r["before"]
            } else {
                &r["after"]
            })
        });
        rows
    }

    pub(super) fn diagnostics(&self, before: &Value, after: &Value) -> Value {
        let normalize = |d: &Value| {
            let mut row = d.clone();
            let fields = row.as_object_mut().unwrap();
            fields.remove("id");
            fields.remove("diagnostic_ref");
            row
        };
        let mut added = BTreeSet::new();
        let mut pending = BTreeMap::<_, Vec<usize>>::new();
        for (i, d) in after.as_array().into_iter().flatten().enumerate() {
            pending.entry(normalize(d).to_string()).or_default().push(i);
            added.insert(i);
        }
        let mut removed = vec![];
        for d in before.as_array().into_iter().flatten() {
            let mut row = normalize(d);
            if self.remap(&mut row)
                && let Some(i) = pending.get_mut(&row.to_string()).and_then(Vec::pop)
            {
                added.remove(&i);
            } else {
                removed.push(d);
            }
        }
        json!({"added":added.into_iter().map(|i|&after[i]).collect::<Vec<_>>(),"removed":removed})
    }
}

fn key(item: &Value) -> (String, String, u64, u64, String, String) {
    let site = &item["site"];
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    (
        text(&item["module"]),
        text(&site["file"]),
        site["start"].as_u64().unwrap_or_default(),
        site["end"].as_u64().unwrap_or_default(),
        text(&item["target"]),
        match item.get("order").and_then(Value::as_u64) {
            Some(index) => format!("{}-{index:020}", text(&item["kind"])),
            None => text(&item["instance"]),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_adjacent_edits_preserve_unedited_identity() {
        let edits = Edits::new(&json!({"files":[{"file":"a","edits":[
            {"start":5,"end":5,"replacement":"🦀"},
            {"start":5,"end":5,"replacement":"🦀"},
            {"start":0,"end":2,"replacement":"x"},
            {"start":8,"end":8,"replacement":"!"}
        ]}]}));
        assert_eq!(edits.translate("a", 5, 8), Some((8, 11)));
        assert_eq!(edits.translate("a", 1, 2), None);
        let row = |start, decl| json!({"site":{"file":"a","start":start,"end":start+3},"definition":{"file":"a","start":decl,"end":decl+1}});
        assert!(edits.compare(vec![row(5, 3)], vec![row(8, 2)]).is_empty());
        assert_eq!(edits.compare(vec![row(5, 3)], vec![row(8, 3)]).len(), 1);
    }

    #[test]
    fn diagnostic_ids_and_offsets_are_local_to_a_snapshot() {
        let edits = Edits::new(
            &json!({"files":[{"file":"f","edits":[{"start":3,"end":3,"replacement":"ab"}]}]}),
        );
        let d = |id, start| json!({"id":id,"code":"E0103","primary":{"file":"f","start":start,"end":start+1}});
        assert_eq!(
            edits.diagnostics(&json!([d(1, 4), d(2, 10)]), &json!([d(1, 1), d(2, 6)])),
            json!({"removed":[d(2,10)],"added":[d(1,1)]})
        );
    }
}
