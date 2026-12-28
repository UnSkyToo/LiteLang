//! All positions in a plan refer to the original bytes. Diagnostic indices
//! are one-based, as in report::project_errors.
use lite::{
    ast::{FileId, Span},
    diag::{Diagnostic, Fix},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Plan {
    pub selected: BTreeSet<usize>,
    pub conflicts: Vec<(usize, usize)>,
    edits: Vec<(Span, String, usize)>,
}

fn permitted(d: &Diagnostic, fix: &Fix, text: &str) -> bool {
    if fix.edits.iter().any(|(at, _)| {
        at.file != d.primary.file || at.start != at.end || !text.is_char_boundary(at.start)
    }) {
        return false;
    }
    match (d.code, fix.effects.as_slice(), fix.edits.as_slice()) {
        ("E0005", [effect], [edit]) if effect == "insert_delimiter" => {
            matches!(edit.1.as_str(), ";" | ")")
                && d.recovery == Some("insert_missing_token")
                && d.expected == [edit.1.as_str()]
                && d.inserted.as_ref() == Some(edit)
                && edit.0.start <= d.primary.start
        }
        ("E1102", [effect], [a, b]) if effect == "preserve_propagation" => {
            // The checker proves the old call/throws contract. Check that
            // this group only wraps the original receiver through its '?'.
            let (left, right) = if a.0.start < b.0.start {
                (a, b)
            } else {
                (b, a)
            };
            left.1 == "("
                && right.1 == ")"
                && d.expected_type.is_some()
                && d.expected_type == d.actual_type
                && d.related
                    .iter()
                    .any(|(_, reason)| reason == "callee_declaration")
                && d.primary.start == left.0.start
                && right.0.start < d.primary.end
                && left.0.start < right.0.start
                && text[left.0.start..right.0.start].ends_with(")?")
                && text[right.0.start..].starts_with('.')
        }
        _ => false,
    }
}

fn overlaps(a: Span, b: Span) -> bool {
    a.file == b.file && (a.start == b.start || a.start < b.end && b.start < a.end)
}

impl Plan {
    pub fn changeset(
        &self,
        base: &str,
        files: impl Iterator<Item = (FileId, String, String)>,
    ) -> Value {
        let files = files
            .filter_map(|(id, file, fingerprint)| {
                let edits = self
                    .edits
                    .iter()
                    .filter(|e| e.0.file == id)
                    .map(|(site, replacement, group)| {
                        json!({
                            "start":site.start, "end":site.end, "replacement":replacement,
                            "group":format!("fix-{group}")
                        })
                    })
                    .collect::<Vec<_>>();
                (!edits.is_empty()).then(
                    || json!({"file":file, "original_fingerprint":fingerprint, "edits":edits}),
                )
            })
            .collect::<Vec<_>>();
        json!({"version":1, "base_snapshot":base, "files":files})
    }

    pub fn select(
        &mut self,
        diagnostics: &[Diagnostic],
        files: &[Option<&str>],
    ) -> Result<(), String> {
        let mut pairs: Vec<(Span, usize)> = vec![];
        for (index, d) in diagnostics.iter().enumerate() {
            let id = index + 1;
            let mut choices = d.fixes.iter().filter(|f| f.applicability == "automatic");
            let Some(fix) = choices.next() else {
                continue;
            };
            if choices.next().is_some() {
                self.conflicts.push((id, id));
                continue;
            }
            if !files
                .get(d.primary.file)
                .copied()
                .flatten()
                .is_some_and(|text| permitted(d, fix, text))
            {
                return Err(format!("第 {id} 组不符合自动修复规则或越出用户源文件"));
            }
            self.selected.insert(id);
            if let [(a, _), (b, _)] = fix.edits.as_slice() {
                let pair = Span::at(a.file, a.start.min(b.start), a.start.max(b.start));
                for &(other, group) in &pairs {
                    // Nested calls with distinct boundaries are independent.
                    // Never merge half of one pair into another pair.
                    if overlaps(pair, other)
                        && pair != other
                        && (pair.start == other.start
                            || pair.end == other.end
                            || (pair.start < other.start) == (pair.end < other.end))
                    {
                        self.conflicts.push((group, id));
                    }
                }
                pairs.push((pair, id));
            }
            for (span, replacement) in &fix.edits {
                let at = Span::at(span.file, span.start, span.end);
                if let Some((previous, old, group)) =
                    self.edits.iter().find(|(s, _, _)| overlaps(at, *s))
                {
                    if *previous != at || old != replacement {
                        self.conflicts.push((*group, id));
                    }
                } else {
                    self.edits.push((at, replacement.clone(), id));
                }
            }
        }
        if !self.conflicts.is_empty() {
            return Err(format!("修复组冲突 {:?}，整批未应用", self.conflicts));
        }
        self.edits.sort_by_key(|e| e.0);
        Ok(())
    }

    pub fn patch(&self, file: FileId, text: &str) -> Option<Vec<u8>> {
        let mut result = None;
        for (span, replacement, _) in self.edits.iter().rev().filter(|e| e.0.file == file) {
            let buf = result.get_or_insert_with(|| text.to_owned());
            buf.insert_str(span.start, replacement);
        }
        result.map(String::into_bytes)
    }

    // Insertions at the start precede an untouched token. An insertion just
    // after the token does not extend its exclusive end. A touched interior
    // cannot establish correspondence for an unrelated diagnostic.
    fn mapped(&self, span: Span) -> Option<Span> {
        let mut shift = 0;
        for (at, insert, _) in &self.edits {
            if at.file != span.file {
                continue;
            }
            if at.start <= span.start {
                shift += insert.len();
            } else if at.start < span.end {
                return None;
            }
        }
        Some(Span {
            start: span.start + shift,
            end: span.end + shift,
            ..span
        })
    }

    fn same_root(&self, old: &Diagnostic, new: &Diagnostic) -> bool {
        // File ids have already been checked against the whole module graph.
        // Compare cause and location without relying on localized messages.
        let same = |a, b| self.mapped(a) == Some(b);
        let sites = |a: &[(Span, String)], b: &[(Span, String)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((x, s), (y, t))| s == t && same(*x, *y))
        };
        let names = |a: &[(String, Span)], b: &[(String, Span)]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((s, x), (t, y))| s == t && same(*x, *y))
        };
        old.code == new.code
            && same(old.primary, new.primary)
            && old.expected == new.expected
            && old.found == new.found
            && old.recovery == new.recovery
            && old.actual_type == new.actual_type
            && old.expected_type == new.expected_type
            && old.missing_variants == new.missing_variants
            && old.missing_fields == new.missing_fields
            && old.callee_signature == new.callee_signature
            && sites(&old.related, &new.related)
            && sites(old.inserted.as_slice(), new.inserted.as_slice())
            && old.skipped.map(|s| self.mapped(s)) == new.skipped.map(Some)
            && names(&old.candidates, &new.candidates)
            && names(&old.gc_path, &new.gc_path)
            && old.paths.len() == new.paths.len()
            && old
                .paths
                .iter()
                .zip(&new.paths)
                .all(|((p, m, s), (q, n, t))| p == q && m == n && same(*s, *t))
    }

    pub fn verify(&self, before: &[Diagnostic], after: &[Diagnostic]) -> Result<(), String> {
        let mut remaining = before
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.selected.contains(&(index + 1)))
            .collect::<Vec<_>>();
        for d in after {
            let Some(index) = remaining.iter().position(|(_, old)| self.same_root(old, d)) else {
                return Err(format!("复查发现新增、未消除或无法对应的诊断 {}", d.code));
            };
            remaining.swap_remove(index);
        }
        if let Some((index, _)) = remaining.first() {
            return Err(format!("复查丢失未修复的诊断 {}", index + 1));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
