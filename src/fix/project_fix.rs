//! A target selects diagnostics. A write covers the union of manifest targets.
use super::{Plan, classify, describe};
use crate::changes;
use lite::{
    analysis::{self, Analysis},
    diag::Diagnostic,
    report,
    workspace::{self, Overlay, Snapshot},
};
use serde_json::{Value, json};

fn report_for(a: &Analysis) -> Value {
    if a.ok() && a.checked.len() == 1 {
        return report::project_status(a.checked.values().next().unwrap());
    }
    let mut errors = a.diagnostics.clone();
    classify(&mut errors);
    let mut output = report::project_errors(&a.sources(), &mut errors);
    output["ok"] = json!(a.ok());
    output
}

fn select(base: &Snapshot, diagnostics: &[Diagnostic]) -> Result<Plan, String> {
    let editable = base
        .files
        .iter()
        .map(|f| (!f.embedded && !f.invalid).then_some(f.text.as_str()))
        .collect::<Vec<_>>();
    let mut plan = Plan::default();
    plan.select(diagnostics, &editable)?;
    Ok(plan)
}

fn coverage(a: &Analysis) -> Result<(), String> {
    if a.truncated || a.snapshot.truncated || a.index.truncated {
        return Err("诊断已截断，无法复核所有目标".into());
    }
    if a.snapshot.files.iter().any(|f| f.invalid)
        || a.diagnostics
            .iter()
            .any(|d| matches!(d.code, "E0000" | "E0601" | "E0603"))
    {
        return Err("源码编码或模块依赖不完整，拒绝自动修复".into());
    }
    for target in &a.snapshot.selected {
        // An independent, fully reported source error can remain. A missing
        // check or an unexplained partial target can never authorize a write.
        if !a.target_diagnostics.get(target).is_some_and(|errors| {
            if errors.is_empty() {
                a.checked.contains_key(target) && !a.partial.contains_key(target)
            } else {
                a.partial.contains_key(target) && !a.checked.contains_key(target)
            }
        }) {
            return Err(format!("无法核对目标 {target} 的完整检查结果"));
        }
    }
    Ok(())
}

fn graph(before: &Snapshot, after: &Snapshot, edits: &Overlay) -> Result<(), String> {
    let same = before.root == after.root
        && before.manifest == after.manifest
        && before.selected == after.selected
        && before.targets == after.targets
        && before.files.len() == after.files.len()
        && before.files.iter().zip(&after.files).all(|(old, new)| {
            old.path == new.path
                && old.module == new.module
                && old.embedded == new.embedded
                && old.targets == new.targets
                && edits.get(&old.path).unwrap_or(&old.bytes) == &new.bytes
                && old
                    .tree
                    .imports
                    .iter()
                    .map(|i| (&i.text, old.tree.aliases.get(&i.span).map(|n| &n.text)))
                    .eq(new
                        .tree
                        .imports
                        .iter()
                        .map(|i| (&i.text, new.tree.aliases.get(&i.span).map(|n| &n.text))))
        });
    if !same {
        return Err("复查期间清单、源码或模块图发生变化".into());
    }
    Ok(())
}

fn check_subset(one: &Snapshot, all: &Snapshot) -> Result<(), String> {
    if one.root != all.root
        || one.manifest != all.manifest
        || one.targets != all.targets
        || !one.files.iter().map(|f| (&f.path, &f.bytes)).eq(all
            .files
            .iter()
            .filter(|f| f.targets.iter().any(|t| one.selected.contains(t)))
            .map(|f| (&f.path, &f.bytes)))
    {
        return Err(format!(
            "目标 {} 与完整项目快照不一致",
            one.selected.join(",")
        ));
    }
    Ok(())
}

// A target and the full union need not have the same file or diagnostic
// indices. Reconstruct the proof in this coordinate system and require
// byte-for-byte agreement with the selected plan. Never add a fix from a
// file outside the initiating selection.
fn recheck(a: &Analysis, edits: &Overlay, output: &mut Value) -> Result<Analysis, String> {
    coverage(a)?;
    let s = &a.snapshot;
    let mut errors = a.diagnostics.clone();
    for d in &mut errors {
        if !s
            .files
            .get(d.primary.file)
            .is_some_and(|f| edits.contains_key(&f.path))
        {
            d.fixes.clear();
        }
    }
    let plan = select(s, &errors)?;
    for (id, f) in s.files.iter().enumerate() {
        if plan.patch(id, &f.text).as_ref() != edits.get(&f.path) {
            return Err(format!("不同目标的自动修复依据不一致 {}", f.path));
        }
    }
    let after = analysis::analyze(&s.request, edits)?;
    output["validation"] = report_for(&after);
    output["validation"]["targets"] = json!(s.selected);
    coverage(&after)?;
    graph(s, &after.snapshot, edits)?;
    plan.verify(&errors, &after.diagnostics)?;
    Ok(after)
}

fn apply(a: &Analysis, edits: &Overlay, output: &mut Value) -> Result<(), String> {
    let s = &a.snapshot;
    let candidate = recheck(a, edits, output)?;
    let current = report_for(&candidate);
    drop(candidate);
    let expanded;
    let all = if s.selected.len() == s.targets.len() {
        a
    } else {
        let request = workspace::Request {
            target: None,
            all: true,
            ..s.request.clone()
        };
        expanded = analysis::analyze(&request, &Overlay::new())?;
        check_subset(s, &expanded.snapshot)?;
        recheck(&expanded, edits, output)?;
        &expanded
    };
    // A union diagnostic can be deduplicated across targets. Check each
    // target independently too, so a new failure cannot hide behind another
    // target's identical pre-existing diagnostic.
    if all.snapshot.selected.len() > 1 {
        for target in &all.snapshot.selected {
            if s.selected.as_slice() == std::slice::from_ref(target) {
                continue;
            }
            let request = workspace::Request {
                target: Some(target.clone()),
                all: false,
                ..s.request.clone()
            };
            let one = analysis::analyze(&request, &Overlay::new())?;
            check_subset(&one.snapshot, &all.snapshot)?;
            let subset = edits
                .iter()
                .filter(|(path, _)| one.snapshot.file(path).is_some())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Overlay>();
            recheck(&one, &subset, output)?;
        }
    }
    // Confirm the selection's original identities again after expanding
    // coverage. The shared writer independently checks the whole union.
    if s.selected.len() != s.targets.len()
        && workspace::snapshot(&s.request, &Overlay::new())?.fingerprint != s.fingerprint
    {
        return Err("复查期间所选目标的输入已过期".into());
    }
    let result = changes::commit_reporting(all, edits, &mut output["files"]);
    output["validated_targets"] = json!(all.snapshot.selected);
    output["validation"] = current;
    result
}

pub fn project(a: &Analysis, apply_edits: bool) -> Result<(u8, Value), String> {
    let s = &a.snapshot;
    let plan = select(s, &a.diagnostics)?;
    let patch = plan.changeset(
        &s.fingerprint,
        s.files
            .iter()
            .enumerate()
            .map(|(id, f)| (id, f.path.clone(), f.fingerprint.clone())),
    );
    let edits = changes::overlay(a, &patch)?;
    let before = report_for(a);
    let (groups, skipped) = describe(&before);
    let mut output = json!({});
    let failure = if apply_edits && !edits.is_empty() {
        apply(a, &edits, &mut output).err()
    } else {
        None
    };
    // Cleanup can fail after committing every source. Report the effective
    // diagnostics and the actual write status, even when the tool exits 2.
    let applied = output["files"]
        .as_array()
        .is_some_and(|files| files.iter().any(|f| f["status"] == "applied"));
    let mut status = if applied {
        output["original"] = before;
        output
            .as_object_mut()
            .unwrap()
            .remove("validation")
            .unwrap()
    } else {
        before
    };
    output
        .as_object_mut()
        .unwrap()
        .append(status.as_object_mut().unwrap());
    if let Some(message) = &failure {
        output["ok"] = json!(false);
        output["diagnostics"].as_array_mut().unwrap().push(json!({
            "code":"E9002","phase":"toolchain","severity":"error","message":message,
            "primary":null,"related":[],"suggestions":[],"fixes":[]
        }));
    }
    output["snapshot"] = json!(s.fingerprint);
    output["targets"] = json!(s.selected);
    output["mode"] = json!(if apply_edits { "apply" } else { "preview" });
    output["applied"] = json!(applied);
    output["changeset"] = patch;
    output["groups"] = Value::Array(groups);
    output["skipped"] = Value::Array(skipped);
    output["conflicts"] = json!(plan.conflicts);
    let inputs = s.files.iter().map(|f| {
        json!({"file":f.path,"embedded":f.embedded,"bytes":f.bytes.len(),
               "fingerprint":f.fingerprint,"targets":f.targets})
    });
    output["inputs"] = Value::Array(inputs.collect());
    if output["files"].is_null() {
        let files = s.files.iter().filter(|f| !f.embedded).map(|f| {
            let error = failure.as_ref().filter(|_| edits.contains_key(&f.path));
            let status = if error.is_some() {
                "failed"
            } else {
                "unchanged"
            };
            json!({"file":f.path,"status":status,"error":error,"backup":null})
        });
        output["files"] = Value::Array(files.collect());
    }
    let code = if failure.is_some() {
        2
    } else {
        u8::from(output["ok"] != true)
    };
    Ok((code, output))
}
