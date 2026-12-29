use super::*;

impl Emitter<'_, '_> {
    // Transfer the result to the caller. No GC safepoint is allowed between
    // returning a shared result and installing it in a root or object field.
    pub(super) fn init(&mut self, expr: &Expr) -> IrResult<Slot> {
        let dst = self.slot(self.ty(expr)?);
        self.init_slot(&dst, expr)?;
        Ok(dst)
    }

    fn init_slot(&mut self, dst: &Slot, expr: &Expr) -> IrResult<()> {
        let parent = self.frame.location;
        self.locate(expr.span)?;
        let mark = self.frame.cleanups.len();
        self.write_expr(expr, dst)?;
        self.unwind(mark);
        self.frame.location = parent;
        Ok(())
    }

    pub(super) fn load_as(&mut self, src: &Slot, ty: &Ty) -> String {
        let value = self.load(src);
        if src.ty == Ty::Byte && *ty == Ty::Int {
            return self.result(format!("zext i8 {value} to i32"));
        }
        value
    }

    pub(super) fn move_to(&mut self, dst: &Slot, src: &Slot) {
        let value = self.load_as(src, &dst.ty);
        self.store(dst, &value);
    }

    // The old binding can still be on a cleanup stack shared by two paths.
    // Every owned pointer (including pointers inside a tagged payload) has
    // a null-safe release operation, so the empty slot needs no extra flag.
    pub(super) fn take(&mut self, dst: &Slot, expr: &Expr) -> IrResult<()> {
        let src = self.place(expr)?;
        self.move_to(dst, &src);
        self.store(
            &src,
            if matches!(src.ty, Ty::Named(_)) {
                "zeroinitializer"
            } else {
                "null"
            },
        );
        Ok(())
    }

    pub(super) fn transfer(&mut self, dst: &Slot, expr: &Expr) -> IrResult<()> {
        // Arm results, yields and constructor fields all have a fresh
        // destination. Share it across branches instead of allocating a
        // full-size aggregate for every branch and every nesting level.
        if self.ty(expr)? == dst.ty {
            return self.init_slot(dst, expr);
        }
        let slot = self.init(expr)?;
        self.move_to(dst, &slot);
        Ok(())
    }

    pub(super) fn enum_name(&self, base: &Expr) -> bool {
        matches!(&base.kind, ExprKind::Name(n) if self.module.enums.contains_key(n.text.as_str()))
            && !self.module.facts.types.contains_key(&base.span)
    }

    pub(super) fn temp(&mut self, expr: &Expr) -> IrResult<Slot> {
        let slot = self.init(expr)?;
        self.own(&slot);
        Ok(slot)
    }

    // Borrow the original address if possible. A heap field address is not
    // itself a root, so pin its containing object during the whole borrow.
    pub(super) fn place(&mut self, expr: &Expr) -> IrResult<Slot> {
        if self.module.facts.function_values.contains_key(&expr.span) {
            return self.temp(expr);
        }
        match &expr.kind {
            ExprKind::Name(name) => self
                .local(name)
                .map(|local| local.slot.clone())
                .ok_or_else(|| format!("unknown local {}", name.text)),
            ExprKind::String(text) => {
                // Literals have static storage. Borrowing one, including for
                // a view or a comparison, never needs an RC operation.
                let slot = self.slot(Ty::String);
                let value = self.module.literal(text);
                self.store(&slot, &value);
                Ok(slot)
            }
            ExprKind::Member(base, field)
                if !self.enum_name(base)
                    && matches!(self.ty(base)?, Ty::Shared(..) | Ty::Named(_)) =>
            {
                let object = if let Ty::Shared(name, _) = self.ty(base)? {
                    let handle = self.temp(base)?;
                    Slot {
                        ty: Ty::Named(name.name),
                        addr: self.load(&handle),
                    }
                } else {
                    self.place(base)?
                };
                self.member(&object, field)
            }
            _ => self.temp(expr),
        }
    }

    pub(super) fn replace(&mut self, dst: &Slot, expr: &Expr) -> IrResult<()> {
        let next = self.init(expr)?;
        self.drop_slot(dst);
        self.move_to(dst, &next);
        Ok(())
    }

    fn write_expr(&mut self, expr: &Expr, dst: &Slot) -> IrResult<()> {
        use ExprKind::*;
        if let Some(key) = self.module.facts.function_values.get(&expr.span) {
            return self.function_value(dst, key);
        }
        let value = match &expr.kind {
            Error | Lambda(_) | Generic(..) | FromEnd(_) | SharedGeneric(..) | Pair(..)
            | Spread(_) => {
                return Err(format!("unexpected expression at byte {}", expr.span.start));
            }
            Move(src) => return self.take(dst, src),
            List(items) => return self.list_literal(dst, items, expr.span),
            Collection(_, _, items) => return self.table_literal(dst, items, expr.span),
            Index(base, index) if self.ty(base)?.table().is_some() => {
                return self.table_index(dst, base, index, expr.span);
            }
            Index(base, index) => return self.list_index(dst, base, index, expr.span),
            Slice(base, start, end) => {
                return self.list_slice(dst, base, start.as_deref(), end.as_deref(), expr.span);
            }
            OptionalMember(base, name) => {
                return self.optional_member(dst, base, name, None, expr.span);
            }
            Byte(n) => n.to_string(),
            Char(ch) => (*ch as u32).to_string(),
            Block(body) => return self.block_value(body, dst),
            Match(subject, arms) => {
                self.match_arms(subject, arms, |e, expr| {
                    e.transfer(dst, expr)?;
                    Ok(true)
                })?;
                return Ok(());
            }
            Try(call, mapping) => return self.propagate(call, mapping.as_ref(), dst),
            Int(n) => n.to_string(),
            Bool(b) => b.to_string(),
            Null => "null".into(),
            String(s) => self.module.literal(s),
            Interpolate(parts) => self.interpolate(parts)?,
            Member(base, variant) if self.enum_name(base) => {
                return self.construct(dst, &variant.text, None);
            }
            Member(base, name) if self.ty(base)?.table().is_some() => {
                return self.table_property(dst, base, &name.text);
            }
            Member(base, name) if is_list(&self.ty(base)?) => {
                return self.list_property(dst, base, &name.text);
            }
            Member(base, _) if self.ty(base)? == Ty::View => {
                let v = self.place(base)?;
                let v = self.load(&v);
                let n = self.result(format!("extractvalue %View {v}, 1"));
                self.result(format!("trunc i64 {n} to i32"))
            }
            Member(base, _) if self.ty(base)? == Ty::Char => {
                let ch = self.place(base)?;
                let ch = self.load(&ch);
                self.result(format!("call i32 @lite_utf8_length(i32 {ch})"))
            }
            Member(base, _) if self.ty(base)? == Ty::String => {
                let s = self.place(base)?;
                let s = self.load(&s);
                self.result(format!("call i32 @lite_bytes(ptr {s})"))
            }
            Name(_) | Member(..) => {
                let src = self.place(expr)?;
                self.adjust(&src, "retain");
                self.load(&src)
            }
            Unary(UnOp::Neg, e) if matches!(e.kind, Int(2147483648)) => "-2147483648".into(),
            Unary(op, e) => {
                let arg = self.temp(e)?;
                let arg = self.load_as(&arg, &Ty::Int);
                match op {
                    UnOp::Neg => self.arithmetic(BinOp::Sub, "0", &arg, expr.span)?,
                    UnOp::Not => self.result(format!("xor i1 {arg}, true")),
                }
            }
            Binary(BinOp::Coalesce, left, right) => return self.coalesce(dst, left, right),
            Binary(op @ (BinOp::And | BinOp::Or), left, right) => {
                let lhs = self.init(left)?;
                let cond = self.load(&lhs);
                self.store(dst, &cond);
                let (rhs, done) = (self.fresh(), self.fresh());
                let (yes, no) = if *op == BinOp::And {
                    (&rhs, &done)
                } else {
                    (&done, &rhs)
                };
                self.line(format!("br i1 {cond}, label %{yes}, label %{no}"));
                self.label(&rhs);
                // Both creation and cleanup of RHS temporaries are conditional.
                let result = self.init(right)?;
                let result = self.load(&result);
                self.store(dst, &result);
                self.line(format!("br label %{done}"));
                self.label(&done);
                return Ok(());
            }
            Binary(op, left, right) => self.binary(*op, left, right, expr.span)?,
            Call(callee, args) => return self.call(callee, args, dst, expr.span),
            Shared(name, args) => self.shared(&name.text, args)?,
            With(base, fields) => {
                let mark = self.frame.cleanups.len();
                let copy = self.temp(base)?;
                for (name, value) in fields {
                    let field = self.member(&copy, name)?;
                    self.replace(&field, value)?;
                }
                self.frame.cleanups.truncate(mark);
                self.load(&copy)
            }
        };
        self.store(dst, &value);
        Ok(())
    }

    fn shared(&mut self, name: &str, args: &[Arg]) -> IrResult<String> {
        self.module.layout(name)?;
        // The allocation itself collects in test builds. Keep handle arguments
        // rooted through it, then transfer all fields without another safepoint.
        let mark = self.frame.cleanups.len();
        let mut fields = Vec::new();
        for arg in args {
            fields.push(self.temp(&arg.expr)?);
        }
        let addr = self.result(format!("call ptr @lite_gc_alloc(ptr @layout.{name})"));
        let object = Slot {
            ty: Ty::Named(name.into()),
            addr,
        };
        for (i, src) in fields.iter().enumerate() {
            let dst = self.field(&object, i);
            self.move_to(&dst, src);
        }
        // Fields now belong to the shared object. Only remove the temporary
        // roots, preserving stack order with respect to outer roots.
        while self.frame.cleanups.len() > mark {
            if let Some(Cleanup::Pop(root)) = self.frame.cleanups.pop() {
                self.line(format!("call void @lite_gc_pop(ptr {root})"));
            }
        }
        Ok(object.addr)
    }

    fn interpolate(&mut self, parts: &[Expr]) -> IrResult<String> {
        let builder = self.result("call ptr @lite_builder()".into());
        let pending = self.slot(Ty::Builder);
        self.store(&pending, &builder);
        self.own(&pending);
        for part in parts {
            let slot = self.init(part)?;
            let value = self.load_as(&slot, &Ty::Int);
            let s = match slot.ty {
                Ty::Char => {
                    self.line(format!(
                        "call void @lite_append_char(ptr {builder}, i32 {value})"
                    ));
                    continue;
                }
                Ty::String => value,
                Ty::Int | Ty::Byte => self.result(format!("call ptr @lite_int(i32 {value})")),
                Ty::Bool => {
                    let b = self.result(format!("zext i1 {value} to i32"));
                    self.result(format!("call ptr @lite_bool(i32 {b})"))
                }
                _ => return Err(format!("invalid interpolation at byte {}", part.span.start)),
            };
            self.line(format!("call void @lite_append(ptr {builder}, ptr {s})"));
            self.line(format!("call void @lite_release(ptr {s})"));
        }
        self.frame.cleanups.pop();
        Ok(self.result(format!("call ptr @lite_finish(ptr {builder})")))
    }

    fn binary(&mut self, op: BinOp, left: &Expr, right: &Expr, span: Span) -> IrResult<String> {
        use BinOp::*;
        let a = if self.borrows_element(left) || matches!(&left.kind, ExprKind::String(_)) {
            self.place(left)?
        } else {
            self.temp(left)?
        };
        if matches!(a.ty, Ty::Named(_)) && matches!(op, Eq | Ne) {
            let b = self.place(right)?;
            let compare = self.module.equality(&a.ty);
            let eq = self.result(format!(
                "call i32 {compare}(ptr {}, ptr {})",
                a.addr, b.addr
            ));
            let pred = if op == Eq { "ne" } else { "eq" };
            return Ok(self.result(format!("icmp {pred} i32 {eq}, 0")));
        }
        let x = self.load_as(&a, &Ty::Int);
        let b = self.place(right)?;
        let y = self.load_as(&b, &Ty::Int);
        if a.ty == Ty::String {
            if op == Add {
                return Ok(self.result(format!("call ptr @lite_concat(ptr {x}, ptr {y})")));
            }
            let eq = self.result(format!("call i32 @lite_equal(ptr {x}, ptr {y})"));
            let pred = if op == Eq { "ne" } else { "eq" };
            return Ok(self.result(format!("icmp {pred} i32 {eq}, 0")));
        }
        let pred = match op {
            Lt => "slt",
            Le => "sle",
            Gt => "sgt",
            Ge => "sge",
            Eq => "eq",
            Ne => "ne",
            _ => return self.arithmetic(op, &x, &y, span),
        };
        let ty = if a.ty == Ty::Byte { Ty::Int } else { a.ty };
        Ok(self.result(format!("icmp {pred} {} {x}, {y}", llvm(&ty))))
    }

    pub(super) fn arithmetic(
        &mut self,
        op: BinOp,
        x: &str,
        y: &str,
        span: Span,
    ) -> IrResult<String> {
        use BinOp::*;
        if matches!(op, Div | Rem) {
            let zero = self.result(format!("icmp eq i32 {y}, 0"));
            self.guard(&zero, span, 2)?;
            let min = self.result(format!("icmp eq i32 {x}, -2147483648"));
            let neg = self.result(format!("icmp eq i32 {y}, -1"));
            let bad = self.result(format!("and i1 {min}, {neg}"));
            self.guard(&bad, span, 1)?;
            let instr = if op == Div { "sdiv" } else { "srem" };
            return Ok(self.result(format!("{instr} i32 {x}, {y}")));
        }
        let instr = match op {
            Add => "sadd",
            Sub => "ssub",
            Mul => "smul",
            _ => return Err(format!("unexpected arithmetic op {op:?}")),
        };
        let pair = self.result(format!(
            "call {{ i32, i1 }} @llvm.{instr}.with.overflow.i32(i32 {x}, i32 {y})"
        ));
        let bad = self.result(format!("extractvalue {{ i32, i1 }} {pair}, 1"));
        self.guard(&bad, span, 1)?;
        Ok(self.result(format!("extractvalue {{ i32, i1 }} {pair}, 0")))
    }

    fn guard(&mut self, bad: &str, span: Span, kind: i32) -> IrResult<()> {
        let (panic, ok) = (self.fresh(), self.fresh());
        self.line(format!("br i1 {bad}, label %{panic}, label %{ok}"));
        self.label(&panic);
        if self.module.debug.has_sites() {
            let site = self.module.site(span)?;
            self.line(format!(
                "call void @lite_panic_site(ptr {site}, i32 {kind})"
            ));
        } else {
            let (line, col) = self.module.position(span)?;
            self.line(format!(
                "call void @lite_panic(i32 {line}, i32 {col}, i32 {kind})"
            ));
        }
        self.line("unreachable");
        self.label(&ok);
        Ok(())
    }
}
