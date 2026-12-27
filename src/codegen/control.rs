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
        let flag = self.fallible_call(callee, args, dst, &error)?;
        self.unwind(mark);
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
        let (value, tag, error) = if self.module.facts.throws.contains_key(&subject.span) {
            let dst = self.slot(self.ty(subject)?);
            let (flag, error) = self.fallible(subject, &dst)?;
            (dst, flag, Some(error))
        } else {
            let value = self.init(subject)?;
            let tag = self.result(format!("load i32, ptr {}", value.addr));
            (value, tag, None)
        };
        let (bad, done) = (self.fresh(), self.fresh());
        self.line(format!("switch i32 {tag}, label %{bad} ["));
        let mut labels = Vec::new();
        for arm in arms {
            let pattern = &arm.pattern.text;
            let (tag, payload) = if error.is_some() {
                (usize::from(pattern == "Ok"), None)
            } else {
                self.variant(&value.ty, pattern)?
            };
            let label = self.fresh();
            self.line(format!("  i32 {tag}, label %{label}"));
            labels.push((label, tag, payload));
        }
        self.line("]");
        self.label(&bad);
        self.line("unreachable");
        let mut falls_through = false;
        for (arm, (label, tag, payload)) in arms.iter().zip(labels) {
            self.label(&label);
            let mark = self.frame.cleanups.len();
            let locals = self.frame.locals.len();
            // The subject is a snapshot. Consume only its active payload,
            // including when the pattern ignores it or the branch exits early.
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
                self.own(&slot);
                if let Some(binding) = &arm.binding
                    && binding.text != "_"
                {
                    self.frame.locals.push((binding.text.clone(), slot));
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
        if falls_through {
            self.label(&done);
        }
        Ok(falls_through)
    }
}
