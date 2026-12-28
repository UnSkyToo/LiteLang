//! Taking a function's address and invoking a callback are distinct operations.
//! Only an actual invocation borrows the callback and has a failure edge.
use super::*;
use crate::facts::{Capture, lambda_name};

mod captures;
#[cfg(test)]
mod tests;

impl Checker<'_, '_> {
    pub(super) fn callback_value(&mut self, expr: &Expr, expected: Option<&Ty>) -> Option<Value> {
        if let ExprKind::Lambda(lambda) = &expr.kind {
            return Some(self.lambda(expr.span, lambda, expected));
        }
        let (name, refs) = calls::static_name(expr)?;
        if let Some(id) = self.index(name) {
            // Locals take precedence even if the outer declaration is callable.
            let Ty::Function(_) = &self.locals[id].value.ty else {
                return None;
            };
            if !refs.is_empty() {
                self.error("E1701", expr.span, "函数值不能再次指定类型实参");
                return Some(Value::new(Ty::Error));
            }
            let definition = self.locals[id].name.span;
            self.facts.resolved.insert(name.span, definition);
            return Some(self.read(name));
        }
        let &f = self.symbols.functions.get(name.text.as_str())?;
        self.facts.resolved.insert(name.span, f.name.span);
        if refs.is_empty() && !f.type_params.is_empty() {
            self.errors.push(
                Diagnostic::new(
                    "E1701",
                    expr.span,
                    "泛型函数作为值时需要显式指定全部类型实参",
                )
                .related(f.name.span, "function_declaration"),
            );
            return Some(Value::new(Ty::Error));
        }
        let before = self.errors.len();
        let Some(types) = self.function_arguments(expr.span, f, refs, &[]) else {
            return Some(Value::new(Ty::Error));
        };
        let mut substitute =
            |r: &TypeRef| self.instantiate(expr.span, &r.ty, &f.type_params, &types);
        let sig = FnType {
            mode: FnMode::Plain,
            params: f
                .params
                .iter()
                .map(|p| (p.mode, substitute(&p.ty)))
                .collect(),
            ret: substitute(&f.ret),
            throws: f.throws.as_ref().map(substitute),
        };
        for (p, (mode, ty)) in f.params.iter().zip(&sig.params) {
            if *mode == Mode::Mut
                && matches!(ty, Ty::ListView(_) | Ty::View)
                && matches!(p.ty.ty, Ty::Param(_))
            {
                self.errors.push(
                    Diagnostic::new("E1503", expr.span, "只读视图不能实例化为可写回调形参")
                        .related(p.ty.span, "borrow_parameter"),
                );
            }
        }
        if !types.is_empty() {
            self.facts.type_args.insert(expr.span, types);
        }
        if self.errors.len() == before {
            self.facts
                .function_values
                .insert(expr.span, f.name.text.clone());
        }
        Some(Value::new(Ty::Function(Box::new(sig))))
    }

    pub(super) fn indirect_call(&mut self, span: Span, callee: &Expr, args: &[Arg]) -> Value {
        // A direct invocation of a borrowed parameter does not copy its value.
        let (value, declaration) = if let ExprKind::Name(name) = &callee.kind
            && let Some(id) = self.index(name)
        {
            let declaration = self.locals[id].name.span;
            self.facts.resolved.insert(name.span, declaration);
            let value = self.read(name);
            self.facts.types.insert(callee.span, value.ty.clone());
            (value, declaration)
        } else {
            (self.expr(callee), callee.span)
        };
        let Ty::Function(sig) = value.ty else {
            if value.ty != Ty::Error {
                self.error(
                    "E0108",
                    callee.span,
                    format!("{} 不能作为函数调用", value.ty),
                );
            }
            self.independent_arguments(args);
            return Value::new(Ty::Error);
        };
        self.borrow(callee, sig.mode == FnMode::BorrowMut);
        self.arguments(span, args, sig.params.iter().map(|(mode, ty)| (*mode, ty)));
        for extra in args.iter().skip(sig.params.len()) {
            if !generic::needs_context(&extra.expr) {
                self.expr(&extra.expr);
            }
        }
        self.call_sites.insert(span, declaration);
        if let Some(error) = sig.throws {
            self.facts.throws.insert(span, error);
        }
        self.facts.indirect.insert(span);
        Value::new(sig.ret)
    }

    fn lambda(&mut self, site: Span, lambda: &Lambda, expected: Option<&Ty>) -> Value {
        let target = match expected {
            Some(Ty::Function(sig)) => Some(sig.as_ref()),
            _ => None,
        };
        let mode = if lambda.captures.is_empty() {
            FnMode::Plain
        } else if lambda.captures.iter().any(|p| p.mode == Mode::Mut) {
            FnMode::BorrowMut
        } else {
            FnMode::Borrow
        };
        let captures = self.capture_list(site, lambda, target);
        let Some(target) = target else {
            if mode == FnMode::Plain && expected != Some(&Ty::Error) {
                self.error(
                    "E1701",
                    site,
                    "Lambda 需要明确的目标函数签名，请标注函数类型",
                );
            }
            // Do not infer a signature from later uses. A recovery body
            // still checks constants and unrelated names under the lambda's
            // own control boundary. No function address can be taken.
            let unresolved = FnType {
                mode,
                params: lambda.params.iter().map(|p| (p.mode, Ty::Error)).collect(),
                ret: Ty::Error,
                throws: None,
            };
            let f = self.lambda_function(site, lambda, &unresolved);
            self.check_lambda(&f, &captures, lambda, false);
            self.facts.captures.insert(site, captures);
            return Value::new(Ty::Error);
        };
        let f = self.lambda_function(site, lambda, target);
        let writable =
            target.mode == FnMode::BorrowMut && self.function.name.span != self.function.span;
        self.check_lambda(&f, &captures, lambda, writable);
        if !f.type_params.is_empty() {
            self.facts.type_args.insert(
                site,
                f.type_params
                    .iter()
                    .map(|p| Ty::Param(p.text.clone()))
                    .collect(),
            );
        }
        self.facts.function_values.insert(site, f.name.text.clone());
        self.facts.captures.insert(site, captures);
        self.facts.lambdas.insert(site, f);
        Value::new(Ty::Function(Box::new(FnType {
            mode,
            ..target.clone()
        })))
    }

    fn lambda_function(&mut self, site: Span, lambda: &Lambda, target: &FnType) -> Function {
        if lambda.params.len() != target.params.len() {
            self.error(
                "E1701",
                site,
                format!(
                    "目标签名 {target} 需要 {} 个形参，Lambda 声明了 {} 个",
                    target.params.len(),
                    lambda.params.len()
                ),
            );
        }
        let params = lambda
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (mode, ty) = target.params.get(i).cloned().unwrap_or((p.mode, Ty::Error));
                if mode != p.mode {
                    self.error(
                        "E1701",
                        p.span,
                        format!("Lambda 形参 {} 的传入模式与 {target} 不符", p.name.text),
                    );
                }
                Param {
                    name: p.name.clone(),
                    mode,
                    ty: TypeRef { ty, span: p.span },
                }
            })
            .collect();
        let body = match &lambda.body {
            LambdaBody::Block(body, _) => body.clone(),
            LambdaBody::Expr(e) => vec![Stmt {
                span: e.span,
                kind: if target.ret == Ty::Void {
                    StmtKind::Expr(e.clone())
                } else {
                    StmtKind::Return(Some(e.clone()))
                },
            }],
        };
        Function {
            name: Name {
                text: lambda_name(site),
                span: site,
            },
            span: site,
            public: false,
            external: false,
            mutable: false,
            type_params: self.symbols.params.iter().copied().cloned().collect(),
            borrowed: self.symbols.borrowed.iter().copied().cloned().collect(),
            constraints: self.symbols.constraints.iter().copied().cloned().collect(),
            error_params: vec![],
            params,
            ret: TypeRef {
                ty: target.ret.clone(),
                span: site,
            },
            throws: target.throws.clone().map(|ty| TypeRef { ty, span: site }),
            body,
        }
    }

    fn check_lambda(
        &mut self,
        f: &Function,
        captures: &[Capture],
        lambda: &Lambda,
        writable: bool,
    ) {
        // Type parameters and constraints remain in scope. Control transfers,
        // move states, local slots and loans belong to this invocation only.
        let mut child = Checker {
            symbols: self.symbols,
            facts: self.facts,
            errors: self.errors,
            function: f,
            function_name: f.name.text.clone(),
            locals: vec![],
            scope: 0,
            flow: Flow::new(),
            loops: Default::default(),
            loans: vec![],
            yields: vec![],
            call_sites: HashMap::new(),
            extra: Default::default(),
        };
        let blocked = child.capture_scope(&self.locals, captures, writable);
        child.scope = child.locals.len();
        for p in &f.params {
            if p.name.text == "_" {
                continue;
            }
            if reserved(&p.name.text) {
                child.error("E0101", p.name.span, "Lambda 形参不能重定义内置名称");
            } else if let Some(t) = child.symbols.params.iter().find(|t| t.text == p.name.text) {
                child.errors.push(
                    Diagnostic::new("E0101", p.name.span, "形参名与类型参数重复")
                        .related(t.span, "type_parameter"),
                );
            } else if let Some(id) = child.index(&p.name) {
                let shadow = id < child.scope;
                child.errors.push(
                    Diagnostic::new(
                        if shadow { "E1401" } else { "E0101" },
                        p.name.span,
                        if shadow {
                            "Lambda 形参不能遮蔽外层绑定"
                        } else {
                            "Lambda 形参重复"
                        },
                    )
                    .related(child.locals[id].name.span, "previous_declaration"),
                );
                if !shadow {
                    continue;
                }
            }
            let v = child.callback_binding(&p.ty.ty, p.name.span);
            child.push(
                &p.name,
                v,
                p.mode != Mode::Read,
                false,
                p.mode == Mode::Move,
            );
        }
        let first_error = child.errors.len();
        if f.ret.ty == Ty::Void
            && let LambdaBody::Expr(e) = &lambda.body
        {
            let value = child.expr_expected(e, Some(&Ty::Void));
            child.expect(e.span, &Ty::Void, &value);
        } else {
            child.statements(&f.body);
        }
        // Recovery bindings remain read-only and non-owning. A denial caused
        // by that recovery policy is already explained by the capture error.
        child
            .errors
            .extract_if(first_error.., |d| {
                matches!(d.code, "E0201" | "E0202" | "E0203" | "E0404")
                    && d.related
                        .first()
                        .is_some_and(|(at, _)| blocked.contains(at))
            })
            .for_each(drop);
        for d in &mut child.errors[first_error..] {
            if matches!(d.code, "E0201" | "E0202" | "E0203" | "E0404")
                && let Some(c) = captures
                    .iter()
                    .find(|c| d.related.iter().any(|(at, _)| *at == c.definition))
            {
                d.related.push((c.name.span, "capture".into()));
            }
        }
        child.cleanup_exit(f.span, "fallthrough", 0, 0);
        let start = child.facts.accesses.len();
        child.flow.summarize(&child.function_name, child.facts);
        // The flow slots for external places start live. There is only one
        // initialization of each binding, in the declaring body.
        child
            .facts
            .accesses
            .extract_if(start.., |a| {
                a.action == "initialize" && a.definition.start < f.span.start
            })
            .for_each(drop);
        if child.flow.check(child.errors) && f.ret.ty != Ty::Void && f.ret.ty != Ty::Error {
            child.error(
                "E0107",
                f.name.span,
                format!("Lambda 存在未返回 {} 的路径", f.ret.ty),
            );
        }
    }

    fn callback_binding(&self, ty: &Ty, site: Span) -> Value {
        let mut value = Value::new(ty.clone());
        if matches!(ty, Ty::View | Ty::ListView(_)) {
            value.origin = Some(ViewOrigin {
                required: self.locals.len() + 1,
                source: site,
                borrow: site,
            });
        }
        value
    }
}
