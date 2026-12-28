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
        // The conditional terminator requires a bool even when it is split
        // across short-circuit blocks and no temporary is materialized.
        self.facts.expected.insert(expr.span, Ty::Bool);
        self.facts.types.insert(expr.span, Ty::Bool);
    }

    pub(super) fn expr(&mut self, expr: &Expr) -> Value {
        self.expr_expected(expr, None)
    }

    pub(super) fn expr_expected(&mut self, expr: &Expr, expected: Option<&Ty>) -> Value {
        use ExprKind::*;
        let span = expr.span;
        if let Some(target) = expected
            && *target != Ty::Error
        {
            self.facts.expected.insert(span, target.clone());
        }
        let value = match &expr.kind {
            Error => Value::new(Ty::Error),
            Move(e) => self.move_value(e),
            Lambda(_) | Generic(..) | Name(_)
                if let Some(v) = self.callback_value(expr, expected) =>
            {
                v
            }
            Lambda(_) => {
                self.error("E1701", span, "Lambda 需要明确的目标签名");
                Value::new(Ty::Error)
            }
            Generic(..) => {
                self.error("E1001", span, "类型实参只能用于构造、调用或限定成员");
                Value::new(Ty::Error)
            }
            List(items) => self.list_literal(span, items, expected),
            Collection(name, refs, items) => self.collection(span, name, refs, items, expected),
            Spread(_) | Pair(..) => {
                self.error("E1601", span, "展开和键值项只能出现在相应的集合初始化中");
                Value::new(Ty::Error)
            }
            Index(base, i) => self.list_index(span, base, i),
            Slice(base, start, end) => {
                self.list_slice(span, base, start.as_deref(), end.as_deref())
            }
            FromEnd(_) => {
                self.error("E1301", span, "^ 只能用作集合下标或区间端点");
                Value::new(Ty::Error)
            }
            OptionalMember(base, field) => self.optional(span, base, field, None),
            Byte(b) => Value {
                constant: Some(Constant::Int(i32::from(*b))),
                ..Value::new(Ty::Byte)
            },
            Char(c) => Value {
                constant: Some(Constant::Int(*c as i32)),
                ..Value::new(Ty::Char)
            },
            Block(_) | Match(..) => self.joined_expr(expr, expected),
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
            Name(n) if n.text == "None" => self.none(span, expected),
            Name(n) if n.text == "Some" => {
                self.error("E1101", span, "Some 需要一个载荷");
                Value::new(Ty::Error)
            }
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
            Member(..) => {
                let result = self.member_path(expr);
                self.check_access(expr, false);
                result
            }
            Call(callee, args) => {
                let v = self.call_expected(span, callee, args, expected);
                if self.facts.throws.contains_key(&span) {
                    self.check_unhandled(span);
                    Value::new(Ty::Error)
                } else {
                    v
                }
            }
            SharedGeneric(name, refs, args) => self.record(span, name, refs, args, true),
            Shared(name, args) => self.construct(span, name, args, true),
            With(base, fields) => self.with(base, fields),
        };
        self.facts.types.insert(span, value.ty.clone());
        value
    }

    // The loan checker must see only the final projection. Checking every
    // prefix as a read of the root would reject disjoint sibling paths.
    fn member_path(&mut self, expr: &Expr) -> Value {
        let value = match &expr.kind {
            ExprKind::Member(base, field) => {
                if let Some(value) = self.variant(base, field, None, expr.span) {
                    value
                } else {
                    let receiver = self.member_path(base);
                    self.field(receiver, field)
                }
            }
            ExprKind::Name(n) if self.index(n).is_some() => self.read_root(n),
            _ => return self.expr(expr),
        };
        self.facts.types.insert(expr.span, value.ty.clone());
        value
    }

    pub(super) fn field(&mut self, base: Value, field: &Name) -> Value {
        if base.ty.table().is_some()
            || matches!(
                base.ty,
                Ty::Char
                    | Ty::View
                    | Ty::String
                    | Ty::List(_)
                    | Ty::ListBuilder(_)
                    | Ty::ListView(_)
            )
        {
            self.facts
                .builtins
                .insert(field.span, format!("{}.{}", base.ty, field.text));
        }
        if base.ty.table().is_some() {
            return self.table_field(&base, field);
        }
        match &base.ty {
            Ty::Named(name)
            | Ty::Generic(name, _)
            | Ty::Shared(SharedTarget { name, .. }, false) => {
                if let Some(ty) = self.symbols.types.get(name.as_str())
                    && let Some(f) = ty.fields.iter().find(|f| f.name.text == field.text)
                {
                    self.access_member(field, &f.name, f.public);
                    let args = match &base.ty {
                        Ty::Shared(target, _) => target.args.as_slice(),
                        ty => generic::parts(ty).map_or(&[][..], |(_, args)| args),
                    };
                    return Value {
                        readonly: base
                            .readonly
                            .or_else(|| (!f.mutable).then_some(f.name.span)),
                        shared_path: base.shared_path,
                        ..Value::new(self.instantiate(field.span, &f.ty.ty, &ty.type_params, args))
                    };
                }
            }
            Ty::List(_) | Ty::ListBuilder(_) | Ty::ListView(_) => {
                return self.list_field(&base, field);
            }
            Ty::Option(_) => {
                self.error(
                    "E1101",
                    field.span,
                    "可选值需要先用 if let、match 或 ?. 读取",
                );
                return Value::new(Ty::Error);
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
            Ty::Named(t) | Ty::Generic(t, _)
                if let Some(&decl) = self.symbols.types.get(t.as_str())
                    && !decl.mutable
                    && !decl.unique =>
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
        self.access_constructor(base.span, ty);
        let (_, args) = generic::parts(&original.ty).unwrap();
        let mut seen = HashMap::new();
        for (name, expr) in fields {
            if let Some(&at) = seen.get(&name.text) {
                self.errors.push(
                    Diagnostic::new("E0101", name.span, format!("重复替换字段 {}", name.text))
                        .related(at, "previous_field"),
                );
            } else {
                seen.insert(&name.text, name.span);
            }
            if let Some(field) = ty.fields.iter().find(|f| f.name.text == name.text) {
                self.access_member(name, &field.name, field.public);
                let target = self.instantiate(name.span, &field.ty.ty, &ty.type_params, args);
                let value = self.expr_expected(expr, Some(&target));
                self.expect(expr.span, &target, &value);
            } else {
                self.expr(expr);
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
        let equality = matches!(op, Eq | Ne);
        let is_none = |e: &Expr| matches!(&e.kind, ExprKind::Name(n) if n.text == "None");
        // Bare None cannot have effects. Only postpone that literal, never a
        // value-producing operand, and still require Equatable below.
        let mut rhs = None;
        let a = if equality && is_none(left) {
            if is_none(right) {
                self.errors.push(
                    Diagnostic::new("E1101", left.span, "比较的两侧都是 None，无法推导可选类型")
                        .related(right.span, "other_operand"),
                );
                self.facts.types.insert(left.span, Ty::Error);
                self.facts.types.insert(right.span, Ty::Error);
                return Value::new(Ty::Error);
            }
            let b = self.expr(right);
            let a = self.expr_expected(left, Some(&b.ty));
            rhs = Some(b);
            a
        } else {
            self.expr(left)
        };
        if op == Coalesce {
            return self.coalesce(a, left.span, right);
        }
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

        let b = rhs.unwrap_or_else(|| {
            let expected = (equality && is_none(right)).then_some(&a.ty);
            self.expr_expected(right, expected)
        });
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
        if equality {
            let numeric = matches!(a.ty, Ty::Byte | Ty::Int) && matches!(b.ty, Ty::Byte | Ty::Int);
            if numeric && a.ty != b.ty {
                self.expect(left.span, &Ty::Int, &a);
                self.expect(right.span, &Ty::Int, &b);
            }
            if !numeric && a.ty == b.ty {
                self.symbols
                    .require_capability(&a.ty, span, "Equatable", self.errors);
            }
            let valid = numeric
                || a.ty == b.ty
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
