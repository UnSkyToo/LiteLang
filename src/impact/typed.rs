//! Checked facts are per target. Concrete edges use declaration identities
//! plus type arguments, never the order-dependent linker symbol.
use lite::{CheckedProgram, ast::*, workspace::Snapshot};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct ProgramFacts<'a> {
    snapshot: &'a Snapshot,
    checked: &'a CheckedProgram,
    target: &'a str,
    definitions: BTreeMap<String, Span>,
    instances: BTreeMap<&'a str, &'a lite::mono::Instance>,
    members: &'a BTreeMap<Span, Span>,
    interfaces: BTreeMap<Span, &'a Interface>,
}

impl<'a> ProgramFacts<'a> {
    pub(super) fn new(
        snapshot: &'a Snapshot,
        target: &'a str,
        checked: &'a CheckedProgram,
        members: &'a BTreeMap<Span, Span>,
    ) -> Self {
        let mut definitions = BTreeMap::new();
        for f in checked
            .program
            .functions
            .iter()
            .chain(checked.facts.lambdas.values())
        {
            if f.name.span.file < snapshot.files.len() {
                definitions.insert(f.name.text.clone(), f.name.span);
            }
        }
        for t in &checked.program.types {
            for f in &t.methods {
                if f.name.span.file < snapshot.files.len() {
                    definitions.insert(format!("{}.{}", t.name.text, f.name.text), f.name.span);
                }
            }
        }
        let instances = checked
            .native
            .instances
            .iter()
            .map(|i| (i.symbol.as_str(), i))
            .collect();
        Self {
            snapshot,
            checked,
            target,
            definitions,
            instances,
            members,
            interfaces: checked
                .program
                .interfaces
                .iter()
                .flat_map(|i| i.methods.iter().map(move |m| (m.name.span, i)))
                .collect(),
        }
    }

    fn label(&self, name: &str) -> String {
        let Some(i) = self.instances.get(name) else {
            if name.starts_with("$lambda$") {
                return "lambda".into();
            }
            return display_name(name);
        };
        let mut label = if i.declaration.starts_with("$lambda$") {
            "lambda".into()
        } else {
            display_name(&i.declaration)
        };
        let list = |args: &[Ty]| {
            args.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !i.owner_arguments().is_empty()
            && let Some((owner, method)) = label.rsplit_once('.')
        {
            label = format!("{owner}<{}>.{method}", list(i.owner_arguments()));
        }
        if !i.function_arguments().is_empty() {
            label = format!("{label}<{}>", list(i.function_arguments()));
        }
        label
    }

    pub(super) fn instances(&self) -> Vec<Value> {
        self.instances
            .values()
            .filter_map(|i| {
                let site = *self.definitions.get(&i.declaration)?;
                let mut row = self.effects(
                    &i.symbol,
                    site,
                    self.checked.deps.reachable.contains(&i.symbol),
                );
                row["owner_type_arguments"] = json!(
                    i.owner_arguments()
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                );
                row["function_type_arguments"] = json!(
                    i.function_arguments()
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                );
                Some(row)
            })
            .collect()
    }

    fn effects(&self, name: &str, site: Span, concrete: bool) -> Value {
        let deps = &self.checked.deps;
        let unknown = deps.unknown_indirect(name);
        let path=deps.path(name).into_iter().map(|step|json!({
            "name":self.label(&step.name),"site":self.snapshot.location(step.span),"allocation":step.allocation,
            "indirect":step.indirect,"address":step.address,"taken_at":step.taken_at.map(|s|self.snapshot.location(s))
        })).collect::<Vec<_>>();
        json!({
            "target":self.target,"module":self.snapshot.files[site.file].module,
            "site":self.snapshot.location(site),"instance":self.label(name),
            "reachable":concrete,"io":deps.io(name),"effects":deps.effects(name),
            "conditional_effects":deps.conditional(name),
            "requires_gc":if deps.requires_gc(name) {Some(true)} else {unknown.is_none().then_some(false)},
            "gc_path":path,"status":if unknown.is_some() {"blocked"} else {"known"},
            "unknown_indirect":unknown.map(|s|self.snapshot.location(s)),
        })
    }

    pub(super) fn summaries(&self) -> Vec<Value> {
        let mut rows = vec![];
        for (name, site) in &self.definitions {
            rows.push(self.effects(name, *site, self.checked.deps.reachable.contains(name)));
        }
        for (name, i) in &self.instances {
            if !i.arguments.is_empty()
                && let Some(site) = self.definitions.get(&i.declaration)
            {
                rows.push(self.effects(name, *site, self.checked.deps.reachable.contains(*name)));
            }
        }
        rows
    }

    pub(super) fn capabilities(&self) -> Vec<Value> {
        let p = &self.checked.program;
        let mut types = BTreeMap::new();
        let mut generic = BTreeMap::new();
        for (name, params) in p
            .types
            .iter()
            .map(|t| (&t.name, &t.type_params))
            .chain(p.enums.iter().map(|t| (&t.name, &t.type_params)))
            // Predefined declarations have no user file and cannot be edited.
            .filter(|(name, _)| name.span.file < self.snapshot.files.len())
        {
            if params.is_empty() {
                types.insert(
                    name.text.replace('$', "."),
                    (name.span, Ty::Named(name.text.clone())),
                );
            } else {
                generic.insert(&name.text, name.span);
            }
        }
        // A generic record can be comparable for one substitution only.
        // Keep open parameters in the source contract until instantiated.
        for ty in self
            .checked
            .facts
            .types
            .values()
            .chain(self.instances.values().flat_map(|i| &i.arguments))
        {
            if let Ty::Generic(name, _) = ty
                && let Some(&span) = generic.get(name)
                && concrete(ty)
            {
                types
                    .entry(ty.to_string())
                    .or_insert_with(|| (span, ty.clone()));
            }
        }
        types
            .into_iter()
            .map(|(label, (span, ty))| {
                let (eq, key) = lite::sema::capabilities(p, &ty);
                json!({"target":self.target,"module":self.snapshot.files[span.file].module,
                    "site":self.snapshot.location(span),"type":label,"instance":label,
                    "equatable":eq,"key":key})
            })
            .collect()
    }

    pub(super) fn calls(&self) -> Vec<Value> {
        self.calls_matching(|_, _| true)
    }

    pub(super) fn calls_matching(
        &self,
        include: impl Fn(Span, Option<Span>) -> bool,
    ) -> Vec<Value> {
        let mut rows = vec![];
        for (from, edges) in &self.checked.native.facts.calls {
            if !self.checked.deps.reachable.contains(from) {
                continue;
            }
            for (to, span) in edges {
                if span.file >= self.snapshot.files.len() {
                    continue;
                }
                let Some(instance) = self.instances.get(to.as_str()) else {
                    continue;
                };
                let Some(site) = self.definitions.get(&instance.declaration) else {
                    continue;
                };
                let source = Span::at(span.file, span.start, span.end);
                let contract = self.checked.facts.dispatch.get(&source);
                let facts = &self.checked.facts;
                let methods = self
                    .members
                    .get(&source)
                    .and_then(|s| facts.contracts.get(s))
                    .into_iter()
                    .flatten()
                    .copied()
                    .collect::<BTreeSet<_>>();
                let contracts = methods
                    .into_iter()
                    .filter_map(|s| self.interfaces.get(&s).map(|i| (i, s)))
                    .collect::<Vec<_>>();
                let selected = if contracts.is_empty() {
                    include(*site, None)
                } else {
                    contracts
                        .iter()
                        .any(|(i, _)| include(*site, Some(i.name.span)))
                };
                if !selected {
                    continue;
                }
                let interface = match contracts.as_slice() {
                    [(i, _)] => Some(&i.name),
                    _ => None,
                };
                rows.push(json!({
                    "module":self.snapshot.files[span.file].module,"target":self.target,
                    "instance":self.label(from),"site":self.snapshot.location(source),
                    "callee":self.label(to),"definition":self.snapshot.location(*site),
                    "owner_type_arguments":instance.owner_arguments().iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "function_type_arguments":instance.function_arguments().iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "indirect":facts.indirect.contains(&source),
                    "interface":interface.map(|n|display_name(&n.text)),
                    "interface_definition":interface.map(|n|self.snapshot.location(n.span)),
                    "contracts":contracts.iter().map(|(i,m)|json!({
                        "interface":display_name(&i.name.text),"interface_definition":self.snapshot.location(i.name.span),
                        "definition":self.snapshot.location(*m)
                    })).collect::<Vec<_>>(),
                    "method":contract.map(|d|&d.method),
                }));
            }
        }
        rows
    }
}

fn concrete(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) | Ty::Error => false,
        Ty::Function(sig) => {
            sig.params.iter().all(|(_, t)| concrete(t))
                && concrete(&sig.ret)
                && sig.throws.as_ref().is_none_or(concrete)
        }
        Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _) => {
            args.iter().all(concrete)
        }
        Ty::List(t) | Ty::Option(t) | Ty::ListBuilder(t) | Ty::ListView(t) => concrete(t),
        _ => true,
    }
}
