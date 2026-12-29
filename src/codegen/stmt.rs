use super::*;

impl<'m, 'a> Emitter<'m, 'a> {
    // Internal ABI: aggregate results use a caller-owned destination. Read
    // and mut arguments borrow addresses. A move parameter owns its staged
    // argument slot for the duration of the call, including on failure.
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
        let debug = e.begin_function(key)?;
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
        if let Some(&captures) = e.module.callbacks.get(key) {
            args.push("ptr %env".to_owned());
            e.bind_environment(captures);
        }
        if let Some(owner) = owner {
            args.push("ptr %self".to_owned());
            e.frame.locals.push(Local {
                name: Name {
                    text: "this".into(),
                    span: f.name.span,
                },
                element: false,
                slot: Slot {
                    ty: Ty::Named(owner.into()),
                    addr: "%self".into(),
                },
            });
        }
        for (i, p) in f.params.iter().enumerate() {
            let addr = format!("%arg{i}");
            args.push(format!("ptr {addr}"));
            let slot = Slot {
                ty: p.ty.ty.clone(),
                addr,
            };
            if p.mode == Mode::Move {
                e.own(&slot);
            }
            e.frame.locals.push(Local {
                name: p.name.clone(),
                slot,
                element: false,
            });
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
            "\ndefine internal {ret} @F.{key}({}){debug} {{\nentry:\n{}{}}}\n",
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
        self.frame.locals.push(Local {
            name: name.clone(),
            slot,
            element: false,
        });
    }

    pub(super) fn block(&mut self, block: &Block, binding: Option<Local>) -> IrResult<bool> {
        let locals = self.frame.locals.len();
        let mark = self.frame.cleanups.len();
        if let Some(local) = binding {
            if !local.element {
                self.own(&local.slot);
            }
            self.frame.locals.push(local);
        }
        let parent = self.frame.location;
        let falls_through = self.statements(block)?;
        if falls_through {
            self.unwind(mark);
        }
        self.frame.cleanups.truncate(mark);
        self.frame.locals.truncate(locals);
        self.frame.location = parent;
        Ok(falls_through)
    }

    fn statements(&mut self, block: &Block) -> IrResult<bool> {
        for stmt in block {
            self.locate(stmt.span)?;
            match &stmt.kind {
                StmtKind::Error => return Err("recovered statement reached codegen".into()),
                StmtKind::Break | StmtKind::Continue => {
                    let target = self
                        .frame
                        .loops
                        .last()
                        .cloned()
                        .ok_or("missing loop target")?;
                    self.emit_cleanup(target.mark);
                    let label = if matches!(stmt.kind, StmtKind::Break) {
                        target.done
                    } else {
                        target.next
                    };
                    self.line(format!("br label %{label}"));
                    return Ok(false);
                }
                StmtKind::Foreach {
                    binding,
                    source,
                    body,
                } => self.foreach(binding, source, body)?,
                StmtKind::Destructure { fields, value, .. } => self.destructure(fields, value)?,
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
                StmtKind::Bind {
                    name,
                    init,
                    annotation,
                    ..
                } => {
                    let slot = if let Some(target) = annotation {
                        // The initializer keeps its own type, e.g. byte in
                        // `var n: int = b'A'`. All later stores use the binding's type.
                        let slot = self.slot(target.ty.clone());
                        self.transfer(&slot, init)?;
                        slot
                    } else {
                        self.init(init)?
                    };
                    self.bind(name, slot);
                }
                StmtKind::Assign { target, op, value } => {
                    let mark = self.frame.cleanups.len();
                    if let ExprKind::Index(base, index) = &target.kind {
                        self.locate(target.span)?;
                        if self.ty(base)?.table().is_some() {
                            self.table_set(base, index, value, target.span)?;
                        } else {
                            self.list_set(base, index, value, target.span)?;
                        }
                        self.unwind(mark);
                        continue;
                    }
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
                    let borrowed = binding.is_some() && self.borrows_element(condition);
                    let slot = if borrowed {
                        self.place(condition)?
                    } else {
                        self.init(condition)?
                    };
                    let cond = if binding.is_none() {
                        self.load(&slot)
                    } else if matches!(slot.ty, Ty::Shared(..)) {
                        let handle = self.load(&slot);
                        self.result(format!("icmp ne ptr {handle}, null"))
                    } else {
                        self.present(&slot)
                    };
                    let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
                    self.line(format!("br i1 {cond}, label %{yes}, label %{no}"));
                    self.label(&yes);
                    let bound = if let Some(n) = binding {
                        let payload = if let Ty::Shared(target, _) = slot.ty {
                            // A capture of this binding sees its refined type.
                            Slot {
                                ty: Ty::Shared(target, false),
                                addr: slot.addr,
                            }
                        } else {
                            self.some_payload(&slot)?
                        };
                        Some(Local {
                            name: n.clone(),
                            slot: payload,
                            element: borrowed,
                        })
                    } else {
                        None
                    };
                    let then_live = self.block(then_block, bound)?;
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
                    self.frame.loops.push(LoopTarget {
                        next: head.clone(),
                        done: done.clone(),
                        mark: self.frame.cleanups.len(),
                    });
                    self.line(format!("br label %{head}"));
                    self.label(&head);
                    let cond = self.init(condition)?;
                    let cond = self.load(&cond);
                    self.line(format!("br i1 {cond}, label %{enter}, label %{done}"));
                    self.label(&enter);
                    if self.block(body, None)? {
                        self.line(format!("br label %{head}"));
                    }
                    self.frame.loops.pop();
                    self.label(&done);
                }
            }
        }
        Ok(true)
    }

    fn destructure(&mut self, fields: &[(Name, Name)], value: &Expr) -> IrResult<()> {
        // init produces an independent snapshot or consumes an explicit move.
        // Split its cleanup obligations, never register the aggregate itself.
        let record = self.init(value)?;
        let Ty::Named(name) = &record.ty else {
            return Err("expected record in destructuring".into());
        };
        let decl = self.module.types[name.as_str()];
        let mut ignored = Vec::new();
        for (i, field) in decl.fields.iter().enumerate() {
            let (_, binding) = fields
                .iter()
                .find(|(n, _)| n.text == field.name.text)
                .ok_or_else(|| format!("missing field {}", field.name.text))?;
            let slot = self.field(&record, i);
            if binding.text == "_" {
                ignored.push(slot);
            } else {
                self.bind(binding, slot);
            }
        }
        for slot in ignored.iter().rev() {
            self.drop_slot(slot);
        }
        Ok(())
    }

    fn foreach(&mut self, binding: &Name, source: &Expr, body: &Block) -> IrResult<()> {
        self.for_each_element(source, |e, slot| {
            e.block(
                body,
                Some(Local {
                    name: binding.clone(),
                    element: true,
                    slot,
                }),
            )
        })
    }

    // Evaluate the source once. The element is borrowed. The receiver
    // (including a possible temporary or GC root) lives across continue and
    // dies at done, before the next statement or spread item is evaluated.
    pub(super) fn for_each_element(
        &mut self,
        source: &Expr,
        emit: impl FnOnce(&mut Self, Slot) -> IrResult<bool>,
    ) -> IrResult<()> {
        let outer = self.frame.cleanups.len();
        let receiver = self.place(source)?;
        let (ty, data, count, stride) = if let Some((key, value, _)) = receiver.ty.table() {
            let element = if value.is_some() {
                self.module
                    .facts
                    .table_pairs
                    .get(&receiver.ty)
                    .ok_or("missing dictionary entry layout")?
            } else {
                key
            };
            let handle = self.load(&receiver);
            let count = self.result(format!("call i32 @lite_table_count(ptr {handle})"));
            let count = self.result(format!("zext i32 {count} to i64"));
            (element.clone(), handle, count, None)
        } else {
            let view = self.list_view(&receiver)?;
            let Ty::ListView(element) = &view.ty else {
                return Err("expected collection view".into());
            };
            let stride = self.module.stride(element);
            let pair = self.load(&view);
            let data = self.result(format!("extractvalue %View {pair}, 0"));
            let count = self.result(format!("extractvalue %View {pair}, 1"));
            ((**element).clone(), data, count, Some(stride))
        };
        let cursor = self.alloca("i64");
        self.line(format!("store i64 0, ptr {cursor}"));
        let (head, enter, done) = (self.fresh(), self.fresh(), self.fresh());
        self.line(format!("br label %{head}"));
        self.label(&head);
        let i = self.result(format!("load i64, ptr {cursor}"));
        let valid = self.result(format!("icmp ult i64 {i}, {count}"));
        self.line(format!("br i1 {valid}, label %{enter}, label %{done}"));
        self.label(&enter);
        let addr = if let Some(stride) = stride {
            let offset = self.result(format!("mul i64 {i}, {stride}"));
            self.result(format!("getelementptr i8, ptr {data}, i64 {offset}"))
        } else {
            let index = self.result(format!("trunc i64 {i} to i32"));
            self.result(format!(
                "call ptr @lite_table_entry(ptr {data}, i32 {index})"
            ))
        };
        let next = self.result(format!("add i64 {i}, 1"));
        self.line(format!("store i64 {next}, ptr {cursor}"));

        self.frame.loops.push(LoopTarget {
            next: head.clone(),
            done: done.clone(),
            mark: self.frame.cleanups.len(),
        });
        if emit(self, Slot { ty, addr })? {
            self.line(format!("br label %{head}"));
        }
        self.frame.loops.pop();
        self.label(&done);
        self.unwind(outer);
        Ok(())
    }
}
