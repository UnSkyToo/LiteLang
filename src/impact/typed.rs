//! Checked facts are per target. Concrete edges use declaration identities
//! plus type arguments, never the order-dependent linker symbol.
use lite::{CheckedProgram, ast::*, workspace::Snapshot};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) struct ProgramFacts<'a> {
    snapshot: &'a Snapshot,
    checked: &'a CheckedProgram,
    target: &'a str,
    definitions: BTreeMap<String, Span>,
    instances: BTreeMap<&'a str, &'a lite::mono::Instance>,
}

impl<'a> ProgramFacts<'a> {
    pub(super) fn new(
        snapshot: &'a Snapshot,
        target: &'a str,
        checked: &'a CheckedProgram,
    ) -> Self {
        let mut definitions = BTreeMap::new();
        for f in &checked.program.functions {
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
        }
    }

    fn label(&self, name: &str) -> String {
        let Some(i) = self.instances.get(name) else {
            return name.replace('$', ".");
        };
        let label = i.declaration.replace('$', ".");
        if i.arguments.is_empty() {
            return label;
        }
        let args = i
            .arguments
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        format!("{label}<{args}>")
    }

    fn effects(&self, name: &str, site: Span, concrete: bool) -> Value {
        let deps = &self.checked.deps;
        let path=deps.path(name).into_iter().map(|step|json!({
            "name":self.label(&step.name),"site":self.snapshot.location(step.span),"allocation":step.allocation
        })).collect::<Vec<_>>();
        json!({
            "target":self.target,"module":self.snapshot.files[site.file].module,
            "site":self.snapshot.location(site),"instance":self.label(name),
            "reachable":concrete,"io":deps.io(name),"effects":deps.effects(name),
            "conditional_effects":deps.conditional(name),"requires_gc":deps.requires_gc(name),"gc_path":path,
        })
    }

    pub(super) fn summaries(&self) -> Vec<Value> {
        let mut rows = vec![];
        for (name, site) in &self.definitions {
            rows.push(self.effects(name, *site, self.instances.contains_key(name.as_str())));
        }
        for (name, i) in &self.instances {
            if !i.arguments.is_empty()
                && let Some(site) = self.definitions.get(&i.declaration)
            {
                rows.push(self.effects(name, *site, true));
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
                let interface = contract.and_then(|d| {
                    self.checked
                        .program
                        .interfaces
                        .iter()
                        .find(|i| i.name.text == d.interface)
                        .map(|i| i.name.span)
                });
                if !include(*site, interface) {
                    continue;
                }
                rows.push(json!({
                    "module":self.snapshot.files[span.file].module,"target":self.target,
                    "instance":self.label(from),"site":self.snapshot.location(source),
                    "callee":self.label(to),"definition":self.snapshot.location(*site),
                    "interface":contract.map(|d|d.interface.replace('$',".")),
                    "interface_definition":interface.map(|s|self.snapshot.location(s)),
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
        Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _) => {
            args.iter().all(concrete)
        }
        Ty::List(t) | Ty::Option(t) | Ty::ListBuilder(t) | Ty::ListView(t) => concrete(t),
        _ => true,
    }
}
