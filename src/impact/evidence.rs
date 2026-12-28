//! Compare facts only within the same selected target. Missing facts in an
//! unsuccessful check are not proof of an addition or removal.
use super::{diff::Edits, source::mode};
use lite::{analysis::Analysis, ast::*, facts::Facts};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Evidence<'a> {
    analysis: &'a Analysis,
    target: &'a str,
    members: &'a BTreeMap<Span, Span>,
}

impl<'a> Evidence<'a> {
    pub(super) fn new(
        analysis: &'a Analysis,
        target: &'a str,
        members: &'a BTreeMap<Span, Span>,
    ) -> Self {
        Self {
            analysis,
            target,
            members,
        }
    }

    fn facts(&self) -> Option<&Facts> {
        self.analysis.evidence(self.target).map(|(_, f)| f)
    }

    fn row(&self, site: Span, mut value: Value) -> Option<Value> {
        let snapshot = &self.analysis.snapshot;
        let input = snapshot.files.get(site.file)?;
        if site.context != 0 || !input.targets.iter().any(|t| t == self.target) {
            return None;
        }
        value["target"] = json!(self.target);
        value["module"] = json!(input.module);
        value["site"] = snapshot.location(site);
        if value.get("status").is_none() {
            value["status"] = json!("known");
        }
        Some(value)
    }

    fn types(&self) -> Vec<Value> {
        let Some(facts) = self.facts() else {
            return vec![];
        };
        let sites: BTreeSet<_> = facts
            .types
            .keys()
            .chain(facts.expected.keys())
            .chain(facts.type_args.keys())
            .chain(&facts.invalid_calls)
            .chain(facts.locals.keys())
            .collect();
        sites
            .into_iter()
            .filter_map(|site| {
                let local = facts.locals.get(site);
                let actual = local.or_else(|| facts.types.get(site));
                let expected = facts.expected.get(site);
                let status = match actual {
                    Some(Ty::Error) => "error",
                    None => "blocked",
                    Some(_) => "known",
                };
                let mut value = json!({
                    "kind":if local.is_some() { "local" } else { "expression" },
                    "status":status,
                    "type":actual.filter(|t| **t != Ty::Error).map(ToString::to_string),
                    "expected":expected.filter(|t| **t != Ty::Error).map(ToString::to_string),
                    "throws":facts.throws.get(site).map(ToString::to_string)
                });
                if facts.invalid_calls.contains(site) {
                    value["valid"] = json!(false);
                } else if actual == Some(&Ty::Byte) && expected == Some(&Ty::Int) {
                    value["conversion"] = json!("numeric_widening");
                }
                if let Some(arguments) = facts.type_args.get(site) {
                    let n = facts.owner_arity.get(site).copied().unwrap_or_default();
                    if let Some((owner, params)) = arguments.split_at_checked(n) {
                        value["owner_type_arguments"] =
                            json!(owner.iter().map(ToString::to_string).collect::<Vec<_>>());
                        value["function_type_arguments"] =
                            json!(params.iter().map(ToString::to_string).collect::<Vec<_>>());
                    }
                }
                self.row(*site, value)
            })
            .collect()
    }

    fn permissions(&self) -> Vec<Value> {
        let Some(facts) = self.facts() else {
            return vec![];
        };
        let snapshot = &self.analysis.snapshot;
        let mut rows = vec![];
        for (&site, &receiver) in &facts.receiver_modes {
            rows.extend(self.row(site, json!({"kind":"receiver","mode":mode(receiver)})));
        }
        for (&lambda, captures) in &facts.captures {
            for c in captures {
                rows.extend(self.row(
                    c.name.span,
                    json!({"kind":"capture","mode":mode(c.mode),
                    "type":c.ty.to_string(),"lambda":snapshot.location(lambda),
                    "definition":snapshot.location(c.definition)}),
                ));
            }
        }
        for (&site, contracts) in &facts.contracts {
            let definitions = contracts.iter().copied().collect::<BTreeSet<_>>();
            rows.extend(self.row(site, json!({"kind":"contracts",
                "definitions":definitions.into_iter().map(|s| snapshot.location(s)).collect::<Vec<_>>()})));
        }
        // Preserve the order of events sharing a source location, e.g.
        // reservation, activation and release of a single receiver.
        let mut ordinal = BTreeMap::<Span, usize>::new();
        for access in &facts.accesses {
            let index = ordinal.entry(access.site).or_default();
            rows.extend(self.row(
                access.site,
                json!({"kind":"access","action":access.action,"order":*index,
                "path":access.path,"definition":snapshot.location(access.definition),
                "related":access.related.map(|s| snapshot.location(s))}),
            ));
            *index += 1;
        }
        for cleanup in &facts.cleanups {
            let index = ordinal.entry(cleanup.site).or_default();
            rows.extend(self.row(
                cleanup.site,
                json!({"kind":"cleanup","action":cleanup.action,"order":*index,
                "exit":cleanup.exit,"definition":snapshot.location(cleanup.definition)}),
            ));
            *index += 1;
        }
        rows
    }

    fn costs(&self) -> Vec<Value> {
        let Some(facts) = self.facts() else {
            return vec![];
        };
        let mut rows = vec![];
        // Only compiler-resolved builtins carry a cost contract. A user
        // method called ToList does not imply a copy.
        for (&site, member) in self.members {
            let Some(builtin) = facts.builtins.get(member) else {
                continue;
            };
            let Some((_, name)) = builtin.rsplit_once('.') else {
                continue;
            };
            let (operation, copy, allocation) = match name {
                "ToList" | "ToDictionary" | "ToSet" => ("snapshot", "elements", "possible"),
                "ToOwned" | "Slice" | "SliceBytes" => ("owned_copy", "range", "possible"),
                "From" if builtin == "string.From" => {
                    ("transfer", "no_element_copy", "possible_if_empty")
                }
                "From" => ("transfer", "no_element_copy", "storage_reuse"),
                "View" | "ViewBytes" => ("borrow", "none", "none"),
                "Append" | "AppendChar" | "Reserve" | "Add" | "AddRange" => {
                    ("growth", "possible", "possible")
                }
                _ => continue,
            };
            let status = match facts.types.get(&site) {
                _ if facts.invalid_calls.contains(&site) => "error",
                Some(Ty::Error) => "error",
                None => "blocked",
                Some(_) => "known",
            };
            rows.extend(self.row(
                site,
                json!({"builtin":builtin,"operation":operation,
                "copy":copy,"allocation":allocation,"status":status,"basis":"static_contract"}),
            ));
        }
        for (&site, captures) in &facts.captures {
            if !captures.is_empty() && facts.lambdas.contains_key(&site) {
                rows.extend(self.row(
                    site,
                    json!({
                        "operation":"borrow_environment", "allocation":"no_heap_for_environment",
                        "captures":captures.len(), "basis":"static_contract"
                    }),
                ));
            }
        }
        for (allocation, site) in facts.shared.values().flatten() {
            rows.extend(self.row(
                *site,
                json!({"operation":"shared","allocation":allocation,
                "requires_gc":true,"basis":"static_contract"}),
            ));
        }
        rows
    }

    pub(super) fn compare(&self, new: &Self, edits: &Edits, out: &mut Value) -> usize {
        let mut count = 0;
        for (key, collect) in [
            ("types", Self::types as fn(&Self) -> Vec<Value>),
            ("permissions", Self::permissions),
            ("costs", Self::costs),
        ] {
            let mut rows = edits.compare(collect(self), collect(new));
            for row in &mut rows {
                for (side, view) in [("before", self), ("after", new)] {
                    if row[side].is_null() && !view.analysis.checked.contains_key(view.target) {
                        row[side] = json!({"status":"blocked","reason":"check_failed","target":view.target});
                    }
                }
            }
            count += rows.len();
            out[key].as_array_mut().unwrap().append(&mut rows);
        }
        count
    }
}
