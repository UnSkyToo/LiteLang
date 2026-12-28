use super::*;

fn collection_type(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Generic(name, _) if matches!(&name.kind,
        ExprKind::Name(n) if matches!(n.text.as_str(), "List" | "ListBuilder" |
            "Dictionary" | "DictionaryBuilder" | "Set" | "SetBuilder")))
}

impl Emitter<'_, '_> {
    fn take_builder(&mut self, expr: &Expr) -> IrResult<String> {
        let src = self.place(expr)?;
        let builder = self.load(&src);
        // A move may occur on just one branch. The common drop tolerates NULL.
        self.store(&src, "null");
        Ok(builder)
    }

    pub(super) fn call(
        &mut self,
        callee: &Expr,
        args: &[Arg],
        dst: &Slot,
        span: Span,
    ) -> IrResult<()> {
        if self.module.facts.indirect.contains(&span) {
            let call = self.indirect_call(callee, args, dst, None)?;
            self.invoke(dst, call);
            return Ok(());
        }
        match &callee.kind {
            ExprKind::OptionalMember(base, name) => {
                self.optional_member(dst, base, name, Some(args), span)?;
            }
            _ if collection_type(callee) => self.collection_static(dst, None, args, span)?,
            ExprKind::Member(base, method) if collection_type(base) => {
                self.collection_static(dst, Some(&method.text), args, span)?;
            }
            ExprKind::Name(n) if n.text == "print" => {
                let arg = self.place(&args[0].expr)?;
                let s = self.load(&arg);
                self.line(format!("call void @lite_print(ptr {s})"));
            }
            ExprKind::Name(n) if n.text == "StringBuilder" => {
                let b = self.result("call ptr @lite_builder()".into());
                self.store(dst, &b);
            }
            ExprKind::Name(n) if self.module.types.contains_key(n.text.as_str()) => {
                // A later argument can exit the function. Register each
                // initialized field until the whole object can be moved.
                let mark = self.frame.cleanups.len();
                for (i, arg) in args.iter().enumerate() {
                    let field = self.field(dst, i);
                    if arg.mode == Mode::Move {
                        self.take(&field, &arg.expr)?;
                    } else {
                        self.transfer(&field, &arg.expr)?;
                    }
                    self.own(&field);
                }
                self.frame.cleanups.truncate(mark);
            }
            ExprKind::Member(base, method) if self.enum_name(base) => {
                let payload = self.init(&args[0].expr)?;
                self.construct(dst, &method.text, Some(&payload))?;
            }
            ExprKind::Member(base, _) if matches!(&base.kind, ExprKind::Name(n) if n.text == "string") =>
            {
                let b = self.take_builder(&args[0].expr)?;
                let s = self.result(format!("call ptr @lite_finish(ptr {b})"));
                self.store(dst, &s);
            }
            ExprKind::Member(base, method) => {
                let receiver = self.place(base)?;
                self.method(&receiver, &method.text, args, dst, span)?;
            }
            ExprKind::Name(n) => {
                let call = self.user_call(&n.text, None, args, dst, None)?;
                self.invoke(dst, call);
            }
            _ => return Err(format!("invalid callee at byte {}", callee.span.start)),
        }
        Ok(())
    }

    fn collection_static(
        &mut self,
        dst: &Slot,
        method: Option<&str>,
        args: &[Arg],
        span: Span,
    ) -> IrResult<()> {
        if dst.ty.table().is_some() {
            self.table_static(dst, method, args, span)
        } else {
            self.list_static(dst, method, args, span)
        }
    }

    fn invoke(&mut self, dst: &Slot, call: String) {
        if matches!(dst.ty, Ty::Named(_) | Ty::Void) {
            self.line(format!("call void {call}"));
        } else {
            let value = self.result(format!("call {} {call}", llvm(&dst.ty)));
            self.store(dst, &value);
        }
    }

    pub(super) fn method(
        &mut self,
        receiver: &Slot,
        method: &str,
        args: &[Arg],
        dst: &Slot,
        span: Span,
    ) -> IrResult<()> {
        if let Ty::Named(name) = &receiver.ty {
            let call =
                self.user_call(&format!("{name}.{method}"), Some(receiver), args, dst, None)?;
            self.invoke(dst, call);
            Ok(())
        } else if is_list(&receiver.ty) {
            self.list_method(dst, receiver, method, args, span)
        } else if receiver.ty.table().is_some() {
            self.table_method(dst, receiver, method, args, span)
        } else {
            self.builtin(receiver, method, args, dst, span)
        }
    }

    pub(super) fn fallible_call(
        &mut self,
        callee: &Expr,
        args: &[Arg],
        dst: &Slot,
        error: &Slot,
        span: Span,
    ) -> IrResult<String> {
        if self.module.facts.indirect.contains(&span) {
            let call = self.indirect_call(callee, args, dst, Some(error))?;
            return Ok(self.result(format!("call i32 {call}")));
        }
        if let ExprKind::Member(base, _) = &callee.kind
            && matches!(&base.kind, ExprKind::Name(n) if matches!(n.text.as_str(),"byte" | "char"))
        {
            let input = self.int_arg(&args[0])?;
            let valid = if dst.ty == Ty::Byte {
                self.result(format!("icmp ule i32 {input}, 255"))
            } else {
                let range = self.result(format!("icmp ule i32 {input}, 1114111"));
                let offset = self.result(format!("sub i32 {input}, 55296"));
                let scalar = self.result(format!("icmp uge i32 {offset}, 2048"));
                self.result(format!("and i1 {range}, {scalar}"))
            };
            let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
            self.line(format!("br i1 {valid}, label %{yes}, label %{no}"));
            self.label(&yes);
            let value = if dst.ty == Ty::Byte {
                self.result(format!("trunc i32 {input} to i8"))
            } else {
                input.clone()
            };
            self.store(dst, &value);
            self.line(format!("br label %{done}"));
            self.label(&no);
            let field = self.field(error, 0);
            self.store(&field, &input);
            self.line(format!("br label %{done}"));
            self.label(&done);
            return Ok(self.result(format!("zext i1 {valid} to i32")));
        }
        let call = match &callee.kind {
            ExprKind::Name(n) => self.user_call(&n.text, None, args, dst, Some(error))?,
            ExprKind::Member(base, method) => {
                let receiver = self.place(base)?;
                let Ty::Named(n) = &receiver.ty else {
                    return Err("invalid receiver".into());
                };
                self.user_call(
                    &format!("{n}.{}", method.text),
                    Some(&receiver),
                    args,
                    dst,
                    Some(error),
                )?
            }
            _ => return Err(format!("invalid callee at byte {}", callee.span.start)),
        };
        Ok(self.result(format!("call i32 {call}")))
    }

    pub(super) fn result_params(dst: &Slot, error: Option<&Slot>) -> Vec<String> {
        let mut params = Vec::new();
        if matches!(dst.ty, Ty::Named(_)) || (error.is_some() && dst.ty != Ty::Void) {
            params.push(format!("ptr {}", dst.addr));
        }
        if let Some(error) = error {
            params.push(format!("ptr {}", error.addr));
        }
        params
    }

    fn user_call(
        &mut self,
        key: &str,
        receiver: Option<&Slot>,
        args: &[Arg],
        dst: &Slot,
        error: Option<&Slot>,
    ) -> IrResult<String> {
        let mut params = Self::result_params(dst, error);
        if self.module.callbacks.contains_key(key) {
            params.push("ptr null".into());
        }
        if let Some(receiver) = receiver {
            params.push(format!("ptr {}", receiver.addr));
        }
        let &f = self
            .module
            .functions
            .get(key)
            .ok_or_else(|| format!("unknown function {}", display_name(key)))?;
        let name = if f.external {
            match key {
                "std$io$RawRead" => "lite_io_read_full",
                "std$identity$RawNext" => "lite_next_identity",
                "std$io$RawWrite" => "lite_io_write",
                "std$io$RawFlush" => "lite_io_flush",
                "std$io$RawWriteErrorLine" => "lite_io_error_line",
                _ => crate::platform::binding(f)
                    .ok_or_else(|| format!("invalid external function {}", display_name(key)))?,
            }
            .to_owned()
        } else {
            format!("F.{key}")
        };
        self.call_arguments(
            &mut params,
            args,
            f.params.iter().map(|p| (p.mode, &p.ty.ty)),
        )?;
        Ok(format!("@{name}({})", params.join(", ")))
    }

    pub(super) fn call_arguments<'p>(
        &mut self,
        params: &mut Vec<String>,
        args: &[Arg],
        signature: impl ExactSizeIterator<Item = (Mode, &'p Ty)>,
    ) -> IrResult<()> {
        if args.len() != signature.len() {
            return Err("argument count differs from concrete signature".into());
        }
        let mut moved = vec![];
        for (arg, (mode, ty)) in args.iter().zip(signature) {
            if arg.mode != mode {
                return Err(format!("invalid argument mode at byte {}", arg.span.start));
            }
            let param = if mode == Mode::Move {
                // Ownership has left the binding but the callee has not
                // started. A failing later argument must drop this value.
                let pending = self.slot(ty.clone());
                self.take(&pending, &arg.expr)?;
                let mark = self.frame.cleanups.len();
                self.own(&pending);
                if self.frame.cleanups.len() > mark {
                    moved.push(mark);
                }
                pending.addr
            } else {
                let slot = self.place(&arg.expr)?;
                if slot.ty == Ty::Byte && *ty == Ty::Int {
                    let promoted = self.slot(Ty::Int);
                    self.move_to(&promoted, &slot);
                    promoted.addr
                } else {
                    slot.addr
                }
            };
            params.push(format!("ptr {param}"));
        }
        for index in moved.into_iter().rev() {
            self.frame.cleanups.remove(index);
        }
        Ok(())
    }

    fn int_arg(&mut self, arg: &Arg) -> IrResult<String> {
        let slot = self.place(&arg.expr)?;
        Ok(self.load_as(&slot, &Ty::Int))
    }

    fn builtin(
        &mut self,
        receiver: &Slot,
        method: &str,
        args: &[Arg],
        dst: &Slot,
        span: Span,
    ) -> IrResult<()> {
        let value = match method {
            "ToInt" => self.load_as(receiver, &Ty::Int),
            "Append" | "AppendChar" => {
                let arg = self.place(&args[0].expr)?;
                let b = self.load(receiver);
                let v = self.load(&arg);
                if method == "Append" {
                    self.line(format!("call void @lite_append(ptr {b}, ptr {v})"));
                } else {
                    self.line(format!("call void @lite_append_char(ptr {b}, i32 {v})"));
                }
                return Ok(());
            }
            "RuneCount" => {
                let s = self.load(receiver);
                self.result(format!("call i32 @lite_runes(ptr {s})"))
            }
            "IsBoundary" => {
                let i = self.int_arg(&args[0])?;
                let s = self.load(receiver);
                let v = self.result(format!("call i32 @lite_boundary(ptr {s}, i32 {i})"));
                self.result(format!("icmp ne i32 {v}, 0"))
            }
            "ByteAt" | "CharAtByte" => {
                let i = self.int_arg(&args[0])?;
                let view = if receiver.ty == Ty::String {
                    let addr = self.alloca("%View");
                    let s = self.load(receiver);
                    self.line(format!("call void @lite_view(ptr {addr}, ptr {s})"));
                    addr
                } else {
                    receiver.addr.clone()
                };
                let (line, col) = self.module.position(span)?;
                let op = if method == "ByteAt" {
                    "byte_at"
                } else {
                    "char_at"
                };
                let result = self.result(format!(
                    "call i32 @lite_{op}(ptr {view}, i32 {i}, i32 {line}, i32 {col})"
                ));
                if method == "ByteAt" {
                    self.result(format!("trunc i32 {result} to i8"))
                } else {
                    result
                }
            }
            "ViewBytes" | "SliceBytes" => {
                let start = self.int_arg(&args[0])?;
                let end = self.int_arg(&args[1])?;
                let s = self.load(receiver);
                let (line, col) = self.module.position(span)?;
                let addr = if method == "ViewBytes" {
                    dst.addr.clone()
                } else {
                    self.alloca("%View")
                };
                self.line(format!("call void @lite_view_range(ptr {addr}, ptr {s}, i32 {start}, i32 {end}, i32 {line}, i32 {col})"));
                if method == "ViewBytes" {
                    return Ok(());
                }
                self.result(format!("call ptr @lite_owned(ptr {addr})"))
            }
            "Equals" => {
                let arg = self.place(&args[0].expr)?;
                let s = self.load(&arg);
                let v = self.result(format!(
                    "call i32 @lite_view_equal(ptr {}, ptr {s})",
                    receiver.addr
                ));
                self.result(format!("icmp ne i32 {v}, 0"))
            }
            "ToOwned" => self.result(format!("call ptr @lite_owned(ptr {})", receiver.addr)),
            _ => return Err(format!("unknown method {method}")),
        };
        self.store(dst, &value);
        Ok(())
    }
}
