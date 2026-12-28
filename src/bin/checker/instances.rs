//! Project semantic identities. Symbols in a native plan are only lookup
//! keys. A failed target can still have a finite checked subgraph.
use super::*;
use lite::graph::{self, Dependencies};
use std::collections::BTreeSet;

mod partial;
#[cfg(test)]
mod tests;

struct Instance {
    site: Span,
    arguments: Vec<String>,
    fields: Value,
}

#[derive(Default)]
struct Effects {
    io: BTreeSet<String>,
    external: BTreeSet<String>,
    path: Vec<Span>,
    blocked: bool,
}

impl Effects {
    fn include(&mut self, deps: &Dependencies, links: &Dependencies, key: &str) {
        self.io.extend(deps.io(key));
        self.external.extend(deps.effects(key));
        self.blocked |= links.unknown_indirect(key).is_some() || !links.conditional(key).is_empty();
        // Prefer an execution witness to a dependency retained only by address.
        let witness = if deps.requires_gc(key) { deps } else { links };
        let path = witness.path(key);
        if !path.is_empty() && (self.path.is_empty() || path.len() < self.path.len()) {
            self.path = path.iter().map(|s| s.span).collect();
        }
    }
}

impl Instance {
    fn emit(&self, view: &View<'_>, rows: &mut Rows, summary: Effects) {
        rows.add("Instance", self.site, self.fields.clone());
        let mut effects = self.fields.clone();
        effects["io"] = json!(summary.io);
        effects["effects"] = json!(summary.external);
        effects["requires_gc"] = json!(!summary.path.is_empty());
        effects["path"] = Value::Array(
            summary
                .path
                .into_iter()
                .map(|at| view.s.location(at))
                .collect(),
        );
        effects["status"] = json!(if summary.blocked { "blocked" } else { "known" });
        rows.add("Effects", self.site, effects);
    }

    fn edge(&self, rows: &mut Rows, site: Span, kind: &str, target: Option<&Instance>) {
        rows.add(
            "CallEdge",
            site,
            json!({
                "caller":self.fields["declaration"],
                "declaration":target.map(|c|&c.fields["declaration"]),
                "kind":kind,
                "caller_arguments":self.arguments,
                "arguments":target.map(|c|c.arguments.as_slice()).unwrap_or_default()
            }),
        );
    }
}

#[derive(Clone, Copy)]
struct Definition<'a> {
    function: &'a Function,
    record: Option<&'a TypeDecl>,
}

impl<'a> Definition<'a> {
    fn params(self) -> impl Iterator<Item = &'a Name> {
        self.record
            .into_iter()
            .flat_map(|r| &r.type_params)
            .chain(&self.function.type_params)
    }
}

impl<'a> View<'a> {
    /// The result can fail a later conversion at the exact call span. Keep
    /// the invocation when its inputs, permission checks and result are
    /// established and only the destination type rejected that result.
    pub(super) fn valid_invocation(&self, site: Span) -> bool {
        if self.facts.invalid_calls.contains(&site) {
            return false;
        }
        match self.operands.get(&site) {
            Some((Status::Known, _)) => return true,
            Some((Status::Error, _)) => {}
            _ => return false,
        }
        let (Some(actual), Some(expected)) =
            (self.facts.types.get(&site), self.facts.expected.get(&site))
        else {
            return false;
        };
        if actual == expected || matches!(actual, Ty::Error) || matches!(expected, Ty::Error) {
            return false;
        }
        let mut mismatch = false;
        for d in self.errors.iter().filter(|d| contains(site, d.primary)) {
            if d.primary != site
                || !matches!(d.code, "E0104" | "E0401" | "E1101" | "E1701")
                || d.expected_type.is_none()
                || d.actual_type.is_none()
            {
                return false;
            }
            mismatch = true;
        }
        mismatch
    }

    pub(super) fn instances(&self, rows: &mut Rows) -> BTreeSet<Span> {
        // The closed direct graph already exists for most targets. Its
        // execution edges alone do not cover address-only bodies, and native
        // symbol order must not break ties between GC witnesses.
        if let Some(checked) = self.analysis.checked.get(self.target)
            && !self.program.allow_library
            && checked.native.addresses.is_empty()
            && checked.native.facts.shared.is_empty()
            && checked.native.facts.indirect.is_empty()
        {
            self.direct_instances(&checked.native, &checked.deps, rows);
            return BTreeSet::new();
        }
        partial::collect(self, rows)
    }

    fn direct_instances(&self, plan: &lite::mono::Plan, deps: &Dependencies, rows: &mut Rows) {
        let defs = self.definitions();
        let mut nodes = BTreeMap::new();
        for i in &plan.instances {
            let d = defs[&i.declaration];
            let node = self.instance(d.function.name.span, d.record, false, &i.arguments);
            let mut effect = Effects::default();
            effect.include(deps, deps, &i.symbol);
            node.emit(self, rows, effect);
            nodes.insert(&i.symbol, node);
        }
        for (source, calls) in &plan.facts.calls {
            for (target, at) in calls {
                let kind = if self.facts.dispatch.contains_key(at) {
                    "dispatch"
                } else {
                    "direct"
                };
                nodes[source].edge(rows, *at, kind, Some(&nodes[target]));
            }
        }
    }

    fn definitions(&self) -> BTreeMap<String, Definition<'a>> {
        let mut defs = BTreeMap::new();
        for f in self
            .program
            .functions
            .iter()
            .chain(self.facts.lambdas.values())
        {
            defs.entry(f.name.text.clone()).or_insert(Definition {
                function: f,
                record: None,
            });
        }
        for t in &self.program.types {
            for m in &t.methods {
                defs.entry(format!("{}.{}", t.name.text, m.name.text))
                    .or_insert(Definition {
                        function: m,
                        record: Some(t),
                    });
            }
        }
        defs
    }

    fn instance(
        &self,
        site: Span,
        record: Option<&TypeDecl>,
        lambda: bool,
        arguments: &[Ty],
    ) -> Instance {
        let mut split = record.map_or(0, |r| r.type_params.len());
        if lambda {
            // The seed's synthetic lambda inherits a flattened parameter list.
            // Its lexical method determines the owner prefix, but it has no receiver.
            split = self
                .program
                .types
                .iter()
                .find(|t| contains(t.span, site))
                .map_or(0, |t| t.type_params.len());
        }
        let (owner, args) = arguments.split_at(split.min(arguments.len()));
        let receiver = record
            .map(|t| self.applied(&t.name.text, owner))
            .unwrap_or_default();
        let declaration = if lambda {
            self.reference(site, "lambda")
        } else {
            self.definition(site)
        };
        let fields = json!({"declaration":declaration,"receiver_type":receiver,
            "owner_arguments":self.types(owner),"type_arguments":self.types(args)});
        Instance {
            site,
            fields,
            arguments: self.types(arguments),
        }
    }
}
