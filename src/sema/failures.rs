//! Error exits are separate from the successful value of a call. Only an
//! immediate match or a propagation suffix handles the outermost call.
use super::*;

// Build signatures only on a failing check. The declaration site is also the
// key used in related locations; no function body is copied into a repair hint.
pub(super) fn attach_signatures(program: &Program, errors: &mut [Diagnostic]) {
    let mut declarations = HashMap::new();
    for f in &program.functions {
        declarations.insert(f.name.span, (None, f));
    }
    for t in &program.types {
        for f in &t.methods {
            declarations.insert(
                f.name.span,
                (Some((&t.name, &t.type_params, &t.constraints)), f),
            );
        }
    }
    for interface in &program.interfaces {
        for f in &interface.methods {
            declarations.insert(
                f.name.span,
                (
                    Some((
                        &interface.name,
                        &interface.type_params,
                        &interface.constraints,
                    )),
                    f,
                ),
            );
        }
    }
    for error in errors {
        let Some((site, _)) = error
            .related
            .iter()
            .find(|(_, reason)| reason == "callee_declaration")
        else {
            continue;
        };
        if let Some(&(owner, f)) = declarations.get(site) {
            let receiver = if f.mutable { "mut " } else { "" };
            let generic = |params: &[Name]| {
                if params.is_empty() {
                    String::new()
                } else {
                    format!(
                        "<{}>",
                        params
                            .iter()
                            .map(|p| if f.borrowed.iter().any(|b| b.text == p.text) {
                                format!("borrow {}", p.text)
                            } else {
                                p.text.clone()
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            };
            let prefix = owner.map_or_else(String::new, |(name, params, _)| {
                format!("{}{}.", display_name(&name.text), generic(params))
            });
            let args = f
                .params
                .iter()
                .map(|p| {
                    let mode = match p.mode {
                        Mode::Read => "",
                        Mode::Move => "move ",
                        Mode::Mut => "mut ",
                    };
                    format!("{mode}{} {}", p.ty.ty, p.name.text)
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut suffix = f
                .throws
                .as_ref()
                .map_or_else(String::new, |r| format!(" throws {}", r.ty));
            for c in owner
                .into_iter()
                .flat_map(|(_, _, constraints)| constraints)
                .chain(&f.constraints)
            {
                let bounds = c
                    .bounds
                    .iter()
                    .map(|n| {
                        generic::applied(&n.text, n.args.iter().map(|arg| arg.ty.clone()).collect())
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                suffix.push_str(&format!(" where {} : {bounds}", c.parameter.text));
            }
            error.callee_signature = Some(format!(
                "{receiver}{} {prefix}{}{}({args}){suffix}",
                f.ret.ty,
                display_name(&f.name.text),
                generic(&f.type_params)
            ));
        } else if error.callee_signature.is_none() {
            error.callee_signature = match error.actual_type.as_deref() {
                Some("ByteError") => Some("byte byte.FromInt(int value) throws ByteError".into()),
                Some("ScalarError") => {
                    Some("char char.FromInt(int value) throws ScalarError".into())
                }
                _ => None,
            };
        }
    }
}

impl Checker<'_, '_> {
    pub(super) fn handled_operand(&mut self, e: &Expr) -> (Value, Option<Ty>) {
        if let ExprKind::Call(callee, args) = &e.kind {
            let v = self.call(e.span, callee, args);
            self.facts.types.insert(e.span, v.ty.clone());
            (v, self.facts.throws.get(&e.span).cloned())
        } else {
            (self.expr(e), None)
        }
    }

    fn failure(
        &self,
        code: &'static str,
        span: Span,
        actual: &Ty,
        message: impl Into<String>,
    ) -> Diagnostic {
        let mut d = Diagnostic::new(code, span, message);
        d.actual_type = Some(actual.to_string());
        if let Some(r) = &self.function.throws {
            d.expected_type = Some(r.ty.to_string());
            d = d.related(r.span, "expected_error");
            if let Some((owner, types)) = generic::parts(&r.ty)
                && let Some(en) = self.symbols.enums.get(owner)
            {
                for v in &en.variants {
                    if v.payload
                        .as_ref()
                        .and_then(|p| generic::substitute(&p.ty, &en.type_params, types))
                        .as_ref()
                        == Some(actual)
                    {
                        d.candidates.push((
                            format!("{}.{}", display_name(owner), v.name.text),
                            v.name.span,
                        ));
                    }
                }
            }
        } else {
            d = d.related(self.function.name.span, "function_declaration");
        }
        d
    }

    pub(super) fn check_unhandled(&mut self, span: Span) {
        if let Some(actual) = self.facts.throws.get(&span) {
            let d = self
                .failure(
                    "E0801",
                    span,
                    actual,
                    format!("调用可能产生 {actual}，必须用 match 就地处理或显式传播"),
                )
                .related(self.call_sites[&span], "callee_declaration")
                .suggest("match_result", "分别处理 Ok 和 Err，保留原始错误");
            self.errors.push(d);
        }
    }

    pub(super) fn throw(&mut self, span: Span, expr: &Expr) {
        let v = self.expr_expected(expr, self.function.throws.as_ref().map(|t| &t.ty));
        if v.ty != Ty::Error && self.function.throws.as_ref().is_none_or(|r| r.ty != v.ty) {
            let message = match &self.function.throws {
                Some(r) => format!("throw 需要 {}，实际为 {}", r.ty, v.ty),
                None => format!("当前函数未声明 throws，不能抛出 {}", v.ty),
            };
            self.errors
                .push(self.failure("E0802", span, &v.ty, message));
        }
        self.cleanup_exit(span, "throw", 0, 0);
        self.flow.returned();
    }

    pub(super) fn propagate(
        &mut self,
        span: Span,
        operand: &Expr,
        mapping: Option<&Name>,
    ) -> Value {
        let (value, actual) = self.handled_operand(operand);
        let Some(actual) = actual else {
            if value.ty != Ty::Error {
                let mut d = if matches!(value.ty, Ty::Option(_)) {
                    Diagnostic::new("E1101", span, "? 只传播调用错误，不能传播可选值的缺失")
                } else {
                    Diagnostic::new("E0802", span, "? 只能用于声明了 throws 的调用")
                };
                if let Some(at) = self.call_sites.get(&operand.span) {
                    d = d.related(*at, "callee_declaration");
                }
                self.errors.push(d);
            }
            return Value::new(Ty::Error);
        };
        let expected = self.function.throws.as_ref().map(|r| &r.ty);
        let error = if let Some(target) = mapping {
            self.mapping_error(target, &actual, expected)
        } else if expected != Some(&actual) {
            let message = match expected {
                Some(t) => format!(
                    "当前函数声明 throws {t}，不能直接传播 {actual}，请显式选择 ?(错误类型.分支)"
                ),
                None => format!("当前函数没有错误出口，请用 match 就地处理 {actual}"),
            };
            Some(self.failure("E0802", span, &actual, message))
        } else {
            None
        };
        if let Some(d) = error {
            self.errors
                .push(d.related(self.call_sites[&operand.span], "callee_declaration"));
        }
        // The failure path leaves the function. Only success can reach the
        // next operation, with all argument transfers still in effect.
        let success = self.flow.block();
        let failure = self.flow.block();
        self.flow.branch(None, success, failure);
        self.flow.enter(failure);
        self.cleanup_exit(span, "propagate", 0, 0);
        self.flow.enter(success);
        value
    }

    fn mapping_error(
        &self,
        target: &Name,
        actual: &Ty,
        expected: Option<&Ty>,
    ) -> Option<Diagnostic> {
        let path = display_name(&target.text);
        let variant = target.text.rsplit_once('.').and_then(|(owner, name)| {
            let en = self.symbols.enums.get(owner)?;
            Some((owner, en, en.variants.iter().find(|v| v.name.text == name)?))
        });
        let mut d = self.failure(
            "E0803",
            target.span,
            actual,
            format!("不能用 {path} 映射 {actual}，目标必须是当前函数错误枚举的分支"),
        );
        if let Some((owner, en, v)) = variant {
            d = d.related(v.name.span, "mapping_variant");
            if let Some((n, types)) = expected.and_then(generic::parts)
                && n == owner
            {
                if let Some(payload) = &v.payload {
                    let Some(payload) = generic::substitute(&payload.ty, &en.type_params, types)
                    else {
                        return Some(
                            Diagnostic::new(
                                "E1003",
                                target.span,
                                "替换错误载荷后类型嵌套过深或展开过大",
                            )
                            .related(payload.span, "variant_payload"),
                        );
                    };
                    if &payload == actual {
                        return None;
                    }
                    d.expected_type = Some(payload.to_string());
                    d.message = format!("{path} 需要载荷 {payload}，实际错误类型为 {actual}");
                } else {
                    d.message = format!("{path} 没有载荷，无法保留 {actual}");
                }
            }
        }
        Some(d)
    }
}
