//! Check contracts even when no concrete call will be instantiated.
use super::*;

fn same_signature(x: &Function, y: &Function) -> bool {
    x.mutable == y.mutable
        && x.ret.ty == y.ret.ty
        && x.throws.as_ref().map(|t| &t.ty) == y.throws.as_ref().map(|t| &t.ty)
        && x.params.len() == y.params.len()
        && x.params
            .iter()
            .zip(&y.params)
            .all(|(a, b)| a.mode == b.mode && a.ty.ty == b.ty.ty)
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
        let mut seen = HashMap::new();
        for clause in self.constraints {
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
        names: &[Name],
        public: bool,
        owner: Option<&TypeDecl>,
        errors: &mut Vec<Diagnostic>,
    ) {
        let mut seen = HashMap::new();
        let mut methods = HashMap::<&str, &Function>::new();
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
            for f in &interface.methods {
                if let Some(&first) = methods.get(f.name.text.as_str()) {
                    if !same_signature(first, f) {
                        errors.push(
                            Diagnostic::new(
                                "E1502",
                                n.span,
                                format!("接口对 {} 的要求冲突", f.name.text),
                            )
                            .related(first.name.span, "previous_contract")
                            .related(f.name.span, "interface_method"),
                        );
                    }
                    continue;
                }
                methods.insert(&f.name.text, f);
                let Some(t) = owner else {
                    continue;
                };
                let implementation = t.methods.iter().find(|m| m.name.text == f.name.text);
                if implementation.is_some_and(|m| m.public && same_signature(m, f)) {
                    continue;
                }
                let (site, reason) = match implementation {
                    None => (n.span, "缺少实现"),
                    Some(m) if !m.public => (m.name.span, "实现方法必须公开"),
                    Some(m) => (m.name.span, "接收者、参数、返回值或 throws 与接口不一致"),
                };
                errors.push(
                    Diagnostic::new(
                        "E1502",
                        site,
                        format!("{}.{} {reason}", display_name(&t.name.text), f.name.text),
                    )
                    .related(f.name.span, "interface_method")
                    .related(interface.name.span, "interface_declaration")
                    .related(t.name.span, "type_declaration"),
                );
            }
        }
    }

    pub(super) fn contract(
        &self,
        param: &str,
        method: &str,
    ) -> Option<(&'a Interface, &'a Function)> {
        self.bounds(param).iter().find_map(|n| {
            let &interface = self.interfaces.get(n.text.as_str())?;
            let function = interface.methods.iter().find(|m| m.name.text == method)?;
            Some((interface, function))
        })
    }
}
