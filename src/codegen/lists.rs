//! List and builder handles share one runtime representation. Views borrow
//! the buffer and carry the current length, never the owning handle.
use super::*;

pub(super) const DECLS: &str = r#"
declare ptr @lite_list_new(i64, i64, ptr, ptr)
declare void @lite_list_retain(ptr)
declare void @lite_list_release(ptr)
declare i32 @lite_list_count(ptr)
declare i32 @lite_list_capacity(ptr)
declare void @lite_list_view(ptr, ptr)
declare i32 @lite_list_offset(i32, i32, ptr)
declare ptr @lite_list_at(ptr, i64, i32, ptr)
declare void @lite_list_range(ptr, ptr, i64, i32, i32, ptr)
declare ptr @lite_list_copy(ptr, i64, i64, ptr, ptr)
declare void @lite_list_reserve(ptr, i32, ptr)
declare void @lite_list_add(ptr, ptr)
declare void @lite_list_set(ptr, i32, ptr, ptr)
declare void @lite_list_remove(ptr, ptr, ptr)
declare void @lite_list_clear(ptr)
"#;

fn element(ty: &Ty) -> IrResult<&Ty> {
    match ty {
        Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => Ok(t),
        _ => Err(format!("expected a list, got {ty}")),
    }
}

impl Emitter<'_, '_> {
    fn list_layout_args(&mut self, ty: &Ty) -> IrResult<String> {
        let (stride, align, retain, release) = self.module.list_ops(element(ty)?);
        Ok(format!(
            "i64 {stride}, i64 {align}, ptr {retain}, ptr {release}"
        ))
    }

    fn list_new(&mut self, dst: &Slot) -> IrResult<String> {
        let layout = self.list_layout_args(&dst.ty)?;
        let handle = self.result(format!("call ptr @lite_list_new({layout})"));
        self.store(dst, &handle);
        Ok(handle)
    }

    pub(super) fn list_static(
        &mut self,
        dst: &Slot,
        method: Option<&str>,
        args: &[Arg],
        span: Span,
    ) -> IrResult<()> {
        match (method, args) {
            (None, []) => {
                self.list_new(dst)?;
            }
            (Some("From"), [arg]) if arg.mode == Mode::Move => self.take(dst, &arg.expr)?,
            _ => return Err(format!("invalid list constructor at byte {}", span.start)),
        }
        Ok(())
    }

    // The C ABI copies one byte even for empty records. A zero-sized LLVM
    // alloca (or a field at the end of a record) need not provide that byte.
    fn list_element_slot(&mut self, ty: &Ty, dst: Option<&Slot>) -> Slot {
        if matches!(ty, Ty::Named(_)) && self.module.stride(ty) == 1 {
            let addr = self.alloca("i8");
            self.line(format!("store i8 0, ptr {addr}"));
            Slot {
                ty: ty.clone(),
                addr,
            }
        } else {
            dst.cloned().unwrap_or_else(|| self.slot(ty.clone()))
        }
    }

    pub(super) fn list_literal(&mut self, dst: &Slot, items: &[Expr], span: Span) -> IrResult<()> {
        let handle = self.list_new(dst)?;
        if items.is_empty() {
            return Ok(());
        }
        let len = i32::try_from(items.len()).map_err(|_| "too many list elements")?;
        let site = self.module.site(span)?;
        self.line(format!(
            "call void @lite_list_reserve(ptr {handle}, i32 {len}, ptr {site})"
        ));
        // A failing item unwinds the initialized prefix via the list itself.
        // On success each Add consumes the scratch slot immediately.
        let mark = self.frame.cleanups.len();
        self.own(dst);
        let value = self.list_element_slot(element(&dst.ty)?, None);
        for item in items {
            if let ExprKind::Spread(source) = &item.kind {
                self.for_each_element(source, |e, borrowed| {
                    // Add consumes one reference. Transfer a new reference,
                    // never the original owner's. Byte promotion needs a
                    // wider slot, while a matching layout can be read in situ.
                    let addr = if borrowed.ty == value.ty {
                        e.adjust(&borrowed, "retain");
                        &borrowed.addr
                    } else if borrowed.ty == Ty::Byte && value.ty == Ty::Int {
                        e.move_to(&value, &borrowed);
                        &value.addr
                    } else {
                        return Err(format!(
                            "invalid list spread of {} into {}",
                            borrowed.ty, dst.ty
                        ));
                    };
                    e.line(format!(
                        "call void @lite_list_add(ptr {handle}, ptr {addr})"
                    ));
                    Ok(true)
                })?;
                continue;
            }
            self.transfer(&value, item)?;
            self.line(format!(
                "call void @lite_list_add(ptr {handle}, ptr {})",
                value.addr
            ));
        }
        self.frame.cleanups.truncate(mark);
        Ok(())
    }

    pub(super) fn list_view(&mut self, receiver: &Slot) -> IrResult<Slot> {
        if matches!(receiver.ty, Ty::ListView(_)) {
            return Ok(receiver.clone());
        }
        let view = self.slot(Ty::ListView(Box::new(element(&receiver.ty)?.clone())));
        let handle = self.load(receiver);
        self.line(format!(
            "call void @lite_list_view(ptr {}, ptr {handle})",
            view.addr
        ));
        Ok(view)
    }

    fn list_count(&mut self, receiver: &Slot) -> String {
        let value = self.load(receiver);
        if matches!(receiver.ty, Ty::ListView(_)) {
            let count = self.result(format!("extractvalue %View {value}, 1"));
            self.result(format!("trunc i64 {count} to i32"))
        } else {
            self.result(format!("call i32 @lite_list_count(ptr {value})"))
        }
    }

    pub(super) fn list_property(&mut self, dst: &Slot, base: &Expr, name: &str) -> IrResult<()> {
        let receiver = self.place(base)?;
        let value = match name {
            "Count" => self.list_count(&receiver),
            "Capacity" => {
                let handle = self.load(&receiver);
                self.result(format!("call i32 @lite_list_capacity(ptr {handle})"))
            }
            _ => return Err(format!("unknown list property {name}")),
        };
        self.store(dst, &value);
        Ok(())
    }

    fn list_bound(&mut self, receiver: &Slot, expr: &Expr, span: Span) -> IrResult<String> {
        if let ExprKind::FromEnd(offset) = &expr.kind {
            let slot = self.place(offset)?;
            let offset = self.load_as(&slot, &Ty::Int);
            let count = self.list_count(receiver);
            let site = self.module.site(span)?;
            return Ok(self.result(format!(
                "call i32 @lite_list_offset(i32 {count}, i32 {offset}, ptr {site})"
            )));
        }
        let slot = self.place(expr)?;
        Ok(self.load_as(&slot, &Ty::Int))
    }

    pub(super) fn list_index(
        &mut self,
        dst: &Slot,
        base: &Expr,
        index: &Expr,
        span: Span,
    ) -> IrResult<()> {
        let receiver = self.place(base)?;
        self.list_read(dst, &receiver, index, false, span)
    }

    fn list_read(
        &mut self,
        dst: &Slot,
        receiver: &Slot,
        index: &Expr,
        optional: bool,
        span: Span,
    ) -> IrResult<()> {
        let index = self.list_bound(receiver, index, span)?;
        let done = if optional {
            let count = self.list_count(receiver);
            // Unsigned comparison rejects negative indices as well.
            let valid = self.result(format!("icmp ult i32 {index}, {count}"));
            let (some, none, done) = (self.fresh(), self.fresh(), self.fresh());
            self.line(format!("br i1 {valid}, label %{some}, label %{none}"));
            self.label(&none);
            self.construct(dst, "None", None)?;
            self.line(format!("br label %{done}"));
            self.label(&some);
            Some(done)
        } else {
            None
        };
        let view = self.list_view(receiver)?;
        let ty = element(&receiver.ty)?.clone();
        let stride = self.module.stride(&ty);
        let site = self.module.site(span)?;
        let addr = self.result(format!(
            "call ptr @lite_list_at(ptr {}, i64 {stride}, i32 {index}, ptr {site})",
            view.addr
        ));
        // Keep the result alive across a temporary receiver's cleanup, a
        // builder mutation, or destruction of the original list.
        let item = Slot { ty, addr };
        self.adjust(&item, "retain");
        if let Some(done) = done {
            self.construct(dst, "Some", Some(&item))?;
            self.line(format!("br label %{done}"));
            self.label(&done);
        } else {
            self.move_to(dst, &item);
        }
        Ok(())
    }

    pub(super) fn list_slice(
        &mut self,
        dst: &Slot,
        base: &Expr,
        start: Option<&Expr>,
        end: Option<&Expr>,
        span: Span,
    ) -> IrResult<()> {
        let receiver = self.place(base)?;
        self.list_range(dst, &receiver, start, end, span)
    }

    fn list_range(
        &mut self,
        dst: &Slot,
        receiver: &Slot,
        start: Option<&Expr>,
        end: Option<&Expr>,
        span: Span,
    ) -> IrResult<()> {
        let start = match start {
            Some(expr) => self.list_bound(receiver, expr, span)?,
            None => "0".into(),
        };
        let end = match end {
            Some(expr) => self.list_bound(receiver, expr, span)?,
            None => self.list_count(receiver),
        };
        let view = self.list_view(receiver)?;
        let stride = self.module.stride(element(&receiver.ty)?);
        let site = self.module.site(span)?;
        self.line(format!(
            "call void @lite_list_range(ptr {}, ptr {}, i64 {stride}, i32 {start}, i32 {end}, ptr {site})",
            dst.addr, view.addr
        ));
        Ok(())
    }

    fn list_copy(&mut self, dst: &Slot, view: &Slot) -> IrResult<()> {
        let layout = self.list_layout_args(&dst.ty)?;
        let handle = self.result(format!(
            "call ptr @lite_list_copy(ptr {}, {layout})",
            view.addr
        ));
        self.store(dst, &handle);
        Ok(())
    }

    pub(super) fn list_set(
        &mut self,
        base: &Expr,
        index: &Expr,
        value: &Expr,
        span: Span,
    ) -> IrResult<()> {
        let receiver = self.place(base)?;
        self.list_write(&receiver, Some(index), value, span)
    }

    fn list_write(
        &mut self,
        receiver: &Slot,
        index: Option<&Expr>,
        value: &Expr,
        span: Span,
    ) -> IrResult<()> {
        let handle = self.load(receiver);
        let index = index
            .map(|expr| self.list_bound(receiver, expr, span))
            .transpose()?;
        let item = self.list_element_slot(element(&receiver.ty)?, None);
        self.transfer(&item, value)?;
        if let Some(index) = index {
            let site = self.module.site(span)?;
            self.line(format!(
                "call void @lite_list_set(ptr {handle}, i32 {index}, ptr {}, ptr {site})",
                item.addr
            ));
        } else {
            self.line(format!(
                "call void @lite_list_add(ptr {handle}, ptr {})",
                item.addr
            ));
        }
        Ok(())
    }

    pub(super) fn list_method(
        &mut self,
        dst: &Slot,
        receiver: &Slot,
        name: &str,
        args: &[Arg],
        span: Span,
    ) -> IrResult<()> {
        match (name, args) {
            ("Get" | "TryGet", [index]) => {
                self.list_read(dst, receiver, &index.expr, name == "TryGet", span)
            }
            ("IsValidIndex", [index]) => {
                let index = self.list_bound(receiver, &index.expr, span)?;
                let count = self.list_count(receiver);
                let valid = self.result(format!("icmp ult i32 {index}, {count}"));
                self.store(dst, &valid);
                Ok(())
            }
            ("IsValidRange", [start, end]) => {
                let start = self.list_bound(receiver, &start.expr, span)?;
                let end = self.list_bound(receiver, &end.expr, span)?;
                let count = self.list_count(receiver);
                let ordered = self.result(format!("icmp ule i32 {start}, {end}"));
                let bounded = self.result(format!("icmp ule i32 {end}, {count}"));
                let valid = self.result(format!("and i1 {ordered}, {bounded}"));
                self.store(dst, &valid);
                Ok(())
            }
            ("View", [start, end]) => {
                self.list_range(dst, receiver, Some(&start.expr), Some(&end.expr), span)
            }
            ("Slice", [start, end]) => {
                let view = self.slot(Ty::ListView(Box::new(element(&receiver.ty)?.clone())));
                self.list_range(&view, receiver, Some(&start.expr), Some(&end.expr), span)?;
                self.list_copy(dst, &view)
            }
            ("ToList" | "ToOwned", []) => {
                let view = self.list_view(receiver)?;
                self.list_copy(dst, &view)
            }
            ("Add", [value]) => self.list_write(receiver, None, &value.expr, span),
            ("Set", [index, value]) => {
                self.list_write(receiver, Some(&index.expr), &value.expr, span)
            }
            ("RemoveLast", []) => {
                let handle = self.load(receiver);
                let site = self.module.site(span)?;
                let out = self.list_element_slot(&dst.ty, Some(dst));
                self.line(format!(
                    "call void @lite_list_remove(ptr {handle}, ptr {}, ptr {site})",
                    out.addr
                ));
                if out.addr != dst.addr {
                    self.move_to(dst, &out);
                }
                Ok(())
            }
            ("Reserve", [capacity]) => {
                let handle = self.load(receiver);
                let total = self.list_bound(receiver, &capacity.expr, span)?;
                let site = self.module.site(span)?;
                self.line(format!(
                    "call void @lite_list_reserve(ptr {handle}, i32 {total}, ptr {site})"
                ));
                Ok(())
            }
            ("Clear", []) => {
                let handle = self.load(receiver);
                self.line(format!("call void @lite_list_clear(ptr {handle})"));
                Ok(())
            }
            _ => Err(format!("invalid list method {name} at byte {}", span.start)),
        }
    }
}
