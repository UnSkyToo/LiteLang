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

    pub(super) fn bounds(&self, param: &str) -> &'a [InterfaceRef] {
        self.constraints
            .iter()
            .find(|c| c.parameter.text == param)
            .map_or(&[], |c| &c.bounds)
    }

    pub(super) fn supports(&self, ty: &Ty, capability: &str) -> bool {
        self.prove(ty, capability).is_ok()
    }

    fn prove(&self, ty: &Ty, capability: &str) -> Result<(), Vec<Name>> {
        debug_assert!(matches!(capability, "Key" | "Equatable"));
        let available = self
            .params
            .iter()
            .map(|p| {
                self.bounds(&p.text)
                    .iter()
                    .any(|b| b.args.is_empty() && (b.text == capability || b.text == "Key"))
            })
            .collect::<Vec<_>>();
        Proof {
            symbols: self,
            key: capability == "Key",
            seen: HashMap::new(),
        }
        .check(ty, available)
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
        let mut d = Diagnostic::new(
            "E1501",
            site,
            format!("{ty} 不满足约束 {}", display_name(capability)),
        );
        d.actual_type = Some(ty.to_string());
        for at in path.into_iter().rev() {
            d.message
                .push_str(&format!(" → {}", display_name(&at.text)));
            d = d.related(at.span, "capability_dependency");
        }
        if let Ty::Param(p) = ty {
            for bound in self.bounds(p) {
                d = d.related(bound.full_span, "available_bound");
            }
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
        self.check_bounds_at(params, constraints, types, |_| site, errors)
    }

    pub(super) fn check_bounds_at(
        &self,
        params: &[Name],
        constraints: &[Constraint],
        types: &[Ty],
        site: impl Fn(usize) -> Span,
        errors: &mut Vec<Diagnostic>,
    ) -> bool {
        let mut valid = true;
        for clause in constraints {
            let Some(index) = params.iter().position(|p| p.text == clause.parameter.text) else {
                valid = false;
                continue;
            };
            let Some(actual) = types.get(index) else {
                return false;
            };
            for bound in &clause.bounds {
                let before = errors.len();
                let at = site(index);
                if matches!(bound.text.as_str(), "Key" | "Equatable") {
                    valid &= bound.args.is_empty()
                        && self.require_capability(actual, at, &bound.text, errors);
                } else if let Some(required) = requirement(bound, params, types) {
                    valid &= self.require_interface(actual, at, &required, errors);
                } else {
                    errors.push(Diagnostic::new(
                        "E1003",
                        at,
                        "替换约束后类型嵌套过深或展开过大",
                    ));
                    valid = false;
                }
                if let Some(d) = errors.get_mut(before) {
                    d.related.push((bound.full_span, "required_bound".into()));
                }
            }
        }
        valid
    }

    // Check an explicit declaration, never search a set of possible
    // implementations to infer arguments. Substitute on *both* sides:
    // Buffer<U> : Sink<U> may have a different U than the callee.
    fn require_interface(
        &self,
        ty: &Ty,
        at: Span,
        required: &Ty,
        errors: &mut Vec<Diagnostic>,
    ) -> bool {
        let Some((name, args)) = generic::parts(required) else {
            return false;
        };
        let Some(&interface) = self.interfaces.get(name) else {
            return false;
        };
        if *ty == Ty::Error || args.len() != interface.type_params.len() {
            return false;
        }
        let (bounds, formals, receiver): (&[InterfaceRef], &[Name], &[Ty]) = match ty {
            Ty::Param(p) => (self.bounds(p), &[], &[]),
            Ty::Named(n) | Ty::Generic(n, _) if let Some(t) = self.types.get(n.as_str()) => {
                (&t.implements, &t.type_params, generic::parts(ty).unwrap().1)
            }
            _ => (&[], &[], &[]),
        };
        let mut d = Diagnostic::new("E1502", at, format!("{ty} 不满足约束 {required}"))
            .related(interface.name.span, "interface_declaration");
        d.actual_type = Some(ty.to_string());
        d.expected_type = Some(required.to_string());
        let mut matches = bounds.iter().filter(|b| b.text == name);
        if let Some(bound) = matches.next() {
            let Some(found) = requirement(bound, formals, receiver) else {
                errors.push(
                    Diagnostic::new("E1003", at, "替换接口实现后类型嵌套过深或展开过大")
                        .related(bound.full_span, "implementation"),
                );
                return false;
            };
            if matches.next().is_some() || formals.len() != receiver.len() {
                // There is no unique implementation to compare. The
                // duplicate or wrong arity is diagnosed at its declaration.
                return false;
            }
            if found == *required {
                // The declaration pass reports the root mismatch. Do not
                // turn that failed proof into a valid execution edge.
                return match generic::parts(ty).and_then(|(n, _)| self.types.get(n)) {
                    Some(owner) => interfaces::implements(owner, interface, bound),
                    None => true,
                };
            }
            d.message.push_str(&format!("，实际声明为 {found}"));
            d.actual_type = Some(found.to_string());
            d.candidates.push((found.to_string(), bound.full_span));
            d = d.related(bound.full_span, "available_bound");
        } else if let Some((name, _)) = generic::parts(ty)
            && let Some(decl) = self.types.get(name)
        {
            d = d.related(decl.name.span, "type_declaration");
        } else if let Ty::Param(param) = ty {
            for bound in bounds {
                d = d.related(bound.full_span, "available_bound");
            }
            if let Some(decl) = self.params.iter().find(|p| p.text == *param) {
                d = d.related(decl.span, "type_parameter");
            }
        }
        errors.push(d);
        false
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

pub(super) fn requirement(bound: &InterfaceRef, params: &[Name], types: &[Ty]) -> Option<Ty> {
    let args = bound.args.iter().map(|r| r.ty.clone()).collect();
    generic::substitute(&generic::applied(&bound.text, args), params, types)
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
    fn check<'t>(&mut self, ty: &'t Ty, available: Vec<bool>) -> Result<(), Vec<Name>>
    where
        'a: 't,
    {
        enum Step<'a, 't> {
            Visit(&'t Ty, Option<&'a [Name]>, std::rc::Rc<[bool]>),
            Apply(&'a Name, &'a [Name], Vec<(&'a Name, &'a Ty)>),
            Finish(Instance<'a>, Vec<&'a Name>),
        }
        use Step::*;
        let mut work = vec![Visit(ty, None, available.into())];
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
                            Ty::Param(p) => match params {
                                None => self.symbols.params.iter().position(|n| &n.text == p),
                                Some(params) => params.iter().position(|n| &n.text == p),
                            }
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
                            .map(|&(_, field)| Visit(field, Some(formals), key.1.clone())),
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
