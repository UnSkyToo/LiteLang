use super::*;

impl Checker<'_, '_> {
    // Preserve distinct paths when a short-circuit expression controls a
    // branch. Only the paths which actually evaluate the RHS can move a value.
    pub(super) fn condition(&mut self, expr: &Expr, yes: BlockId, no: BlockId) {
        match &expr.kind {
            ExprKind::Unary(UnOp::Not, arg) => self.condition(arg, no, yes),
            ExprKind::Binary(BinOp::And, a, b) => {
                let rhs = self.flow.block();
                self.condition(a, rhs, no);
                self.flow.enter(rhs);
                self.condition(b, yes, no);
            }
            ExprKind::Binary(BinOp::Or, a, b) => {
                let rhs = self.flow.block();
                self.condition(a, yes, rhs);
                self.flow.enter(rhs);
                self.condition(b, yes, no);
            }
            _ => {
                let value = self.expr(expr);
                self.expect(expr.span, &Ty::Bool, &value);
                self.flow.branch(value.boolean(), yes, no);
                return;
            }
        }
        self.facts.types.insert(expr.span, Ty::Bool);
    }

    pub(super) fn expr(&mut self, expr: &Expr) -> Value {
        use ExprKind::*;
        let span = expr.span;
        let value = match &expr.kind {
            Byte(b) => Value {
                constant: Some(Constant::Int(i32::from(*b))),
                ..Value::new(Ty::Byte)
            },
            Char(c) => Value {
                constant: Some(Constant::Int(*c as i32)),
                ..Value::new(Ty::Char)
            },
            Block(b) => self.block_expr(span, b),
            Match(subject, arms) => self.match_expr(span, subject, arms),
            Try(operand, mapping) => self.propagate(span, operand, mapping.as_ref()),
            Int(n) => self.checked_int(span, i32::try_from(*n).ok()),
            Bool(b) => Value {
                constant: Some(Constant::Bool(*b)),
                ..Value::new(Ty::Bool)
            },
            String(s) => Value {
                constant: Some(Constant::Text(s.as_str().into())),
                ..Value::new(Ty::String)
            },
            Interpolate(parts) => {
                let mut folded = Some(std::string::String::new());
                for part in parts {
                    let v = self.expr(part);
                    if !matches!(
                        v.ty,
                        Ty::Int | Ty::Byte | Ty::Char | Ty::Bool | Ty::String | Ty::Error
                    ) {
                        self.error(
                            "E0104",
                            part.span,
                            format!(
                                "插值只接受 int、byte、char、bool 或 string，实际为 {}",
                                v.ty
                            ),
                        );
                    }
                    if let Some(text) = &mut folded {
                        match (&v.ty, v.constant) {
                            (Ty::Char, Some(Constant::Int(n)))
                                if let Some(ch) = char::from_u32(n as u32) =>
                            {
                                text.push(ch)
                            }
                            (Ty::Int | Ty::Byte, Some(Constant::Int(n))) => {
                                text.push_str(&n.to_string())
                            }
                            (Ty::Bool, Some(Constant::Bool(b))) => {
                                text.push_str(if b { "true" } else { "false" })
                            }
                            (Ty::String, Some(Constant::Text(s)))
                                if text.len() + s.len() <= text::FOLD_LIMIT =>
                            {
                                text.push_str(&s)
                            }
                            _ => folded = None,
                        }
                    }
                }
                Value {
                    constant: folded.map(|s| Constant::Text(s.into())),
                    ..Value::new(Ty::String)
                }
            }
            Null => Value::new(Ty::Null),
            Name(n) => self.read(n),
            Unary(UnOp::Neg, arg) if matches!(arg.kind, Int(2147483648)) => {
                self.facts.types.insert(arg.span, Ty::Int);
                self.checked_int(span, Some(i32::MIN))
            }
            Unary(op, arg) => {
                let value = self.expr(arg);
                let ty = if *op == UnOp::Neg { Ty::Int } else { Ty::Bool };
                self.expect(arg.span, &ty, &value);
                match (op, value.constant) {
                    (UnOp::Neg, Some(Constant::Int(i))) => self.checked_int(span, i.checked_neg()),
                    (UnOp::Not, Some(Constant::Bool(b))) => Value {
                        constant: Some(Constant::Bool(!b)),
                        ..Value::new(ty)
                    },
                    _ => Value::new(ty),
                }
            }
            Binary(op, left, right) => self.binary(span, *op, left, right),
            Member(base, field) if let Some(en) = self.enum_base(base) => {
                self.variant(en, field, None, span)
            }
            Member(base, field) => {
                let value = self.expr(base);
                self.field(value, field)
            }
            Call(callee, args) => {
                let v = self.call(span, callee, args);
                if self.facts.throws.contains_key(&span) {
                    self.check_unhandled(span);
                    Value::new(Ty::Error)
                } else {
                    v
                }
            }
            Shared(name, args) => self.construct(span, name, args, true),
            With(base, fields) => self.with(base, fields),
        };
        self.facts.types.insert(span, value.ty.clone());
        value
    }

    fn field(&mut self, base: Value, field: &Name) -> Value {
        match &base.ty {
            Ty::Named(name) | Ty::Shared(name, false) => {
                if let Some(ty) = self.symbols.types.get(name.as_str())
                    && let Some(f) = ty.fields.iter().find(|f| f.name.text == field.text)
                {
                    return Value {
                        readonly: base
                            .readonly
                            .or_else(|| (!f.mutable).then_some(f.name.span)),
                        shared_path: base.shared_path,
                        ..Value::new(f.ty.ty.clone())
                    };
                }
            }
            Ty::Shared(_, true) => {
                self.error(
                    "E0403",
                    field.span,
                    "可空句柄需要先用 if let 取得非空只读视图",
                );
                return Value::new(Ty::Error);
            }
            Ty::Char if field.text == "Utf8Length" => {
                return Value {
                    constant: base
                        .int()
                        .and_then(|c| char::from_u32(c as u32))
                        .map(|c| Constant::Int(c.len_utf8() as i32)),
                    readonly: Some(field.span),
                    shared_path: base.shared_path,
                    ..Value::new(Ty::Int)
                };
            }
            Ty::String | Ty::View if field.text == "ByteLength" => {
                return Value {
                    constant: base.byte_length().map(Constant::Int),
                    readonly: Some(field.span),
                    shared_path: base.shared_path,
                    ..Value::new(Ty::Int)
                };
            }
            Ty::String if field.text == "Length" => {
                self.errors.push(
                    Diagnostic::new("E0108", field.span, "string.Length 未指定长度单位")
                        .suggest("byte_length", "使用 ByteLength 获取 UTF-8 字节数")
                        .suggest("rune_count", "使用 RuneCount() 扫描并统计 Unicode 标量值"),
                );
                return Value::new(Ty::Error);
            }
            Ty::Error => return Value::new(Ty::Error),
            _ => {}
        }
        self.error(
            "E0108",
            field.span,
            format!("{} 没有字段 {}", base.ty, field.text),
        );
        Value::new(Ty::Error)
    }

    fn with(&mut self, base: &Expr, fields: &[(Name, Expr)]) -> Value {
        let original = self.expr(base);
        let ty = match &original.ty {
            Ty::Named(t)
                if let Some(&decl) = self.symbols.types.get(t.as_str())
                    && !decl.mutable =>
            {
                decl
            }
            _ => {
                if original.ty != Ty::Error {
                    self.error("E0108", base.span, "with 只适用于不可变用户类型");
                }
                return Value::new(Ty::Error);
            }
        };
        let mut seen = HashMap::new();
        for (name, expr) in fields {
            if let Some(at) = seen.insert(&name.text, name.span) {
                self.errors.push(
                    Diagnostic::new("E0101", name.span, format!("重复替换字段 {}", name.text))
                        .related(at, "previous_field"),
                );
            }
            let value = self.expr(expr);
            if let Some(field) = ty.fields.iter().find(|f| f.name.text == name.text) {
                self.expect(expr.span, &field.ty.ty, &value);
            } else {
                self.error(
                    "E0108",
                    name.span,
                    format!("{} 没有字段 {}", display_name(&ty.name.text), name.text),
                );
            }
        }
        Value::new(original.ty)
    }

    fn checked_int(&mut self, span: Span, n: Option<i32>) -> Value {
        if n.is_none() {
            self.error("E0301", span, "整数常量超出有符号 32 位范围");
        }
        Value {
            constant: n.map(Constant::Int),
            ..Value::new(Ty::Int)
        }
    }

    fn binary(&mut self, span: Span, op: BinOp, left: &Expr, right: &Expr) -> Value {
        use BinOp::*;
        use Constant::*;
        let a = self.expr(left);
        if matches!(op, And | Or) {
            self.expect(left.span, &Ty::Bool, &a);
            // Both operands are checked, but a skipped RHS cannot consume a builder.
            let skip = op == Or;
            let rhs = self.flow.block();
            let done = self.flow.block();
            self.flow.branch(a.boolean().map(|v| v == skip), done, rhs);
            self.flow.enter(rhs);
            let b = self.expr(right);
            self.expect(right.span, &Ty::Bool, &b);
            self.flow.jump(done);
            self.flow.enter(done);
            let constant = match (a.boolean(), b.boolean()) {
                (Some(x), _) if x == skip => Some(Bool(skip)),
                (Some(_), y) => y.map(Bool),
                (_, Some(y)) if y == skip => Some(Bool(skip)),
                _ => None,
            };
            return Value {
                constant,
                ..Value::new(Ty::Bool)
            };
        }

        let b = self.expr(right);
        if matches!(a.ty, Ty::Error) || matches!(b.ty, Ty::Error) {
            return Value::new(Ty::Error);
        }
        if op == Add && a.ty == Ty::String {
            self.expect(right.span, &Ty::String, &b);
            let constant = a
                .text()
                .zip(b.text())
                .filter(|(x, y)| x.len() + y.len() <= text::FOLD_LIMIT)
                .map(|(x, y)| Text(format!("{x}{y}").into()))
                .or_else(|| Some(ByteLength(a.byte_length()?.checked_add(b.byte_length()?)?)));
            return Value {
                constant,
                ..Value::new(Ty::String)
            };
        }
        if matches!(op, Eq | Ne) {
            let numeric = matches!(a.ty, Ty::Byte | Ty::Int) && matches!(b.ty, Ty::Byte | Ty::Int);
            let tag_only = if let Ty::Named(n) = &a.ty {
                self.symbols
                    .enums
                    .get(n.as_str())
                    .is_some_and(|e| e.variants.iter().all(|v| v.payload.is_none()))
            } else {
                false
            };
            let valid = numeric
                || (a.ty == b.ty && (matches!(a.ty, Ty::Char | Ty::Bool | Ty::String) || tag_only))
                || matches!(
                    (&a.ty, &b.ty),
                    (Ty::Shared(_, true), Ty::Null) | (Ty::Null, Ty::Shared(_, true))
                );
            if !valid {
                let mut d = mismatch("E0104", span, &a.ty, &b.ty);
                d.message = format!("不能比较 {} 和 {} 是否相等", a.ty, b.ty);
                if a.ty == Ty::Char || b.ty == Ty::Char {
                    d = d.suggest(
                        "compare_scalar",
                        "ASCII 字节请使用 b'A'，比较字符请先用 CharAtByte 解码",
                    );
                }
                self.errors.push(d);
            }
            let equal = match (a.constant, b.constant) {
                (Some(Int(x)), Some(Int(y))) => Some(x == y),
                (Some(Bool(x)), Some(Bool(y))) => Some(x == y),
                (Some(Text(x)), Some(Text(y))) => Some(x == y),
                _ => None,
            };
            return Value {
                constant: equal.map(|v| Bool(v == (op == Eq))),
                ..Value::new(Ty::Bool)
            };
        }
        if !(matches!(op, Lt | Le | Gt | Ge) && a.ty == Ty::Char && b.ty == Ty::Char) {
            self.expect(left.span, &Ty::Int, &a);
            self.expect(right.span, &Ty::Int, &b);
        }
        if matches!(op, Div | Rem) && matches!(b.constant, Some(Int(0))) {
            self.error("E0302", right.span, "除数不能为零");
            return Value::new(Ty::Int);
        }
        let (Some(Int(x)), Some(Int(y))) = (a.constant, b.constant) else {
            return Value::new(if matches!(op, Lt | Le | Gt | Ge) {
                Ty::Bool
            } else {
                Ty::Int
            });
        };
        let result = match op {
            Add => x.checked_add(y),
            Sub => x.checked_sub(y),
            Mul => x.checked_mul(y),
            Div => x.checked_div(y),
            Rem => x.checked_rem(y),
            Lt | Le | Gt | Ge => {
                let v = match op {
                    Lt => x < y,
                    Le => x <= y,
                    Gt => x > y,
                    _ => x >= y,
                };
                return Value {
                    constant: Some(Bool(v)),
                    ..Value::new(Ty::Bool)
                };
            }
            _ => unreachable!(),
        };
        self.checked_int(span, result)
    }
}
