use super::*;

impl Emitter<'_, '_> {
    pub(super) fn block_value(&mut self, block: &Block, dst: &Slot) -> IrResult<()> {
        let done = self.fresh();
        self.frame.yields.push(YieldTarget {
            dst: dst.clone(),
            done: done.clone(),
            mark: self.frame.cleanups.len(),
        });
        if self.block(block, None)? {
            // Only statically unreachable control flow can fall through.
            self.line("unreachable");
        }
        self.frame.yields.pop();
        self.label(&done);
        Ok(())
    }

    fn variant(&self, ty: &Ty, path: &str) -> IrResult<(usize, Option<Ty>)> {
        let Ty::Named(name) = ty else {
            return Err(format!("invalid enum {ty}"));
        };
        let case = path.rsplit('.').next().unwrap();
        self.module.enums[name.as_str()]
            .variants
            .iter()
            .enumerate()
            .find(|(_, v)| v.name.text == case)
            .map(|(i, v)| (i, v.payload.as_ref().map(|p| p.ty.clone())))
            .ok_or_else(|| format!("unknown variant {ty}.{case}"))
    }

    fn payload(&mut self, slot: &Slot, ty: Ty) -> Slot {
        let addr = self.result(format!(
            "getelementptr {}, ptr {}, i32 0, i32 1",
            llvm(&slot.ty),
            slot.addr
        ));
        Slot { ty, addr }
    }

    pub(super) fn present(&mut self, option: &Slot) -> String {
        let tag = self.result(format!("load i32, ptr {}", option.addr));
        self.result(format!("icmp eq i32 {tag}, 0"))
    }

    pub(super) fn some_payload(&mut self, option: &Slot) -> IrResult<Slot> {
        let (_, ty) = self.variant(&option.ty, "Some")?;
        Ok(self.payload(option, ty.ok_or("missing Some payload")?))
    }

    pub(super) fn coalesce(&mut self, dst: &Slot, left: &Expr, right: &Expr) -> IrResult<()> {
        // Consume the snapshot directly. None has no active resources.
        let option = self.init(left)?;
        let present = self.present(&option);
        let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
        self.line(format!("br i1 {present}, label %{yes}, label %{no}"));
        self.label(&yes);
        let payload = self.some_payload(&option)?;
        self.move_to(dst, &payload);
        self.line(format!("br label %{done}"));
        self.label(&no);
        self.transfer(dst, right)?;
        self.line(format!("br label %{done}"));
        self.label(&done);
        Ok(())
    }

    pub(super) fn optional_member(
        &mut self,
        dst: &Slot,
        base: &Expr,
        name: &Name,
        args: Option<&[Arg]>,
        span: Span,
    ) -> IrResult<()> {
        let option = if self.borrows_element(base) {
            self.place(base)?
        } else {
            self.temp(base)?
        };
        let present = self.present(&option);
        let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
        self.line(format!("br i1 {present}, label %{yes}, label %{no}"));
        self.label(&no);
        self.construct(dst, "None", None)?;
        self.line(format!("br label %{done}"));
        self.label(&yes);
        // Both argument evaluation and its cleanup are inside this branch.
        let mark = self.frame.cleanups.len();
        let receiver = self.some_payload(&option)?;
        if let Some(args) = args {
            // An already optional result flows directly to dst. Otherwise
            // wrap exactly once, even if the receiver is itself nested.
            let flattened = match &receiver.ty {
                Ty::Named(n) => self
                    .module
                    .functions
                    .get(&format!("{n}.{}", name.text))
                    .is_some_and(|f| f.ret.ty == dst.ty),
                Ty::List(t) => name.text == "TryGet" || (name.text == "Get" && **t == dst.ty),
                ty => ty.table().is_some_and(|(_, value, _)| {
                    matches!(name.text.as_str(), "TryGet" | "TryGetView")
                        || (name.text == "Get" && value == Some(&dst.ty))
                }),
            };
            if flattened {
                self.method(&receiver, &name.text, args, dst, span)?;
            } else {
                let (_, ty) = self.variant(&dst.ty, "Some")?;
                let result = self.slot(ty.ok_or("missing optional result type")?);
                self.method(&receiver, &name.text, args, &result, span)?;
                self.construct(dst, "Some", Some(&result))?;
            }
        } else if matches!(receiver.ty, Ty::Named(_)) {
            let field = self.member(&receiver, name)?;
            self.adjust(&field, "retain");
            if field.ty == dst.ty {
                self.move_to(dst, &field);
            } else {
                self.construct(dst, "Some", Some(&field))?;
            }
        } else {
            let value = self.load(&receiver);
            let operation = match receiver.ty {
                Ty::String => format!("call i32 @lite_bytes(ptr {value})"),
                Ty::Char => format!("call i32 @lite_utf8_length(i32 {value})"),
                Ty::List(_) => format!("call i32 @lite_list_count(ptr {value})"),
                ref ty if ty.table().is_some() => {
                    format!("call i32 @lite_table_count(ptr {value})")
                }
                _ => return Err(format!("invalid optional property {}", name.text)),
            };
            let result = self.slot(Ty::Int);
            let n = self.result(operation);
            self.store(&result, &n);
            self.construct(dst, "Some", Some(&result))?;
        }
        self.unwind(mark);
        self.line(format!("br label %{done}"));
        self.label(&done);
        Ok(())
    }

    // Move a previously evaluated payload into a fresh enum. Clear the rest
    // of the union so even scalar payloads can safely be copied as i64 words.
    pub(super) fn construct(
        &mut self,
        dst: &Slot,
        path: &str,
        value: Option<&Slot>,
    ) -> IrResult<()> {
        let (tag, ty) = self.variant(&dst.ty, path)?;
        self.store(dst, "zeroinitializer");
        self.line(format!("store i32 {tag}, ptr {}", dst.addr));
        if let Some(ty) = ty {
            let field = self.payload(dst, ty);
            self.move_to(&field, value.ok_or("missing payload")?);
        }
        Ok(())
    }

    pub(super) fn fail(&mut self, value: &Slot, mapping: Option<&Name>) -> IrResult<()> {
        let error = self
            .function
            .throws
            .as_ref()
            .ok_or("missing throws declaration")?;
        let dst = Slot {
            ty: error.ty.clone(),
            addr: "%error".to_owned(),
        };
        if let Some(mapping) = mapping {
            self.construct(&dst, &mapping.text, Some(value))?;
        } else {
            self.move_to(&dst, value);
        }
        self.finish("ret i32 0");
        Ok(())
    }

    // Argument temporaries end after the call on both paths. Ownership of
    // exactly one result is transferred to the branch that observes its tag.
    fn fallible(&mut self, call: &Expr, dst: &Slot) -> IrResult<(String, Slot)> {
        let ExprKind::Call(callee, args) = &call.kind else {
            return Err("expected fallible call".into());
        };
        let ty = self
            .module
            .facts
            .throws
            .get(&call.span)
            .ok_or("missing call error type")?;
        let error = self.slot(ty.clone());
        let mark = self.frame.cleanups.len();
        let parent = self.frame.location;
        self.locate(call.span)?;
        let flag = self.fallible_call(callee, args, dst, &error, call.span)?;
        self.unwind(mark);
        self.frame.location = parent;
        Ok((flag, error))
    }

    pub(super) fn propagate(
        &mut self,
        call: &Expr,
        mapping: Option<&Name>,
        dst: &Slot,
    ) -> IrResult<()> {
        let (flag, error) = self.fallible(call, dst)?;
        let (success, failure) = (self.fresh(), self.fresh());
        let ok = self.result(format!("icmp ne i32 {flag}, 0"));
        self.line(format!("br i1 {ok}, label %{success}, label %{failure}"));
        self.label(&failure);
        self.fail(&error, mapping)?;
        self.label(&success);
        Ok(())
    }

    pub(super) fn match_arms<T>(
        &mut self,
        subject: &Expr,
        arms: &[Arm<T>],
        mut emit: impl FnMut(&mut Self, &T) -> IrResult<bool>,
    ) -> IrResult<bool> {
        let borrowed = self.borrows_element(subject);
        let (value, tag, error) = if self.module.facts.throws.contains_key(&subject.span) {
            let dst = self.slot(self.ty(subject)?);
            let (flag, error) = self.fallible(subject, &dst)?;
            (dst, flag, Some(error))
        } else {
            let value = if borrowed {
                self.place(subject)?
            } else {
                self.init(subject)?
            };
            let tag = self.result(format!("load i32, ptr {}", value.addr));
            (value, tag, None)
        };
        let (bad, done) = (self.fresh(), self.fresh());
        // Attach metadata once, after the complete switch instruction.
        writeln!(self.frame.body, "  switch i32 {tag}, label %{bad} [").unwrap();
        let mut labels = Vec::new();
        for arm in arms {
            let pattern = &arm.pattern.text;
            let (tag, payload) = if error.is_some() {
                (usize::from(pattern == "Ok"), None)
            } else {
                self.variant(&value.ty, pattern)?
            };
            let label = self.fresh();
            writeln!(self.frame.body, "    i32 {tag}, label %{label}").unwrap();
            labels.push((label, tag, payload));
        }
        self.line("]");
        self.label(&bad);
        self.line("unreachable");
        let mut falls_through = false;
        let parent = self.frame.location;
        for (arm, (label, tag, payload)) in arms.iter().zip(labels) {
            self.locate(arm.pattern.span)?;
            self.label(&label);
            let mark = self.frame.cleanups.len();
            let locals = self.frame.locals.len();
            // Consume only the snapshot's active payload. A foreach element
            // belongs to its collection, even when the pattern ignores it.
            let active = if let Some(error) = &error {
                Some(if tag == 1 {
                    value.clone()
                } else {
                    error.clone()
                })
            } else {
                payload.map(|ty| self.payload(&value, ty))
            };
            if let Some(slot) = active {
                if !borrowed {
                    self.own(&slot);
                }
                if let Some(binding) = &arm.binding
                    && binding.text != "_"
                {
                    self.frame.locals.push(Local {
                        name: binding.clone(),
                        slot,
                        element: borrowed,
                    });
                }
            }
            if emit(self, &arm.body)? {
                self.emit_cleanup(mark);
                self.line(format!("br label %{done}"));
                falls_through = true;
            }
            self.frame.locals.truncate(locals);
            self.frame.cleanups.truncate(mark);
        }
        self.frame.location = parent;
        if falls_through {
            self.label(&done);
        }
        Ok(falls_through)
    }
}
