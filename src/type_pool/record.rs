use super::*;
use std::collections::HashSet;

pub(super) struct Recorder<'a, 'p> {
    pub(super) pool: &'p mut TypePool,
    pub(super) facts: &'a Facts,
    definitions: HashMap<&'a str, Option<(Definition, usize)>>,
    declarations: HashMap<Span, TypeId>,
    functions: HashMap<String, (Option<&'a TypeDecl>, &'a Function)>,
    parameters: Vec<(&'a str, TypeId)>,
}

pub(super) fn collect(
    pool: &mut TypePool,
    p: &Program,
    facts: &Facts,
    plan: Option<&Plan>,
    out: &mut Target,
) {
    let mut r = Recorder {
        pool,
        facts,
        definitions: HashMap::new(),
        declarations: HashMap::new(),
        functions: HashMap::new(),
        parameters: vec![],
    };
    // Source keys are local to this assembly. A module can have an unqualified
    // name in its own target and a qualified name when imported by another.
    for d in &p.types {
        r.define(
            &d.name,
            Definition::Record(d.name.span),
            d.type_params.len(),
        );
        for f in &d.methods {
            r.functions
                .insert(format!("{}.{}", d.name.text, f.name.text), (Some(d), f));
        }
    }
    for d in &p.enums {
        r.define(&d.name, Definition::Enum(d.name.span), d.type_params.len());
    }
    for d in &p.interfaces {
        r.define(
            &d.name,
            Definition::Interface(d.name.span),
            d.type_params.len(),
        );
    }
    for f in p.functions.iter().chain(facts.lambdas.values()) {
        r.functions.insert(f.name.text.clone(), (None, f));
    }

    for d in &p.types {
        if d.name.span.file == FileId::MAX {
            continue;
        }
        r.open(&d.name, &d.type_params);
        r.bounds(&d.implements);
        r.constraints(&d.constraints);
        for field in &d.fields {
            r.syntax(&field.ty);
        }
        for f in &d.methods {
            r.function(f, true);
        }
        r.parameters.clear();
    }
    for d in &p.enums {
        if d.name.span.file == FileId::MAX {
            continue;
        }
        r.open(&d.name, &d.type_params);
        r.constraints(&d.constraints);
        for payload in d.variants.iter().filter_map(|v| v.payload.as_ref()) {
            r.syntax(payload);
        }
        r.parameters.clear();
    }
    for d in &p.interfaces {
        r.open(&d.name, &d.type_params);
        r.constraints(&d.constraints);
        for f in &d.methods {
            r.function(f, false);
        }
        r.parameters.clear();
    }
    for f in &p.functions {
        r.function(f, true);
    }
    if let Some(plan) = plan {
        out.planned = r.plan(plan, out).is_some();
    }
    out.declarations = r.declarations;
}

impl<'a> Recorder<'a, '_> {
    fn define(&mut self, name: &'a Name, def: Definition, arity: usize) {
        if name.span.file != FileId::MAX {
            // An ambiguous declaration is not a canonical definition.
            self.definitions
                .entry(&name.text)
                .and_modify(|v| *v = None)
                .or_insert(Some((def, arity)));
        }
    }

    fn params(&mut self, owner: &Name, params: &'a [Name]) {
        for (ordinal, p) in params.iter().enumerate() {
            let id = self.pool.intern(TypeKey::Parameter {
                owner: owner.span,
                ordinal,
                declaration: p.span,
            });
            self.parameters.push((&p.text, id));
            self.declarations.insert(p.span, id);
        }
    }

    fn open(&mut self, name: &Name, params: &'a [Name]) {
        self.params(name, params);
        let Some(Some((definition, _))) = self.definitions.get(name.text.as_str()) else {
            return;
        };
        let mut args = self.pool.empty();
        for &(_, id) in &self.parameters {
            args = self
                .pool
                .append(args, id)
                .expect("fresh parameter in this pool");
        }
        let ty = self.pool.intern(TypeKey::Applied(*definition, args));
        self.declarations.insert(name.span, ty);
    }

    fn function(&mut self, f: &'a Function, has_body: bool) {
        let mark = self.parameters.len();
        self.params(&f.name, &f.type_params);
        self.syntax(&f.ret);
        for param in &f.params {
            self.syntax(&param.ty);
        }
        if let Some(err) = &f.throws {
            self.syntax(err);
        }
        self.constraints(&f.constraints);
        if has_body && !f.external {
            self.function_body(f);
        }
        self.parameters.truncate(mark);
    }

    fn constraints(&mut self, clauses: &[Constraint]) {
        for clause in clauses {
            self.bounds(&clause.bounds);
        }
    }

    fn bounds(&mut self, refs: &[InterfaceRef]) {
        for bound in refs {
            let definition = match bound.text.as_str() {
                "Key" => Some((Definition::Builtin("Key"), 0)),
                "Equatable" => Some((Definition::Builtin("Equatable"), 0)),
                name => self
                    .definitions
                    .get(name)
                    .copied()
                    .flatten()
                    .filter(|(def, _)| matches!(def, Definition::Interface(_))),
            };
            let mut args = Some(self.pool.empty());
            for arg in &bound.args {
                let item = self.syntax(arg);
                args = args.and_then(|prefix| self.pool.append(prefix, item?));
            }
            let ty = definition
                .filter(|(_, n)| *n == bound.args.len())
                .and_then(|(def, _)| Some(self.pool.intern(TypeKey::Applied(def, args?))));
            self.pool.syntax.push(TypeSyntax {
                site: bound.full_span,
                ty,
            });
        }
    }

    pub(super) fn syntax(&mut self, r: &TypeRef) -> Option<TypeId> {
        let ty = self.ty(&r.ty);
        self.pool.syntax.push(TypeSyntax { site: r.span, ty });
        ty
    }

    pub(super) fn args(&mut self, types: &[Ty]) -> Option<TypeArgsId> {
        let mut prefix = self.pool.empty();
        for ty in types {
            let item = self.ty(ty)?;
            prefix = self.pool.append(prefix, item)?;
        }
        Some(prefix)
    }

    fn applied(&mut self, name: &str, types: &[Ty]) -> Option<TypeId> {
        use Definition::*;
        let (def, arity) = match name {
            "Option" => (Builtin("Option"), 1),
            "List" => (Builtin("List"), 1),
            "ListBuilder" => (Builtin("ListBuilder"), 1),
            "ListView" => (Builtin("ListView"), 1),
            "Dictionary" => (Builtin("Dictionary"), 2),
            "DictionaryBuilder" => (Builtin("DictionaryBuilder"), 2),
            "Set" => (Builtin("Set"), 1),
            "SetBuilder" => (Builtin("SetBuilder"), 1),
            "InsertResult" => (Builtin("InsertResult"), 1),
            "KeyValuePair" => (Builtin("KeyValuePair"), 2),
            "ByteError" => (Builtin("ByteError"), 0),
            "ScalarError" => (Builtin("ScalarError"), 0),
            _ => self.definitions.get(name).copied().flatten()?,
        };
        if arity != types.len() || matches!(def, Interface(_)) {
            return None;
        }
        let args = self.args(types)?;
        Some(self.pool.intern(TypeKey::Applied(def, args)))
    }

    // Recurse through type arguments, never through fields or generated
    // layouts. Cycles and expanding instantiations remain sema/mono errors.
    pub(super) fn ty(&mut self, ty: &Ty) -> Option<TypeId> {
        let builtin = match ty {
            Ty::Error => return None,
            Ty::Param(name) => {
                let mut matches = self.parameters.iter().filter(|(p, _)| *p == name);
                let id = matches.next()?.1;
                return matches.next().is_none().then_some(id);
            }
            Ty::Named(n) => return self.applied(n, &[]),
            Ty::Generic(n, args) => return self.applied(n, args),
            Ty::Option(t) => return self.applied("Option", std::slice::from_ref(t)),
            Ty::List(t) => return self.applied("List", std::slice::from_ref(t)),
            Ty::ListBuilder(t) => return self.applied("ListBuilder", std::slice::from_ref(t)),
            Ty::ListView(t) => return self.applied("ListView", std::slice::from_ref(t)),
            Ty::Shared(target, nullable) => {
                let record = self.applied(&target.name, &target.args)?;
                if !matches!(
                    self.pool.resolve(record),
                    Some(TypeKey::Applied(Definition::Record(_), _))
                ) {
                    return None;
                }
                return Some(self.pool.intern(TypeKey::Shared {
                    record,
                    nullable: *nullable,
                }));
            }
            Ty::Function(f) => {
                let mut parameters = self.pool.empty();
                for (_, param) in &f.params {
                    let id = self.ty(param)?;
                    parameters = self.pool.append(parameters, id)?;
                }
                let result = self.ty(&f.ret)?;
                let throws = match &f.throws {
                    Some(t) => Some(self.ty(t)?),
                    None => None,
                };
                return Some(self.pool.intern(TypeKey::Function {
                    mode: f.mode,
                    modes: f.params.iter().map(|p| p.0).collect(),
                    parameters,
                    result,
                    throws,
                }));
            }
            Ty::Int => "int",
            Ty::Bool => "bool",
            Ty::Byte => "byte",
            Ty::Char => "char",
            Ty::Void => "void",
            Ty::View => "StringView",
            Ty::Builder => "StringBuilder",
            Ty::String => "string",
            Ty::Null => "null",
        };
        Some(self.pool.intern(TypeKey::Applied(
            Definition::Builtin(builtin),
            self.pool.empty(),
        )))
    }

    fn plan(&mut self, plan: &Plan, out: &mut Target) -> Option<()> {
        let mut symbols = HashMap::new();
        let mut seen = HashSet::new();
        for i in &plan.instances {
            let &(decl, f) = self.functions.get(&i.declaration)?;
            if i.owner_arity != decl.map_or(0, |d| d.type_params.len())
                || i.arguments.len() != i.owner_arity + f.type_params.len()
            {
                return None;
            }
            let owner = match decl {
                Some(d) => Some(self.applied(&d.name.text, i.owner_arguments())?),
                None => None,
            };
            let arguments = self.args(i.function_arguments())?;
            let key = Instance {
                declaration: f.name.span,
                owner,
                arguments,
            };
            let id = InstanceId(self.pool.owner, self.pool.instances.intern(key));
            symbols.insert(&i.symbol, id);
            if seen.insert(id) {
                out.instances.push(id);
            }
        }
        // The symbols only join two parts of this target's plan. Do not use
        // addresses as execution edges, or count one edge per contract.
        let mut edges = HashSet::new();
        for (from, calls) in &plan.facts.calls {
            for (to, site) in calls {
                let edge = CallEdge {
                    caller: *symbols.get(from)?,
                    site: *site,
                    callee: *symbols.get(to)?,
                };
                if edges.insert(edge) {
                    out.edges.push(edge);
                }
            }
        }
        Some(())
    }
}
