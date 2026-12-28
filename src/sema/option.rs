//! Ordinary option construction and short-circuiting. Failure propagation
//! is checked separately, even when a call returns an optional success value.
use super::*;
use crate::diag::Fix;

impl Checker<'_, '_> {
    pub(super) fn none(&mut self, span: Span, expected: Option<&Ty>) -> Value {
        let Some(ty @ Ty::Option(_)) = expected else {
            if expected != Some(&Ty::Error) {
                self.error(
                    "E1101",
                    span,
                    "None 需要已知的可选类型，请用 Option<T>.None 指明类型",
                );
            }
            return Value::new(Ty::Error);
        };
        Value {
            constant: Some(Constant::Present(false)),
            ..Value::new(ty.clone())
        }
    }

    pub(super) fn some(&mut self, span: Span, args: &[Arg], expected: Option<&Ty>) -> Value {
        self.arity(span, 1, args.len());
        let Some(arg) = args.first() else {
            return Value::new(Ty::Error);
        };
        let inner = if let Some(Ty::Option(t)) = expected {
            self.argument(arg, Mode::Read, t);
            t.clone()
        } else {
            if arg.mode != Mode::Read {
                self.error("E0206", arg.span, "Some 需要普通值实参");
            }
            let value = self.expr(&arg.expr);
            if !self
                .symbols
                .constraint(&value.ty, arg.expr.span, self.errors)
            {
                return Value::new(Ty::Error);
            }
            Box::new(value.ty)
        };
        Value {
            constant: Some(Constant::Present(true)),
            ..Value::new(Ty::Option(inner))
        }
    }

    pub(super) fn variant(
        &mut self,
        base: &Expr,
        member: &Name,
        args: Option<&[Arg]>,
        span: Span,
    ) -> Option<Value> {
        let (n, refs) = calls::static_name(base)?;
        if self.index(n).is_some() {
            return None;
        }
        let name = n.text.as_str();
        if name == "Option" {
            let Some(types) = self.type_arguments(base.span, 1, refs) else {
                return Some(Value::new(Ty::Error));
            };
            let ty = Ty::applied(name, types);
            return Some(match (member.text.as_str(), args) {
                ("Some", Some(args)) => self.some(span, args, Some(&ty)),
                ("None", None) => self.none(span, Some(&ty)),
                _ => {
                    self.error(
                        "E1101",
                        member.span,
                        "可选值请用 Option<T>.Some(value) 或 Option<T>.None",
                    );
                    Value::new(Ty::Error)
                }
            });
        }
        let en = self.symbols.enums.get(name)?;
        let Some(types) = self.type_arguments(base.span, en.type_params.len(), refs) else {
            return Some(Value::new(Ty::Error));
        };
        if !self.symbols.check_bounds(
            &en.type_params,
            &en.constraints,
            &types,
            base.span,
            self.errors,
        ) {
            return Some(Value::new(Ty::Error));
        }
        let Some(v) = en.variants.iter().find(|v| v.name.text == member.text) else {
            self.errors.push(
                Diagnostic::new(
                    "E0108",
                    member.span,
                    format!("{} 没有分支 {}", display_name(name), member.text),
                )
                .related(en.name.span, "enum_declaration"),
            );
            return Some(Value::new(Ty::Error));
        };
        match (&v.payload, args) {
            (Some(r), Some(args)) => {
                let payload = self.instantiate(span, &r.ty, &en.type_params, &types);
                self.arguments(span, args, [(Mode::Read, &payload)]);
            }
            (None, None) => {}
            _ => {
                let msg = if v.payload.is_some() {
                    "此分支需要一个载荷"
                } else {
                    "无载荷分支不使用括号"
                };
                self.errors.push(
                    Diagnostic::new("E0109", span, msg).related(v.name.span, "variant_declaration"),
                );
            }
        }
        Some(Value::new(generic::applied(name, types)))
    }

    pub(super) fn coalesce(&mut self, value: Value, span: Span, fallback: &Expr) -> Value {
        let Ty::Option(t) = value.ty else {
            if value.ty != Ty::Error {
                self.error("E1101", span, "?? 左侧必须是普通可选值");
            }
            self.expr(fallback);
            return Value::new(Ty::Error);
        };
        let done = self.flow.block();
        let missing = self.flow.block();
        self.flow.branch(present(&value.constant), done, missing);
        self.flow.enter(missing);
        let v = self.expr_expected(fallback, Some(&t));
        self.expect(fallback.span, &t, &v);
        self.flow.jump(done);
        self.flow.enter(done);
        Value::new(*t)
    }

    pub(super) fn optional(
        &mut self,
        span: Span,
        base: &Expr,
        member: &Name,
        args: Option<&[Arg]>,
    ) -> Value {
        let before = self.errors.len();
        let (receiver, throws) = self.handled_operand(base);
        if throws.is_some() {
            if matches!(receiver.ty, Ty::Option(_)) {
                self.check_unhandled(base.span);
            } else {
                self.legacy_access(span, base, receiver, member, args, before);
            }
            return Value::new(Ty::Error);
        }
        let Ty::Option(inner) = receiver.ty else {
            if receiver.ty != Ty::Error {
                self.error("E1101", base.span, "?. 需要普通可选值作为接收者");
            }
            return Value::new(Ty::Error);
        };
        // Check the substituted result below. A generic method's formal
        // parameter can have the same spelling as a borrow in the caller.
        let method = match inner.as_ref() {
            Ty::Param(p) => self.symbols.contract(p, &member.text).map(|(_, f)| f),
            other => generic::parts(other)
                .and_then(|(name, _)| self.symbols.types.get(name))
                .and_then(|t| t.methods.iter().find(|m| m.name.text == member.text)),
        };
        if args.is_some()
            && let Some(f) = method
            && (f.mutable || f.throws.is_some() || f.ret.ty == Ty::Void)
        {
            if !matches!(*inner, Ty::Param(_)) {
                self.access_member(member, &f.name, f.public);
            }
            self.errors.push(
                Diagnostic::new(
                    "E1101",
                    member.span,
                    "?. 只允许不抛错、返回普通值的只读方法，请用 if let 显式处理",
                )
                .related(f.name.span, "callee_declaration"),
            );
            return Value::new(Ty::Error);
        }
        let success = self.flow.block();
        let done = self.flow.block();
        self.flow.branch(present(&receiver.constant), success, done);
        self.flow.enter(success);
        let result = self.project(span, base, Value::new(*inner), member, args);
        self.flow.jump(done);
        self.flow.enter(done);
        match result.ty {
            Ty::Error | Ty::Option(_) => Value::new(result.ty),
            ty if self.symbols.storable(&ty) => Value::new(Ty::Option(Box::new(ty))),
            _ => {
                self.error("E1101", member.span, "?. 的结果必须可以存入普通可选值");
                Value::new(Ty::Error)
            }
        }
    }

    fn project(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: Value,
        member: &Name,
        args: Option<&[Arg]>,
    ) -> Value {
        match args {
            Some(args) => self.instance_method(span, base, &receiver, member, args),
            None => self.field(receiver, member),
        }
    }

    // This is a diagnostic, never a silent reinterpretation of `?.`. Only
    // adjacent tokens prove the exact '?' offset without reading source.
    fn legacy_access(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: Value,
        member: &Name,
        args: Option<&[Arg]>,
        before: usize,
    ) {
        let call = base.span;
        let error = self.facts.throws[&call].clone();
        let mut d = Diagnostic::new(
            "E1102",
            span,
            "?. 表示可选访问，传播调用错误后访问成员需要给传播表达式加括号",
        )
        .related(self.call_sites[&call], "callee_declaration");
        d.actual_type = Some(error.to_string());
        let expected = self.function.throws.as_ref();
        d.expected_type = expected.map(|t| t.ty.to_string());
        if expected.is_some_and(|t| t.ty == error)
            && self.errors.len() == before
            && call.context == 0
            && member.span.start == call.end + 2
            && member.span.end > member.span.start
            && error != Ty::Error
            && self.symbols.storable(&receiver.ty)
            && matches!(&base.kind,ExprKind::Call(callee,_) if matches!(callee.kind, ExprKind::Name(_) | ExprKind::Member(..)))
        {
            let result = self.project(span, base, receiver, member, args);
            if result.ty != Ty::Error
                && self.errors.len() == before
                && !self.facts.throws.contains_key(&span)
                // Recovered expression gaps can already have a parser
                // diagnostic and therefore produce no additional error here.
                && !self.facts.types.iter().any(|(site, ty)| {
                    *ty == Ty::Error && site.file == span.file && site.start >= span.start && site.end <= span.end
                })
            {
                let end = call.end + 1;
                d.fixes.push(Fix {
                    title: "给原有错误传播加括号，成功后再读取成员".into(),
                    applicability: "automatic",
                    effects: vec!["preserve_propagation".into()],
                    edits: vec![
                        (Span::at(call.file, call.start, call.start), "(".into()),
                        (Span::at(call.file, end, end), ")".into()),
                    ],
                });
            }
        }
        self.errors.push(d);
    }
}

fn present(c: &Option<Constant>) -> Option<bool> {
    match c {
        Some(Constant::Present(v)) => Some(*v),
        _ => None,
    }
}
