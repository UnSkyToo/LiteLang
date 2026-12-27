use super::*;

impl Emitter<'_, '_> {
    // Transfer the result to the caller. No GC safepoint is allowed between
    // returning a shared result and installing it in a root or object field.
    pub(super) fn init(&mut self, expr: &Expr) -> IrResult<Slot> {
        let mark = self.frame.cleanups.len();
        let dst = self.slot(self.ty(expr)?);
        self.write_expr(expr, &dst)?;
        self.unwind(mark);
        Ok(dst)
    }

    fn temp(&mut self, expr: &Expr) -> IrResult<Slot> {
        let slot = self.init(expr)?;
        self.own(&slot);
        Ok(slot)
    }

    // Borrow the original address if possible. A heap field address is not
    // itself a root, so pin its containing object during the whole borrow.
    pub(super) fn place(&mut self, expr: &Expr) -> IrResult<Slot> {
        match &expr.kind {
            ExprKind::Name(name) => self
                .frame
                .locals
                .iter()
                .rev()
                .find(|(n, _)| n == &name.text)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| format!("unknown local {}", name.text)),
            ExprKind::Member(base, field) if self.ty(base)? != Ty::String => {
                let object = if let Ty::Shared(name, _) = self.ty(base)? {
                    let handle = self.temp(base)?;
                    Slot {
                        ty: Ty::Named(name),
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
        let value = self.load(&next);
        self.store(dst, &value);
        Ok(())
    }

    fn write_expr(&mut self, expr: &Expr, dst: &Slot) -> IrResult<()> {
        use ExprKind::*;
        let value = match &expr.kind {
            Int(n) => n.to_string(),
            Bool(b) => b.to_string(),
            Null => "null".into(),
            String(s) => self.module.literal(s),
            Interpolate(parts) => self.interpolate(parts)?,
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
                let arg = self.load(&arg);
                match op {
                    UnOp::Neg => self.arithmetic(BinOp::Sub, "0", &arg, expr.span)?,
                    UnOp::Not => self.result(format!("xor i1 {arg}, true")),
                }
            }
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
            Call(callee, args) => return self.call(callee, args, dst),
            Shared(name, args) => self.shared(&name.text, args)?,
            With(base, fields) => {
                let copy = self.init(base)?;
                for (name, value) in fields {
                    let field = self.member(&copy, name)?;
                    self.replace(&field, value)?;
                }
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
        let mut fields = Vec::new();
        for arg in args {
            let slot = self.init(&arg.expr)?;
            if matches!(slot.ty, Ty::Shared(..)) {
                self.own(&slot);
            }
            fields.push(slot);
        }
        let addr = self.result(format!("call ptr @lite_gc_alloc(ptr @layout.{name})"));
        let object = Slot {
            ty: Ty::Named(name.into()),
            addr,
        };
        for (i, src) in fields.iter().enumerate() {
            let dst = self.field(&object, i);
            let value = self.load(src);
            self.store(&dst, &value);
        }
        Ok(object.addr)
    }

    fn interpolate(&mut self, parts: &[Expr]) -> IrResult<String> {
        let builder = self.result("call ptr @lite_builder()".into());
        for part in parts {
            let slot = self.init(part)?;
            let value = self.load(&slot);
            let s = match slot.ty {
                Ty::String => value,
                Ty::Int => self.result(format!("call ptr @lite_int(i32 {value})")),
                Ty::Bool => {
                    let b = self.result(format!("zext i1 {value} to i32"));
                    self.result(format!("call ptr @lite_bool(i32 {b})"))
                }
                _ => return Err(format!("invalid interpolation at byte {}", part.span.start)),
            };
            self.line(format!("call void @lite_append(ptr {builder}, ptr {s})"));
            self.line(format!("call void @lite_release(ptr {s})"));
        }
        Ok(self.result(format!("call ptr @lite_finish(ptr {builder})")))
    }

    fn take_builder(&mut self, expr: &Expr) -> IrResult<String> {
        let src = self.place(expr)?;
        let builder = self.load(&src);
        // A move may occur on just one branch. The common drop tolerates NULL.
        self.store(&src, "null");
        Ok(builder)
    }

    fn call(&mut self, callee: &Expr, args: &[Arg], dst: &Slot) -> IrResult<()> {
        let mut params = vec![];
        let aggregate = matches!(dst.ty, Ty::Named(_));
        if aggregate {
            params.push(format!("ptr {}", dst.addr));
        }
        let key = match &callee.kind {
            ExprKind::Name(n) if n.text == "print" => {
                let arg = self.place(&args[0].expr)?;
                let s = self.load(&arg);
                self.line(format!("call void @lite_print(ptr {s})"));
                return Ok(());
            }
            ExprKind::Name(n) if n.text == "StringBuilder" => {
                let b = self.result("call ptr @lite_builder()".into());
                self.store(dst, &b);
                return Ok(());
            }
            ExprKind::Name(n) if self.module.types.contains_key(n.text.as_str()) => {
                for (i, arg) in args.iter().enumerate() {
                    let slot = self.init(&arg.expr)?;
                    let field = self.field(dst, i);
                    let value = self.load(&slot);
                    self.store(&field, &value);
                }
                return Ok(());
            }
            ExprKind::Name(n) => n.text.clone(),
            ExprKind::Member(base, _) if matches!(&base.kind, ExprKind::Name(n) if n.text == "string") =>
            {
                let b = self.take_builder(&args[0].expr)?;
                let s = self.result(format!("call ptr @lite_finish(ptr {b})"));
                self.store(dst, &s);
                return Ok(());
            }
            ExprKind::Member(base, method) => {
                let receiver = self.place(base)?;
                match &receiver.ty {
                    Ty::String => {
                        let s = self.load(&receiver);
                        let n = self.result(format!("call i32 @lite_runes(ptr {s})"));
                        self.store(dst, &n);
                        return Ok(());
                    }
                    Ty::Builder => {
                        let b = self.load(&receiver);
                        let arg = self.place(&args[0].expr)?;
                        let s = self.load(&arg);
                        self.line(format!("call void @lite_append(ptr {b}, ptr {s})"));
                        return Ok(());
                    }
                    Ty::Named(n) => {
                        params.push(format!("ptr {}", receiver.addr));
                        format!("{n}.{}", method.text)
                    }
                    ty => return Err(format!("invalid method receiver {ty}")),
                }
            }
            _ => return Err(format!("invalid call at byte {}", callee.span.start)),
        };
        for arg in args {
            let param = if arg.mode == Mode::Move {
                self.take_builder(&arg.expr)?
            } else {
                self.place(&arg.expr)?.addr
            };
            params.push(format!("ptr {param}"));
        }
        let call = format!("@F.{key}({})", params.join(", "));
        if aggregate || dst.ty == Ty::Void {
            self.line(format!("call void {call}"));
        } else {
            let value = self.result(format!("call {} {call}", llvm(&dst.ty)));
            self.store(dst, &value);
        }
        Ok(())
    }

    fn binary(&mut self, op: BinOp, left: &Expr, right: &Expr, span: Span) -> IrResult<String> {
        use BinOp::*;
        let a = self.temp(left)?;
        let x = self.load(&a);
        let b = self.temp(right)?;
        let y = self.load(&b);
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
        Ok(self.result(format!("icmp {pred} {} {x}, {y}", llvm(&a.ty))))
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
        let starts = &self.module.line_starts;
        let line = starts.partition_point(|&offset| offset <= span.start);
        let prefix = self
            .module
            .source
            .get(starts[line - 1]..span.start)
            .ok_or_else(|| format!("invalid source offset {}", span.start))?;
        let col = prefix.chars().count() + 1;
        let (panic, ok) = (self.fresh(), self.fresh());
        self.line(format!("br i1 {bad}, label %{panic}, label %{ok}"));
        self.label(&panic);
        self.line(format!(
            "call void @lite_panic(i32 {line}, i32 {col}, i32 {kind})"
        ));
        self.line("unreachable");
        self.label(&ok);
        Ok(())
    }
}
