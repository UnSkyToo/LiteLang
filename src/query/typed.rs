//! Semantic queries project one target at a time. In particular a successful
//! target's completion of a deferred name in Index cannot repair another one.
use super::*;
use crate::{diag::Diagnostic, facts::Facts};
use context::mode;
use selection::Selection;

mod calls;
mod ownership;
mod selection;
#[cfg(test)]
mod tests;
mod types;

// CLI fix classification may annotate edits on the merged copy. Match the
// identity used for deduplication by Analysis, not the presentation fields.
fn same_error(a: &Diagnostic, b: &Diagnostic) -> bool {
    a.code == b.code && a.primary == b.primary && a.message == b.message && a.related == b.related
}

struct View<'a> {
    a: &'a Analysis,
    tree: &'a syntax::Evidence<'a>,
    selected: &'a Selection<'a>,
    target: &'a str,
    program: &'a Program,
    facts: &'a Facts,
    errors: &'a [Diagnostic],
    problem: Option<&'a Diagnostic>,
}

impl View<'_> {
    fn loc(&self, s: Span) -> Value {
        self.a.snapshot.location(s)
    }

    fn definition(&self, s: Span) -> Option<Span> {
        if self.a.index.symbol_at(s).is_some() {
            return Some(s);
        }
        if let Some(sites) = self.facts.contracts.get(&s) {
            return match sites.as_slice() {
                [one] => Some(*one),
                _ => None,
            };
        }
        if let Some(&site) = self.facts.resolved.get(&s) {
            return Some(site);
        }
        let u = self
            .a
            .index
            .uses
            .iter()
            .find(|u| u.span == s && !u.typed && u.state == "resolved")?;
        let definition = self.a.index.symbols[u.definition?].span;
        self.a.snapshot.files[definition.file]
            .targets
            .iter()
            .any(|t| t == self.target)
            .then_some(definition)
    }

    fn builtin(&self, s: Span) -> Option<&str> {
        self.facts.builtins.get(&s).map(String::as_str).or_else(|| {
            self.a
                .index
                .uses
                .iter()
                .find(|u| u.span == s && !u.typed && u.state == "resolved")
                .and_then(|u| u.builtin.as_deref())
        })
    }

    fn function(&self, s: Span) -> Option<&Function> {
        self.program
            .functions
            .iter()
            .chain(self.program.types.iter().flat_map(|t| &t.methods))
            .chain(self.program.interfaces.iter().flat_map(|t| &t.methods))
            .chain(self.facts.lambdas.values())
            .find(|f| f.name.span == s)
    }

    fn linked(&self, problem: &Diagnostic) -> bool {
        let s = self.selected;
        let p = problem.primary;
        contains(s.value(), p)
            || contains(p, s.site)
            || s.call.is_some_and(|(_, c)| contains(c.span, p))
            || problem.related.iter().any(|(r, _)| *r == s.site)
    }

    fn project(&self, q: &Query, reports: &Value) -> Value {
        let why = q.why || q.kind != "type";
        let mut result = json!({"target":self.target});
        let mut evidence = vec![];
        if let Some(d) = self.problem {
            let index = self
                .a
                .diagnostics
                .iter()
                .position(|other| same_error(other, d));
            if let Some(i) = index {
                let report = &reports[i];
                result["diagnostic"] = json!({"code":d.code,"reason":report["reason"],
                    "diagnostic_ref":report["diagnostic_ref"],"primary":self.loc(d.primary)});
            } else {
                result["diagnostic"] = json!({"code":d.code,"primary":self.loc(d.primary)});
            }
        }
        if let Some((key, c)) = self.selected.call {
            self.call(key, c, &mut result, &mut evidence, why);
        }
        self.types(&mut result, &mut evidence, why);
        self.captures(&mut result);
        if q.kind == "ownership" || self.problem.is_some_and(|d| d.code.starts_with("E02")) {
            self.ownership(&mut result, &mut evidence);
        }
        if why {
            if let Some(d) = self.problem {
                if matches!(d.code, "E1501" | "E1502") {
                    evidence.push(
                        json!({"rule":"unsatisfied_requirement","site":self.loc(d.primary),
                        "required":d.expected_type,"actual":d.actual_type}),
                    );
                }
                for (site, reason) in &d.related {
                    if !matches!(
                        reason.as_str(),
                        "moved_here" | "loop_back_edge" | "first_inference"
                    ) {
                        let mut step = json!({"rule":reason,"site":self.loc(*site)});
                        if matches!(d.code, "E1501" | "E1502") {
                            step["source"] = json!(self.a.snapshot.text(*site));
                        }
                        evidence.push(step);
                    }
                }
                if matches!(q.kind.as_str(), "explain" | "context") {
                    result["message"] = json!(d.message);
                    if let Ok(rule) = crate::report::explain(d.code) {
                        result["rule"] = rule["rule"].clone();
                        result["cost"] = rule["cost"].clone();
                    }
                    result["suggestions"] = Value::Array(
                        d.suggestions
                            .iter()
                            .map(|(action, effect)| json!({"action":action,"effect":effect}))
                            .collect(),
                    );
                    result["fixes"] = Value::Array(d.fixes.iter().map(|fix|
                        json!({"title":fix.title,"applicability":fix.applicability,"effects":fix.effects})
                    ).collect());
                    if d.fixes.is_empty() {
                        result["applicability"] = json!("requires_context");
                    }
                    result["behavior_verified"] = json!(false);
                    if q.kind == "context" {
                        self.fix_context(&mut result, d);
                    }
                }
            }
            result["evidence"] = Value::Array(evidence);
        }
        result
    }

    fn fix_context(&self, out: &mut Value, d: &Diagnostic) {
        let mut sites = BTreeSet::from([d.primary]);
        sites.extend(d.related.iter().map(|(s, _)| *s));
        if let Some((key, c)) = self.selected.call {
            sites.insert(c.span);
            if let Some(def) = self.definition(key)
                && let Some(id) = self.a.index.symbol_at(def)
            {
                out["contract"] = context::contract(self.a, id);
                out["callers"] = Value::Array(references(self.a,Some(id),None).into_iter()
                    .filter(|u|u.role=="call" && self.a.snapshot.files[u.span.file].targets.iter().any(|t|t==self.target)
                        && (self.definition(u.span)==Some(def) || self.facts.contracts.get(&u.span).is_some_and(|ss|ss.contains(&def))))
                    .map(|u|json!({"site":self.loc(u.span),"caller":u.owner.map(|id|&self.a.index.symbols[id].qualified)}))
                    .collect());
            }
        }
        out["intent"] = json!("fix");
        out["snippets"] = Value::Array(
            sites
                .into_iter()
                .map(|s| json!({"site":self.loc(s),"text":self.a.snapshot.text(s)}))
                .collect(),
        );
    }
}

/// Unpaged v2 result. The CLI owns the envelope, byte budget and cursor.
pub fn typed(a: &Analysis, q: &Query) -> Result<(u8, Value), String> {
    let by_ref = match q.kind.as_str() {
        "type" | "ownership" => false,
        "explain" => true,
        "context" if q.intent.as_deref() == Some("fix") => true,
        _ => return Err("未知的语义查询".into()),
    };
    if q.apply
        || q.patch.is_some()
        || q.to.is_some()
        || q.plan_id.is_some()
        || q.allow_public
        || q.symbol.is_some()
        || q.name.is_some()
        || (q.why && q.kind != "type")
        || (q.kind != "context" && (q.level.is_some() || q.intent.is_some()))
        || q.json_version.is_some_and(|n| n != 2)
    {
        return Err("语义查询只接受只读的 v2 位置参数".into());
    }
    if by_ref != q.diagnostic.is_some()
        || (by_ref && q.file.is_some())
        || [q.offset.is_some(), q.span.is_some(), by_ref]
            .into_iter()
            .filter(|b| *b)
            .count()
            != 1
    {
        return Err("请使用本命令对应的 --offset、--span 或 --diagnostic 定位，三者互斥".into());
    }
    let reports = if a.diagnostics.is_empty() {
        json!([])
    } else {
        crate::report::diagnostics_v2(a)
    };
    let problem = if let Some(reference) = &q.diagnostic {
        let i = reports
            .as_array()
            .and_then(|ds| {
                ds.iter()
                    .position(|d| d["diagnostic_ref"].as_str() == Some(reference))
            })
            .ok_or("诊断引用无效或已过期，请重新检查当前快照 (stale diagnostic_ref)")?;
        Some(a.diagnostics.get(i).ok_or("诊断引用与当前分析不一致")?)
    } else {
        None
    };
    let id = problem
        .map(|d| d.primary.file)
        .or_else(|| file(a, q))
        .ok_or("项目位置查询需要指定所选目标输入中的 --file")?;
    let input = a.snapshot.files.get(id).ok_or("查询位置不属于当前快照")?;
    let mut exact = problem.map(|d| d.primary);
    if let Some((start, end)) = q.span {
        if start >= end || input.text.get(start..end).is_none() {
            return Err("--span 必须是非空且不切开 UTF-8 字符的有效字节区间".into());
        }
        exact = Some(Span::at(id, start, end));
    }
    if q.offset
        .is_some_and(|n| n > input.bytes.len() || !input.invalid && !input.text.is_char_boundary(n))
    {
        return Err("--offset 越界或切开了 UTF-8 字符".into());
    }
    let tree = syntax::Evidence::collect(a, BTreeSet::from([id]));
    let Some(selected) = selection::locate(a, &tree, id, q.offset, exact, by_ref) else {
        return Ok((
            1,
            json!({"resolution":"missing","selected":null,"reason":if q.span.is_some(){"no_exact_expression"}else{"no_token"}}),
        ));
    };
    let mut rows = BTreeMap::new();
    let mut failed = !a.ok();
    for target in &input.targets {
        let errors = a
            .target_diagnostics
            .get(target)
            .map_or(&[][..], Vec::as_slice);
        if let Some(d) = problem
            && !errors.iter().any(|other| same_error(other, d))
        {
            continue;
        }
        let Some((program, facts)) = a.evidence(target) else {
            failed = true;
            rows.insert(target,json!({"target":target,"actual":{"status":"unchecked","reason":"target_unavailable"}}));
            continue;
        };
        let mut view = View {
            a,
            tree: &tree,
            selected: &selected,
            target,
            program,
            facts,
            errors,
            problem,
        };
        if problem.is_none() {
            view.problem = errors.iter().filter(|d| view.linked(d)).min_by_key(|d| {
                (
                    d.primary != selected.value(),
                    !contains(selected.value(), d.primary),
                    d.primary,
                )
            });
        }
        let row = view.project(q, &reports);
        failed |= row["actual"]["status"] != "known"
            || row["call"]["valid"] == false
            || (q.kind == "ownership" && row["ownership"]["status"] != "known");
        rows.insert(target, row);
    }
    if rows.is_empty() {
        return Err("诊断不属于所选目标".into());
    }
    let mut out = if rows.len() == 1 {
        rows.into_values().next().unwrap()
    } else {
        json!({"by_target":rows})
    };
    out["selected"] = selected.selected(a);
    out["resolution"] = json!("resolved");
    Ok((u8::from(failed), out))
}
