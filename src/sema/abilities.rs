//! Intrinsic capabilities follow representation. Interface bounds use only
//! explicit declarations, never matching names found on an arbitrary value.
use super::*;

/// Query the structural capabilities of a concrete type in a checked program.
pub fn capabilities(program: &Program, ty: &Ty) -> (bool, bool) {
    let symbols = Symbols::index(program);
    (
        symbols.supports(ty, "Equatable"),
        symbols.supports(ty, "Key"),
    )
}

impl<'a> Symbols<'a> {
    pub(super) fn index(program: &'a Program) -> Self {
        let mut s = Self {
            modules: Some(&program.modules),
            ..Self::default()
        };
        for t in &program.types {
            s.types.entry(&t.name.text).or_insert(t);
        }
        for e in &program.enums {
            s.enums.entry(&e.name.text).or_insert(e);
        }
        for f in &program.functions {
            s.functions.entry(&f.name.text).or_insert(f);
        }
        for i in &program.interfaces {
            s.interfaces.entry(&i.name.text).or_insert(i);
        }
        s
    }

    pub(super) fn bounds(&self, param: &str) -> &'a [Name] {
        self.constraints
            .iter()
            .find(|c| c.parameter.text == param)
            .map_or(&[], |c| &c.bounds)
    }

    pub(super) fn supports(&self, ty: &Ty, capability: &str) -> bool {
        self.prove(ty, capability).is_ok()
    }

    fn prove(&self, ty: &Ty, capability: &str) -> Result<(), Vec<Name>> {
        if !matches!(capability, "Key" | "Equatable") {
            let implements = match ty {
                Ty::Param(p) => self.bounds(p),
                Ty::Named(n) | Ty::Generic(n, _) if let Some(t) = self.types.get(n.as_str()) => {
                    &t.implements
                }
                _ => &[],
            };
            return implements
                .iter()
                .any(|n| n.text == capability)
                .then_some(())
                .ok_or_else(Vec::new);
        }
        let available = self
            .params
            .iter()
            .map(|p| {
                self.bounds(&p.text)
                    .iter()
                    .any(|b| b.text == capability || b.text == "Key")
            })
            .collect::<Vec<_>>();
        Proof {
            symbols: self,
            key: capability == "Key",
            seen: HashMap::new(),
        }
        .check(ty, self.params, available)
    }

    pub(super) fn require_capability(
        &self,
        ty: &Ty,
        site: Span,
        capability: &str,
        errors: &mut Vec<Diagnostic>,
    ) -> bool {
        if *ty == Ty::Error {
            return false;
        }
        let Err(path) = self.prove(ty, capability) else {
            return true;
        };
        let builtin = matches!(capability, "Key" | "Equatable");
        let mut d = Diagnostic::new(
            if builtin { "E1501" } else { "E1502" },
            site,
            format!("{ty} 不满足约束 {}", display_name(capability)),
        );
        d.actual_type = Some(ty.to_string());
        for at in path.into_iter().rev() {
            d.message
                .push_str(&format!(" → {}", display_name(&at.text)));
            d = d.related(at.span, "capability_dependency");
        }
        if let Some(i) = self.interfaces.get(capability) {
            d = d.related(i.name.span, "interface_declaration");
        }
        errors.push(d);
        false
    }

    pub(super) fn check_bounds(
        &self,
        params: &[Name],
        constraints: &[Constraint],
        types: &[Ty],
        site: Span,
        errors: &mut Vec<Diagnostic>,
    ) -> bool {
        let mut valid = true;
        for c in constraints {
            let Some(actual) = params
                .iter()
                .position(|p| p.text == c.parameter.text)
                .and_then(|i| types.get(i))
            else {
                continue;
            };
            for bound in &c.bounds {
                let before = errors.len();
                valid &= self.require_capability(actual, site, &bound.text, errors);
                if let Some(d) = errors.get_mut(before) {
                    d.related.push((bound.span, "required_bound".into()));
                }
            }
        }
        valid
    }

    pub(super) fn applied_bounds(&self, ty: &Ty, site: Span, errors: &mut Vec<Diagnostic>) -> bool {
        let Some((name, args)) = generic::parts(ty) else {
            return true;
        };
        if let Some((key, _, _)) = ty.table() {
            self.require_capability(key, site, "Key", errors)
        } else if let Some(t) = self.types.get(name) {
            self.check_bounds(&t.type_params, &t.constraints, args, site, errors)
        } else if let Some(e) = self.enums.get(name) {
            self.check_bounds(&e.type_params, &e.constraints, args, site, errors)
        } else {
            true
        }
    }
}

// A field only needs one bit per actual argument. Evaluate arguments before
// fields on an explicit stack: a long chain of nominal declarations shouldn't
// consume the Rust call stack, and Pair<T,T> mustn't double the proof size.
type Instance<'a> = (&'a str, std::rc::Rc<[bool]>);

struct Proof<'s, 'a> {
    symbols: &'s Symbols<'a>,
    key: bool,
    seen: HashMap<Instance<'a>, bool>,
}

impl<'a> Proof<'_, 'a> {
    fn check<'t>(
        &mut self,
        ty: &'t Ty,
        params: &'a [Name],
        available: Vec<bool>,
    ) -> Result<(), Vec<Name>>
    where
        'a: 't,
    {
        enum Step<'a, 't> {
            Visit(&'t Ty, &'a [Name], std::rc::Rc<[bool]>),
            Apply(&'a Name, &'a [Name], Vec<(&'a Name, &'a Ty)>),
            Finish(Instance<'a>, Vec<&'a Name>),
        }
        use Step::*;
        let mut work = vec![Visit(ty, params, available.into())];
        let mut results = Vec::<Result<(), Vec<Name>>>::new();
        while let Some(step) = work.pop() {
            match step {
                Visit(mut ty, params, bits) => {
                    while let Ty::Option(inner) = ty {
                        ty = inner;
                    }
                    if let Some((name, args)) = generic::parts(ty) {
                        let (decl, formals, fields) = if let Some(&t) = self.symbols.types.get(name)
                        {
                            if t.mutable || t.unique || self.key && !t.key {
                                results.push(Err(vec![t.name.clone()]));
                                continue;
                            }
                            (
                                &t.name,
                                &t.type_params,
                                t.fields.iter().map(|f| (&f.name, &f.ty.ty)).collect(),
                            )
                        } else if let Some(&e) = self.symbols.enums.get(name) {
                            if self.key && !e.key && e.variants.iter().any(|v| v.payload.is_some())
                            {
                                results.push(Err(vec![e.name.clone()]));
                                continue;
                            }
                            (
                                &e.name,
                                &e.type_params,
                                e.variants
                                    .iter()
                                    .filter_map(|v| Some((&v.name, &v.payload.as_ref()?.ty)))
                                    .collect(),
                            )
                        } else {
                            results.push(Err(vec![]));
                            continue;
                        };
                        if formals.len() != args.len() {
                            results.push(Err(vec![decl.clone()]));
                            continue;
                        }
                        work.push(Apply(decl, formals, fields));
                        work.extend(
                            args.iter()
                                .rev()
                                .map(|arg| Visit(arg, params, bits.clone())),
                        );
                    } else {
                        let valid = match ty {
                            Ty::Byte | Ty::Bool | Ty::Char | Ty::Int | Ty::String => true,
                            Ty::Param(p) => params
                                .iter()
                                .position(|n| &n.text == p)
                                .is_some_and(|i| bits[i]),
                            _ => false,
                        };
                        results.push(valid.then_some(()).ok_or_else(Vec::new));
                    }
                }
                Apply(decl, formals, fields) => {
                    let bits = results
                        .drain(results.len() - formals.len()..)
                        .map(|r| r.is_ok())
                        .collect();
                    let key: Instance<'a> = (&decl.text, bits);
                    if let Some(&valid) = self.seen.get(&key) {
                        results.push(valid.then_some(()).ok_or_else(|| vec![decl.clone()]));
                        continue;
                    }
                    // Re-entering an unfinished instance implies a layout cycle.
                    self.seen.insert(key.clone(), false);
                    work.push(Finish(
                        key.clone(),
                        fields.iter().map(|&(name, _)| name).collect(),
                    ));
                    work.extend(
                        fields
                            .iter()
                            .rev()
                            .map(|&(_, field)| Visit(field, formals, key.1.clone())),
                    );
                }
                Finish(key, fields) => {
                    let children = results.drain(results.len() - fields.len()..);
                    let mut result = Ok(());
                    for (member, child) in fields.into_iter().zip(children) {
                        if let Err(mut path) = child {
                            path.push(member.clone());
                            result = Err(path);
                            break;
                        }
                    }
                    self.seen.insert(key, result.is_ok());
                    results.push(result);
                }
            }
        }
        results.pop().unwrap()
    }
}
