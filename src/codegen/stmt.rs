use super::*;

impl<'m, 'a> Emitter<'m, 'a> {
    // Internal ABI: aggregate results use a caller-owned destination. Read
    // and mut arguments borrow addresses, move passes the builder itself.
    pub(super) fn function(
        module: &'m mut Module<'a>,
        f: &'a Function,
        owner: Option<&str>,
        key: &str,
    ) -> IrResult<String> {
        let mut e = Self {
            module,
            function: f,
            frame: Frame::default(),
        };
        let mut args = Vec::new();
        let ret = if f.throws.is_some() {
            if f.ret.ty != Ty::Void {
                args.push("ptr %out".to_owned());
            }
            args.push("ptr %error".to_owned());
            "i32".to_owned()
        } else if matches!(f.ret.ty, Ty::Named(_)) {
            args.push("ptr %out".to_owned());
            "void".to_owned()
        } else {
            llvm(&f.ret.ty)
        };
        if let Some(owner) = owner {
            args.push("ptr %self".to_owned());
            e.frame.locals.push((
                "this".into(),
                Slot {
                    ty: Ty::Named(owner.into()),
                    addr: "%self".into(),
                },
            ));
        }
        for (i, p) in f.params.iter().enumerate() {
            let addr = format!("%arg{i}");
            args.push(format!("ptr {addr}"));
            let slot = if p.mode == Mode::Move {
                let slot = e.slot(Ty::Builder);
                e.store(&slot, &addr);
                e.own(&slot);
                slot
            } else {
                Slot {
                    ty: p.ty.ty.clone(),
                    addr,
                }
            };
            e.frame.locals.push((p.name.text.clone(), slot));
        }
        if e.statements(&f.body)? {
            if f.ret.ty == Ty::Void {
                e.exit(None)?;
            } else {
                // The checker can prove a branch constant or a loop infinite.
                e.line("unreachable");
            }
        }
        Ok(format!(
            "\ndefine internal {ret} @F.{key}({}) {{\nentry:\n{}{}}}\n",
            args.join(", "),
            e.frame.entry,
            e.frame.body
        ))
    }

    fn exit(&mut self, expr: Option<&Expr>) -> IrResult<()> {
        let throwing = self.function.throws.is_some();
        let mut ret = if throwing { "ret i32 1" } else { "ret void" }.to_owned();
        if let Some(expr) = expr {
            let result = self.init(expr)?;
            let ty = &self.function.ret.ty;
            if ty != &Ty::Void {
                let value = self.load_as(&result, ty);
                if throwing || matches!(ty, Ty::Named(_)) {
                    self.line(format!("store {} {value}, ptr %out", llvm(ty)));
                } else {
                    ret = format!("ret {} {value}", llvm(ty));
                }
            }
        }
        self.finish(&ret);
        Ok(())
    }

    pub(super) fn finish(&mut self, ret: &str) {
        if self.module.instrumented
            && self
                .frame
                .cleanups
                .iter()
                .any(|c| matches!(c, Cleanup::Pop(_)))
        {
            self.line("call void @lite_gc_probe()");
        }
        self.emit_cleanup(0);
        self.line(ret);
    }

    fn bind(&mut self, name: &Name, slot: Slot) {
        self.own(&slot);
        self.frame.locals.push((name.text.clone(), slot));
    }

    pub(super) fn block(
        &mut self,
        block: &Block,
        binding: Option<(&Name, Slot)>,
    ) -> IrResult<bool> {
        let locals = self.frame.locals.len();
        let mark = self.frame.cleanups.len();
        if let Some((name, slot)) = binding {
            self.bind(name, slot);
        }
        let falls_through = self.statements(block)?;
        if falls_through {
            self.unwind(mark);
        }
        self.frame.cleanups.truncate(mark);
        self.frame.locals.truncate(locals);
        Ok(falls_through)
    }

    fn statements(&mut self, block: &Block) -> IrResult<bool> {
        for stmt in block {
            match &stmt.kind {
                StmtKind::Match(subject, arms) => {
                    if !self.match_arms(subject, arms, |e, body| e.block(body, None))? {
                        return Ok(false);
                    }
                }
                StmtKind::Throw(expr) => {
                    let value = self.init(expr)?;
                    self.fail(&value, None)?;
                    return Ok(false);
                }
                StmtKind::Yield(expr) => {
                    let target = self
                        .frame
                        .yields
                        .last()
                        .cloned()
                        .ok_or("missing yield target")?;
                    self.transfer(&target.dst, expr)?;
                    self.emit_cleanup(target.mark);
                    self.line(format!("br label %{}", target.done));
                    return Ok(false);
                }
                StmtKind::Bind { name, init, .. } => {
                    let slot = self.init(init)?;
                    self.bind(name, slot);
                }
                StmtKind::Assign { target, op, value } => {
                    let mark = self.frame.cleanups.len();
                    let dst = self.place(target)?;
                    if *op == AssignOp::Set {
                        self.replace(&dst, value)?;
                    } else {
                        let lhs = self.load(&dst);
                        let rhs = self.init(value)?;
                        let rhs = self.load_as(&rhs, &Ty::Int);
                        let op = if *op == AssignOp::Add {
                            BinOp::Add
                        } else {
                            BinOp::Sub
                        };
                        let result = self.arithmetic(op, &lhs, &rhs, stmt.span)?;
                        self.store(&dst, &result);
                    }
                    self.unwind(mark);
                }
                StmtKind::Expr(expr) => {
                    let mark = self.frame.cleanups.len();
                    self.place(expr)?;
                    self.unwind(mark);
                }
                StmtKind::Return(expr) => {
                    self.exit(expr.as_ref())?;
                    return Ok(false);
                }
                StmtKind::Block(b) => {
                    if !self.block(b, None)? {
                        return Ok(false);
                    }
                }
                StmtKind::If {
                    binding,
                    condition,
                    then_block,
                    else_block,
                } => {
                    let slot = self.init(condition)?;
                    let mut cond = self.load(&slot);
                    if binding.is_some() {
                        cond = self.result(format!("icmp ne ptr {cond}, null"));
                    }
                    let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
                    self.line(format!("br i1 {cond}, label %{yes}, label %{no}"));
                    self.label(&yes);
                    let then_live = self.block(then_block, binding.as_ref().map(|n| (n, slot)))?;
                    if then_live {
                        self.line(format!("br label %{done}"));
                    }
                    self.label(&no);
                    let else_live = self.block(else_block, None)?;
                    if else_live {
                        self.line(format!("br label %{done}"));
                    }
                    if !then_live && !else_live {
                        return Ok(false);
                    }
                    self.label(&done);
                }
                StmtKind::While { condition, body } => {
                    let (head, enter, done) = (self.fresh(), self.fresh(), self.fresh());
                    self.line(format!("br label %{head}"));
                    self.label(&head);
                    let cond = self.init(condition)?;
                    let cond = self.load(&cond);
                    self.line(format!("br i1 {cond}, label %{enter}, label %{done}"));
                    self.label(&enter);
                    if self.block(body, None)? {
                        self.line(format!("br label %{head}"));
                    }
                    self.label(&done);
                }
            }
        }
        Ok(true)
    }
}
