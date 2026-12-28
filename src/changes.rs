//! ChangeSet v1 is data for analysis. Only compiler-generated, semantically
//! verified overlays reach the write side of this module.
use crate::fix::transaction::{self, Input};
use lite::{
    analysis::Analysis,
    workspace::{self, Overlay, Snapshot},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn array<'a>(object: &'a Value, key: &str) -> Result<&'a [Value], String> {
    object[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("ChangeSet 需要数组 {key}"))
}

fn string<'a>(object: &'a Value, key: &str) -> Result<&'a str, String> {
    object[key]
        .as_str()
        .ok_or_else(|| format!("ChangeSet 需要字符串 {key}"))
}

fn offset(object: &Value, key: &str) -> Result<usize, String> {
    object[key]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| format!("无效字节位置 {key}"))
}

fn editable<'a>(base: &'a Snapshot, name: &str) -> Result<&'a workspace::Input, String> {
    base.file(name)
        .map(|id| &base.files[id])
        .filter(|f| {
            !f.embedded
                && !f.invalid
                && name.ends_with(".lite")
                && transaction::valid_relative(name)
                && (base.request.project || !name.contains('/'))
        })
        .ok_or_else(|| format!("不是当前快照内可编辑的 UTF-8 用户源码 {name}"))
}

pub fn overlay(a: &Analysis, patch: &Value) -> Result<Overlay, String> {
    apply_to(&a.snapshot, patch)
}

// Validate the whole batch before returning any candidate. Collect repeated
// file records together so they can't bypass overlap or group checks.
pub(crate) fn apply_to(base: &Snapshot, patch: &Value) -> Result<Overlay, String> {
    if patch["version"] != 1 || string(patch, "base_snapshot")? != base.fingerprint {
        return Err("ChangeSet 版本不支持或基准快照已过期".into());
    }
    let mut files = BTreeMap::new();
    for record in array(patch, "files")? {
        let name = string(record, "file")?;
        let source = editable(base, name)?;
        if string(record, "original_fingerprint")? != source.fingerprint {
            return Err(format!("原文指纹已过期 {name}"));
        }
        let edits = array(record, "edits")?;
        if edits.is_empty() {
            return Err(format!("缺少文件编辑 {name}"));
        }
        let (_, list) = files.entry(name).or_insert((&source.text, Vec::new()));
        for edit in edits {
            let group = string(edit, "group")?;
            let start = offset(edit, "start")?;
            let end = offset(edit, "end")?;
            let replacement = string(edit, "replacement")?;
            if group.trim().is_empty() || source.text.get(start..end).is_none() {
                return Err(format!(
                    "无效编辑组或 UTF-8 字节区间 {name} [{start},{end})"
                ));
            }
            list.push((start, end, replacement, group));
        }
    }
    let mut result = Overlay::new();
    for (name, (text, mut edits)) in files {
        edits.sort_unstable();
        edits.dedup_by_key(|e| (e.0, e.1, e.2));
        for pair in edits.windows(2) {
            let (start, end, _, left) = pair[0];
            let (next, _, _, right) = pair[1];
            if start == next || end > next {
                return Err(format!(
                    "{name} 编辑组 {left} 与 {right} 在字节 {next} 冲突"
                ));
            }
        }
        let mut patched = text.clone();
        for (start, end, replacement, _) in edits.into_iter().rev() {
            patched.replace_range(start..end, replacement);
        }
        result.insert(name.to_owned(), patched.into_bytes());
    }
    Ok(result)
}

pub fn commit(a: &Analysis, overlay: &Overlay) -> Result<(), String> {
    commit_reporting(a, overlay, &mut Value::Null)
}

pub(crate) fn commit_reporting(
    a: &Analysis,
    overlay: &Overlay,
    files: &mut Value,
) -> Result<(), String> {
    if a.truncated || a.index.truncated {
        return Err("分析已截断，拒绝写入".into());
    }
    commit_with(&a.snapshot, overlay, &mut |_| Ok(()), files)
}

fn commit_with(
    base: &Snapshot,
    overlay: &Overlay,
    hook: &mut transaction::Hook,
    files: &mut Value,
) -> Result<(), String> {
    if base.truncated || (base.request.project && !base.selected.iter().eq(base.targets.keys())) {
        return Err("写入需要完整项目快照".into());
    }
    for (name, bytes) in overlay {
        editable(base, name)?;
        std::str::from_utf8(bytes).map_err(|_| format!("无效的 UTF-8 替换 {name}"))?;
    }
    let mut dirs = BTreeSet::from([base.root.clone()]);
    for source in base.files.iter().filter(|f| !f.embedded) {
        editable(base, &source.path)?;
        let mut path = base.root.clone();
        let Some((parent, _)) = source.path.rsplit_once('/') else {
            continue;
        };
        for segment in parent.split('/') {
            path.push(segment);
            dirs.insert(path.clone());
        }
    }
    let _guards = dirs
        .iter()
        .map(|path| {
            transaction::pin_directory(path).map_err(|e| format!("{}，{e}", path.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut inputs = vec![];
    let mut capture =
        |name: &str, original: &[u8], updated: Option<&Vec<u8>>| -> Result<(), String> {
            let mut input =
                Input::capture_relative(&base.root, name).map_err(|e| format!("{name}，{e}"))?;
            if original != input.original {
                return Err(format!("检查后输入已变更 {name}"));
            }
            input.updated = updated
                .filter(|bytes| bytes.as_slice() != original)
                .cloned();
            inputs.push(input);
            Ok(())
        };
    for source in base.files.iter().filter(|f| !f.embedded) {
        capture(&source.path, &source.bytes, overlay.get(&source.path))?;
    }
    if let Some(bytes) = &base.manifest {
        let name = Path::new(&base.request.entry)
            .file_name()
            .and_then(|p| p.to_str())
            .ok_or("清单名无效")?;
        capture(name, bytes, None)?;
    }

    // All original identities are part of the workspace digest. On the
    // final pass transaction holds verified read handles for every file.
    // Substitute only the intentional changes back to their original bytes
    // so a new directory member or a changed identity cannot be masked.
    let mut originals = Overlay::new();
    let result = transaction::commit_checked(&mut inputs, hook, |after| {
        if after {
            for source in &base.files {
                if overlay.contains_key(&source.path) {
                    originals.insert(source.path.clone(), source.bytes.clone());
                }
            }
        }
        let disk = workspace::snapshot(&base.request, &originals)?;
        if disk.root != base.root || disk.fingerprint != base.fingerprint {
            let changed = disk
                .files
                .iter()
                .find(|f| base.file(&f.path).is_none())
                .or_else(|| base.files.iter().find(|f| disk.file(&f.path).is_none()));
            return Err(format!(
                "项目成员或输入身份已变更 {}",
                changed.map_or(&base.request.entry, |f| &f.path)
            ));
        }
        Ok(())
    });
    let statuses = inputs
        .iter()
        .filter(|i| base.file(i.name()).is_some())
        .map(|i| {
            let backup = i
                .backup
                .as_ref()
                .and_then(|p| p.strip_prefix(&base.root).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"));
            serde_json::json!({"file":i.name(),"status":i.status,"error":i.error,"backup":backup})
        });
    *files = Value::Array(statuses.collect());
    result
}

#[cfg(test)]
mod tests;
