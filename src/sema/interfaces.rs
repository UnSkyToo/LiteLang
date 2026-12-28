//! Check contracts even when no concrete call will be instantiated.
use super::*;

// Compare full contracts, including receiver permissions. Only the
// associated interface's parameters participate in this substitution.
fn signature(f: &Function, params: &[Name], args: &[Ty]) -> Option<(bool, FnType)> {
    if !f.error_params.is_empty() {
        return None;
    }
    let sub = |ty| generic::substitute(ty, params, args);
    let params = f
        .params
        .iter()
        .map(|p| Some((p.mode, sub(&p.ty.ty)?)))
        .collect::<Option<_>>()?;
    let ret = sub(&f.ret.ty)?;
    let throws = match &f.throws {
        Some(error) => Some(sub(&error.ty)?),
        None => None,
    };
    Some((
        f.mutable,
        FnType {
            mode: FnMode::Plain,
            params,
            ret,
            throws,
        },
    ))
}

fn matches_requirement(method: &Function, required: &(bool, FnType)) -> bool {
    method.public
        && method.type_params.is_empty()
        && method.constraints.is_empty()
        && signature(method, &[], &[]).as_ref() == Some(required)
}

// A recovered index also contains malformed implementations. Check the
// declaration in its own scope before using it as evidence at a call.
pub(super) fn implements(owner: &TypeDecl, interface: &Interface, bound: &InterfaceRef) -> bool {
    let args = bound.args.iter().map(|r| r.ty.clone()).collect::<Vec<_>>();
    interface.methods.iter().all(|f| {
        let mut methods = owner.methods.iter().filter(|m| m.name.text == f.name.text);
        let Some(m) = methods.next() else {
            return false;
        };
        methods.next().is_none()
            && signature(f, &interface.type_params, &args)
                .is_some_and(|required| matches_requirement(m, &required))
    })
}

pub(super) struct Contract<'a> {
    pub interface: &'a Interface,
    pub method: &'a Function,
    pub args: Vec<Ty>,
    pub origins: Vec<Span>,
    pub consistent: bool,
}

impl<'a> Symbols<'a> {
    pub(super) fn interface_value(
        &self,
        name: &str,
        site: Span,
        errors: &mut Vec<Diagnostic>,
    ) -> bool {
        let interface = self.interfaces.get(name);
        if interface.is_none() && !matches!(name, "Key" | "Equatable") {
            return false;
        }
        let mut d = Diagnostic::new(
            "E1502",
            site,
            format!("{} 只能用作静态约束，不能用作值类型", display_name(name)),
        );
        if let Some(i) = interface {
            d = d.related(i.name.span, "interface_declaration");
        }
        errors.push(d);
        true
    }

    pub(super) fn validate_constraints(&self, public: bool, errors: &mut Vec<Diagnostic>) {
        self.validate_clauses(public, 0, errors);
    }

    pub(super) fn validate_clauses(
        &self,
        public: bool,
        inherited: usize,
        errors: &mut Vec<Diagnostic>,
    ) {
        let mut seen = HashMap::new();
        for (index, clause) in self.constraints.iter().enumerate() {
            if index < inherited {
                seen.insert(&clause.parameter.text, clause.parameter.span);
                continue;
            }
            let p = &clause.parameter;
            if !self.params.iter().any(|n| n.text == p.text) {
                errors.push(Diagnostic::new(
                    "E1502",
                    p.span,
                    format!("找不到类型参数 {}", p.text),
                ));
            }
            if let Some(&first) = seen.get(&p.text) {
                errors.push(
                    Diagnostic::new("E1502", p.span, "同一类型参数只能有一个 where 子句")
                        .related(first, "previous_constraint"),
                );
            } else {
                seen.insert(&p.text, p.span);
            }
            self.contracts(&clause.bounds, public, None, errors);
        }
    }

    pub(super) fn implementations(&self, ty: &TypeDecl, errors: &mut Vec<Diagnostic>) {
        self.contracts(&ty.implements, ty.public, Some(ty), errors);
    }

    fn contracts(
        &self,
        names: &[InterfaceRef],
        public: bool,
        owner: Option<&TypeDecl>,
        errors: &mut Vec<Diagnostic>,
    ) {
        let mut seen = HashMap::new();
        let mut methods = HashMap::new();
        for n in names {
            if let Some(&first) = seen.get(&n.text) {
                errors.push(
                    Diagnostic::new("E1502", n.span, "重复的接口或能力")
                        .related(first, "previous_constraint"),
                );
                continue;
            }
            seen.insert(&n.text, n.span);
            if matches!(n.text.as_str(), "Key" | "Equatable") {
                if !n.args.is_empty() {
                    errors.push(Diagnostic::new(
                        "E1001",
                        n.full_span,
                        format!("{} 不接受类型实参", n.text),
                    ));
                }
                if owner.is_some() {
                    errors.push(Diagnostic::new(
                        "E1501",
                        n.span,
                        format!("{} 由编译器判定，不能显式实现", n.text),
                    ));
                }
                continue;
            }
            let Some(interface) = self.interfaces.get(n.text.as_str()) else {
                errors.push(Diagnostic::new(
                    "E1502",
                    n.span,
                    format!("{} 不是可用的接口", display_name(&n.text)),
                ));
                continue;
            };
            if public && !interface.public {
                errors.push(
                    Diagnostic::new("E0604", n.span, "公开声明不能暴露私有接口")
                        .related(interface.name.span, "private_declaration"),
                );
            }
            if interface.type_params.len() != n.args.len() {
                errors.push(
                    Diagnostic::new(
                        "E1001",
                        n.full_span,
                        format!(
                            "接口 {} 需要 {} 个类型实参，实际为 {} 个",
                            display_name(&n.text),
                            interface.type_params.len(),
                            n.args.len()
                        ),
                    )
                    .related(interface.name.span, "interface_declaration"),
                );
                continue;
            }
            let mut valid = true;
            for arg in &n.args {
                valid &= self.constraint(&arg.ty, arg.span, errors);
            }
            if !valid {
                continue;
            }
            let args = n.args.iter().map(|r| r.ty.clone()).collect::<Vec<_>>();
            self.check_bounds_at(
                &interface.type_params,
                &interface.constraints,
                &args,
                |i| n.args[i].span,
                errors,
            );
            for f in &interface.methods {
                if !f.error_params.is_empty() {
                    continue;
                }
                let Some(required) = signature(f, &interface.type_params, &args) else {
                    errors.push(
                        Diagnostic::new(
                            "E1003",
                            n.full_span,
                            "替换接口签名后类型嵌套过深或展开过大",
                        )
                        .related(f.name.span, "interface_method"),
                    );
                    continue;
                };
                if let Some((first, previous)) = methods.get(f.name.text.as_str()) {
                    if previous != &required {
                        errors.push(
                            Diagnostic::new(
                                "E1502",
                                n.span,
                                format!("接口对 {} 的要求冲突", f.name.text),
                            )
                            .related(*first, "previous_contract")
                            .related(f.name.span, "interface_method"),
                        );
                    }
                    continue;
                }
                methods.insert(f.name.text.as_str(), (f.name.span, required.clone()));
                let Some(t) = owner else {
                    continue;
                };
                let implementation = t.methods.iter().find(|m| m.name.text == f.name.text);
                if implementation.is_some_and(|m| matches_requirement(m, &required)) {
                    continue;
                }
                let (site, reason) = match implementation {
                    None => (n.span, "缺少实现"),
                    Some(m) if !m.public => (m.name.span, "实现方法必须公开"),
                    Some(m) if !m.type_params.is_empty() || !m.constraints.is_empty() => {
                        (m.name.span, "实现方法不能增加类型参数或约束")
                    }
                    Some(m) => (m.name.span, "接收者、参数、返回值或 throws 与接口不一致"),
                };
                let mut d = Diagnostic::new(
                    "E1502",
                    site,
                    format!("{}.{} {reason}", display_name(&t.name.text), f.name.text),
                )
                .related(f.name.span, "interface_method")
                .related(interface.name.span, "interface_declaration")
                .related(t.name.span, "type_declaration")
                .related(n.full_span, "implementation");
                let render = |(write, sig): (bool, FnType)| {
                    if write {
                        format!("mut {sig}")
                    } else {
                        sig.to_string()
                    }
                };
                d.expected_type = Some(render(required));
                d.actual_type = implementation
                    .and_then(|m| signature(m, &[], &[]))
                    .map(render);
                errors.push(d);
            }
        }
    }

    pub(super) fn contract(
        &self,
        param: &str,
        method: &str,
    ) -> Option<(&'a Interface, &'a Function)> {
        self.method_contract(param, method)
            .map(|c| (c.interface, c.method))
    }

    // Stable declaration order is independent of the source order of where
    // clauses. Keep all origins even if a conflict prevents dispatch.
    pub(super) fn method_contract(&self, param: &str, method: &str) -> Option<Contract<'a>> {
        let mut matches = self
            .bounds(param)
            .iter()
            .filter_map(|n| {
                let &interface = self.interfaces.get(n.text.as_str())?;
                let f = interface.methods.iter().find(|m| m.name.text == method)?;
                let args = n.args.iter().map(|r| r.ty.clone()).collect::<Vec<_>>();
                Some((interface, f, args))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(_, f, _)| f.name.span);
        let origins = matches.iter().map(|(_, f, _)| f.name.span).collect();
        let mut matches = matches.into_iter();
        let (interface, method, args) = matches.next()?;
        let first = signature(method, &interface.type_params, &args);
        let consistent = args.len() == interface.type_params.len()
            && first.is_some()
            && matches.all(|(i, f, types)| {
                types.len() == i.type_params.len() && signature(f, &i.type_params, &types) == first
            });
        Some(Contract {
            interface,
            method,
            args,
            origins,
            consistent,
        })
    }
}
