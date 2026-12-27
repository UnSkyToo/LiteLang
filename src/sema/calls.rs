use super::body::root_name;
use super::*;

impl Checker<'_, '_> {
    pub(super) fn call(&mut self, span: Span, callee: &Expr, args: &[Arg]) -> Value {
        // Earlier arguments and the receiver stay borrowed while evaluating
        // later arguments. A nested call releases only its own loans.
        let mark = self.loans.len();
        let value = match &callee.kind {
            ExprKind::Name(n) => match n.text.as_str() {
                "print" => {
                    self.facts
                        .io
                        .entry(self.function_name.clone())
                        .or_insert_with(|| vec!["stdout".into()]);
                    self.arguments(span, args, [(Mode::Read, &Ty::String)]);
                    Value::new(Ty::Void)
                }
                "StringBuilder" => {
                    self.arity(span, 0, args.len());
                    Value::new(Ty::Builder)
                }
                name if self.index(n).is_some() => {
                    self.error("E0108", n.span, format!("变量 {name} 不能作为函数调用"));
                    Value::new(Ty::Error)
                }
                name if self.symbols.types.contains_key(name) => {
                    self.construct(span, n, args, false)
                }
                name => {
                    if let Some(&f) = self.symbols.functions.get(name) {
                        self.user_call(span, name.to_owned(), f, args)
                    } else {
                        self.error(
                            "E0103",
                            n.span,
                            format!("找不到函数或类型 {}", display_name(name)),
                        );
                        Value::new(Ty::Error)
                    }
                }
            },
            ExprKind::Member(base, method) => self.method(span, base, method, args),
            _ => {
                self.error("E0108", callee.span, "此表达式不可调用");
                Value::new(Ty::Error)
            }
        };
        self.loans.truncate(mark);
        value
    }

    fn method(&mut self, span: Span, base: &Expr, method: &Name, args: &[Arg]) -> Value {
        let name = method.text.as_str();
        if let Some(en) = self.enum_base(base) {
            return self.variant(en, method, Some(args), span);
        }
        if let ExprKind::Name(n) = &base.kind
            && matches!(n.text.as_str(), "byte" | "char")
        {
            if name != "FromInt" {
                self.error(
                    "E0108",
                    method.span,
                    format!("{} 没有静态方法 {name}", n.text),
                );
                return Value::new(Ty::Error);
            }
            let (ty, error) = if n.text == "byte" {
                (Ty::Byte, "ByteError")
            } else {
                (Ty::Char, "ScalarError")
            };
            self.arguments(span, args, [(Mode::Read, &Ty::Int)]);
            self.facts.throws.insert(span, Ty::Named(error.into()));
            self.call_sites.insert(span, method.span);
            return Value::new(ty);
        }
        if matches!(&base.kind, ExprKind::Name(n) if n.text == "string") {
            if name == "From" {
                self.arguments(span, args, [(Mode::Move, &Ty::Builder)]);
                return Value::new(Ty::String);
            }
            self.error("E0108", method.span, format!("string 没有静态方法 {name}"));
            return Value::new(Ty::Error);
        }
        let receiver = self.expr(base);
        match &receiver.ty {
            Ty::Byte | Ty::Char if name == "ToInt" => {
                self.arity(span, 0, args.len());
                return Value {
                    constant: receiver.constant,
                    ..Value::new(Ty::Int)
                };
            }
            Ty::String | Ty::View => return self.text_method(span, base, &receiver, method, args),
            Ty::Builder if name == "ViewBytes" => {
                self.error(
                    "E0901",
                    base.span,
                    "不能借用构建器缓冲区，请先用 string.From(move ...) 取得字符串并绑定到 let",
                );
                return Value::new(Ty::Error);
            }
            Ty::Builder if matches!(name, "Append" | "AppendChar") => {
                self.writable(base, &receiver, false);
                self.borrow(base, true);
                let ty = if name == "AppendChar" {
                    Ty::Char
                } else {
                    Ty::String
                };
                self.arguments(span, args, [(Mode::Read, &ty)]);
                return Value::new(Ty::Void);
            }
            Ty::Shared(..) | Ty::Named(_) if receiver.shared_path => {
                self.error(
                    "E0405",
                    base.span,
                    "共享路径只允许字段访问，不能调用用户方法",
                );
                return Value::new(Ty::Error);
            }
            Ty::Named(owner) => {
                if let Some(ty) = self.symbols.types.get(owner.as_str())
                    && let Some(f) = ty.methods.iter().find(|f| f.name.text == name)
                {
                    if f.mutable {
                        self.writable(base, &receiver, false);
                    }
                    self.borrow(base, f.mutable);
                    return self.user_call(span, format!("{owner}.{name}"), f, args);
                }
            }
            Ty::Error => return Value::new(Ty::Error),
            _ => {}
        }
        self.error(
            "E0108",
            method.span,
            format!("{} 没有方法 {name}", receiver.ty),
        );
        Value::new(Ty::Error)
    }

    fn user_call(&mut self, span: Span, name: String, f: &Function, args: &[Arg]) -> Value {
        self.arguments(span, args, f.params.iter().map(|p| (p.mode, &p.ty.ty)));
        self.call_sites.insert(span, f.name.span);
        if let Some(error) = &f.throws {
            self.facts.throws.insert(span, error.ty.clone());
        }
        self.flow.record(Op::Call(name, span));
        Value::new(f.ret.ty.clone())
    }

    pub(super) fn construct(
        &mut self,
        span: Span,
        name: &Name,
        args: &[Arg],
        shared: bool,
    ) -> Value {
        let Some(&ty) = self.symbols.types.get(name.text.as_str()) else {
            self.error(
                "E0103",
                name.span,
                format!("找不到类型 {}", display_name(&name.text)),
            );
            return Value::new(Ty::Error);
        };
        let result = if shared {
            if !ty.mutable {
                self.error("E0402", name.span, "shared 只支持用户声明的 mutable type");
            }
            Ty::Shared(name.text.clone(), false)
        } else {
            if shared_only(ty) {
                self.error(
                    "E0402",
                    name.span,
                    format!(
                        "{} 含共享字段，必须用 shared 构造",
                        display_name(&name.text)
                    ),
                );
            }
            Ty::Named(name.text.clone())
        };
        self.arity(span, ty.fields.len(), args.len());
        for (arg, field) in args.iter().zip(&ty.fields) {
            if arg.mode != Mode::Read {
                self.error(
                    "E0206",
                    arg.span,
                    "构造字段按值初始化，不能标注 mut 或 move",
                );
            }
            let value = self.expr(&arg.expr);
            self.expect(arg.expr.span, &field.ty.ty, &value);
            if field.mutable && matches!(field.ty.ty, Ty::Shared(..)) {
                self.require_handle_write(&arg.expr, &value);
            }
        }
        if shared {
            self.flow.record(Op::Shared(name.text.clone(), span));
        }
        Value::new(result)
    }

    pub(super) fn arity(&mut self, span: Span, expected: usize, actual: usize) {
        if expected != actual {
            self.error(
                "E0109",
                span,
                format!("需要 {expected} 个实参，实际为 {actual} 个"),
            );
        }
    }

    pub(super) fn arguments<'p, P>(&mut self, span: Span, args: &[Arg], params: P)
    where
        P: IntoIterator<Item = (Mode, &'p Ty)>,
        P::IntoIter: ExactSizeIterator,
    {
        let params = params.into_iter();
        self.arity(span, params.len(), args.len());
        for (arg, (mode, ty)) in args.iter().zip(params) {
            self.argument(arg, mode, ty);
        }
    }
    pub(super) fn argument(&mut self, arg: &Arg, mode: Mode, ty: &Ty) -> Value {
        let expr = &arg.expr;
        let value = self.expr(expr);
        if mode == Mode::Mut && value.ty == Ty::Byte && ty == &Ty::Int {
            self.errors
                .push(mismatch("E0104", expr.span, ty, &value.ty).suggest(
                    "exact_type",
                    "可写借用必须使用原类型，不能把 byte 作为 mut int 传入",
                ));
        } else {
            self.expect(expr.span, ty, &value);
        }
        if mode != arg.mode {
            let expected = match mode {
                Mode::Read => "普通实参，去掉 mut 或 move",
                Mode::Mut => "显式 mut 实参",
                Mode::Move => "显式 move 实参",
            };
            self.error("E0206", arg.span, format!("此处需要{expected}"));
            return value;
        }
        if value.ty == Ty::Error {
            return value;
        }
        match mode {
            Mode::Read => self.borrow(expr, false),
            Mode::Mut => {
                if value.shared_path {
                    self.error("E0405", expr.span, "不能将共享路径作为 mut 实参");
                } else if !matches!(expr.kind, ExprKind::Name(_)) {
                    self.error(
                        "E0206",
                        expr.span,
                        "mut 实参必须是可写局部变量或可转借的参数",
                    );
                } else {
                    self.writable(expr, &value, true);
                    self.borrow(expr, true);
                }
            }
            Mode::Move => {
                if let ExprKind::Name(n) = &expr.kind
                    && let Some(id) = self.index(n)
                    && value.ty == Ty::Builder
                    && self.locals[id].owned
                {
                    // The owner is gone, not on loan. Future reads should
                    // point directly to the transfer, even in this call.
                    self.flow.record(Op::Move(self.locals[id].slot, n.span));
                } else {
                    self.error(
                        "E0203",
                        expr.span,
                        "只能移交整个独占构建器，借用参数不能移交",
                    );
                }
            }
        }
        value
    }

    pub(super) fn borrow(&mut self, expr: &Expr, write: bool) {
        let Some(name) = root_name(expr) else { return };
        let Some(id) = self.index(name) else { return };
        if let Some(first) = self.loans.iter().find(|l| l.local == id) {
            // A prior write was already diagnosed when evaluating the name.
            if first.write {
                return;
            }
            if write {
                self.errors.push(
                    Diagnostic::new(
                        "E0204",
                        name.span,
                        format!("不能在同一次调用中读写 {}", name.text),
                    )
                    .related(first.span, "previous_borrow"),
                );
                return;
            }
        }
        self.loans.push(Loan {
            local: id,
            write,
            span: name.span,
        });
    }

    pub(super) fn writable(&mut self, expr: &Expr, value: &Value, argument: bool) {
        let Some(root) = root_name(expr) else {
            self.error("E0202", expr.span, "需要可写的变量或字段路径");
            return;
        };
        if let Some(at) = value.readonly {
            let name = &root.text;
            if argument {
                let mut error = Diagnostic::new(
                    "E0201",
                    root.span,
                    format!("不能将只读绑定 {name} 作为 mut 实参"),
                )
                .related(at, "readonly_binding");
                if name == "this" {
                    error = error.suggest(
                        "allow_mutation",
                        "将方法声明为 mut 会要求调用方提供可写接收者",
                    );
                } else if self.index(root).is_some_and(|id| self.locals[id].owned) {
                    error = error.suggest("allow_mutation", "将声明改为 var 会放开写权限");
                } else {
                    error = error.suggest("allow_mutation", "声明 mut 借用会要求调用方授予写权限");
                }
                if value.ty != Ty::Builder {
                    error = error.suggest(
                        "copy_value",
                        format!("修改局部副本，原绑定 {name} 的值保持不变"),
                    );
                }
                self.errors.push(error);
            } else {
                let code = if value.shared_path { "E0404" } else { "E0202" };
                let binding = self
                    .index(root)
                    .is_some_and(|id| self.locals[id].value.readonly == Some(at));
                let (reason, message) = if !binding {
                    ("readonly_field", format!("不能通过 {name} 的只读字段写入"))
                } else if name == "this" {
                    ("readonly_receiver", "当前方法的接收者 this 只读".into())
                } else if value.shared_path {
                    (
                        "readonly_binding",
                        format!("不能通过只读共享句柄 {name} 写入"),
                    )
                } else {
                    ("readonly_binding", format!("不能通过只读绑定 {name} 写入"))
                };
                self.errors
                    .push(Diagnostic::new(code, expr.span, message).related(at, reason));
            }
        }
    }
}
