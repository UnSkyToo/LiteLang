//! Ordered tables. The runtime borrows input slots, retaining only what it
//! stores. A successful lookup/removal hands the caller an owned value.
use super::*;

// Globals precede the on-demand declarations. LLVM needs a complete type
// when parsing the constant initializer.
const LAYOUT: &str = "{ i64, i64, i64, i64, ptr, ptr, ptr, ptr, ptr, ptr }";

pub(super) const DECLS: &str = r#"
declare ptr @lite_table_new(ptr)
declare void @lite_table_retain(ptr)
declare void @lite_table_release(ptr)
declare ptr @lite_table_copy(ptr)
declare i32 @lite_table_count(ptr)
declare i32 @lite_table_capacity(ptr)
declare void @lite_table_reserve(ptr, i32, ptr)
declare void @lite_table_clear(ptr)
declare ptr @lite_table_entry(ptr, i32)
declare i32 @lite_table_find(ptr, ptr, ptr, i32, ptr)
declare i32 @lite_table_find_view(ptr, ptr, ptr)
declare i32 @lite_table_put(ptr, ptr, ptr, ptr, i32, ptr)
declare i32 @lite_table_put_view(ptr, ptr, ptr, ptr)
declare i32 @lite_table_remove(ptr, ptr, ptr)
"#;

fn parts(ty: &Ty) -> IrResult<(&Ty, Option<&Ty>)> {
    ty.table()
        .map(|(key, value, _)| (key, value))
        .ok_or_else(|| format!("expected table, got {ty}"))
}

impl Module<'_> {
    fn table_layout(&mut self, ty: &Ty) -> IrResult<String> {
        let (key, value) = parts(ty)?;
        let (hash, equal) = self.key_ops(key);
        // A builder and its immutable counterpart share one descriptor.
        // Prefix descriptor IDs with '@' to keep them distinct from the
        // record names used for GC layouts.
        let (id, stride) = if value.is_some() {
            let Some(pair @ Ty::Named(name)) = self.facts.table_pairs.get(ty) else {
                return Err(format!("missing dictionary entry layout for {ty}"));
            };
            (format!("@table.layout.{name}"), self.stride(pair))
        } else {
            (
                format!("@table.layout.set.{}", hash.trim_start_matches('@')),
                self.stride(key),
            )
        };
        if !self.layouts.insert(id.clone()) {
            return Ok(id);
        }
        let (_, _, retain_key, release_key) = self.list_ops(key);
        let mut prefix = self.shape(key).ok_or("missing table key layout")?;
        let key_size = prefix.size;
        let (offset, size, retain, release) = if let Some(value) = value {
            let field = self.shape(value).ok_or("missing table value layout")?;
            prefix.pad(field.align)?;
            let (_, _, retain, release) = self.list_ops(value);
            // (offset, size) == (0, 0) denotes a set. With two empty
            // records the value has no bytes and can use a one-past offset.
            (
                prefix.size.max(usize::from(field.size == 0)),
                field.size,
                retain,
                release,
            )
        } else {
            (0, 0, "null".into(), "null".into())
        };
        writeln!(self.globals,
            "{id} = private unnamed_addr constant {LAYOUT} {{ i64 {stride}, i64 {key_size}, i64 {offset}, i64 {size}, ptr {hash}, ptr {equal}, ptr {retain_key}, ptr {release_key}, ptr {retain}, ptr {release} }}"
        ).unwrap();
        Ok(id)
    }
}

impl Emitter<'_, '_> {
    fn table_new(&mut self, dst: &Slot) -> IrResult<String> {
        let layout = self.module.table_layout(&dst.ty)?;
        let handle = self.result(format!("call ptr @lite_table_new(ptr {layout})"));
        self.store(dst, &handle);
        Ok(handle)
    }

    pub(super) fn table_static(
        &mut self,
        dst: &Slot,
        method: Option<&str>,
        args: &[Arg],
        span: Span,
    ) -> IrResult<()> {
        match (method, args) {
            (None, []) => {
                self.table_new(dst)?;
            }
            (Some("From"), [arg]) if arg.mode == Mode::Move => self.take(dst, &arg.expr)?,
            _ => return Err(format!("invalid table constructor at byte {}", span.start)),
        }
        Ok(())
    }

    pub(super) fn table_property(&mut self, dst: &Slot, base: &Expr, name: &str) -> IrResult<()> {
        let receiver = self.place(base)?;
        let handle = self.load(&receiver);
        let op = match name {
            "Count" => "count",
            "Capacity" => "capacity",
            _ => return Err(format!("unknown table property {name}")),
        };
        let value = self.result(format!("call i32 @lite_table_{op}(ptr {handle})"));
        self.store(dst, &value);
        Ok(())
    }

    // The C ABI reads the full slot width of the concrete key or value.
    fn table_arg(&mut self, slot: Slot, ty: &Ty) -> IrResult<String> {
        if slot.ty == *ty {
            Ok(slot.addr)
        } else if slot.ty == Ty::Byte && *ty == Ty::Int {
            let promoted = self.slot(Ty::Int);
            self.move_to(&promoted, &slot);
            Ok(promoted.addr)
        } else {
            Err(format!(
                "unexpected table argument {}, expected {ty}",
                slot.ty
            ))
        }
    }

    pub(super) fn table_literal(&mut self, dst: &Slot, items: &[Expr], span: Span) -> IrResult<()> {
        let handle = self.table_new(dst)?;
        if items.is_empty() {
            return Ok(());
        }
        let explicit = items
            .iter()
            .filter(|e| !matches!(e.kind, ExprKind::Spread(_)))
            .count();
        if explicit > 0 {
            let count = i32::try_from(explicit).map_err(|_| "too many table entries")?;
            let site = self.module.site(span)?;
            self.line(format!(
                "call void @lite_table_reserve(ptr {handle}, i32 {count}, ptr {site})"
            ));
        }
        // Until the literal succeeds the table owns every completed entry.
        // An early exit while evaluating a value must also drop its key.
        let outer = self.frame.cleanups.len();
        self.own(dst);
        for item in items {
            let mark = self.frame.cleanups.len();
            match &item.kind {
                ExprKind::Spread(source) => self.table_spread(dst, &handle, source, item.span)?,
                ExprKind::Pair(key, value) => {
                    self.table_write(None, dst, "Add", key, Some(value), item.span)?;
                }
                _ => self.table_write(None, dst, "Add", item, None, item.span)?,
            }
            self.unwind(mark);
        }
        self.frame.cleanups.truncate(outer);
        Ok(())
    }

    fn table_spread(&mut self, dst: &Slot, handle: &str, expr: &Expr, span: Span) -> IrResult<()> {
        let (key, value) = parts(&dst.ty)?;
        // Borrow each entry for the put. The loop keeps a temporary source
        // alive until all its entries have been visited in insertion order.
        self.for_each_element(expr, |e, entry| {
            let (key, value, mode) = if let Some(value) = value {
                let k = e.field(&entry, 0);
                let v = e.field(&entry, 1);
                (e.table_arg(k, key)?, e.table_arg(v, value)?, 1)
            } else {
                (e.table_arg(entry, key)?, "null".into(), 0)
            };
            let site = e.module.site(span)?;
            e.line(format!(
                "call i32 @lite_table_put(ptr {handle}, ptr {key}, ptr {value}, ptr null, i32 {mode}, ptr {site})"
            ));
            Ok(true)
        })
    }

    pub(super) fn table_index(
        &mut self,
        dst: &Slot,
        base: &Expr,
        index: &Expr,
        span: Span,
    ) -> IrResult<()> {
        let receiver = self.place(base)?;
        self.table_read(dst, &receiver, "Get", index, span)
    }

    pub(super) fn table_set(
        &mut self,
        base: &Expr,
        index: &Expr,
        value: &Expr,
        span: Span,
    ) -> IrResult<()> {
        let receiver = self.place(base)?;
        self.table_write(None, &receiver, "Set", index, Some(value), span)
    }

    pub(super) fn table_method(
        &mut self,
        dst: &Slot,
        receiver: &Slot,
        name: &str,
        args: &[Arg],
        span: Span,
    ) -> IrResult<()> {
        match (name, args) {
            (
                "Contains" | "ContainsKey" | "ContainsView" | "Get" | "TryGet" | "TryGetView"
                | "Remove",
                [key],
            ) => self.table_read(dst, receiver, name, &key.expr, span),
            ("Add", [key]) => self.table_write(Some(dst), receiver, name, &key.expr, None, span),
            ("Add" | "TryAdd" | "Insert" | "InsertView" | "Upsert", [key, value]) => self
                .table_write(
                    Some(dst),
                    receiver,
                    name,
                    &key.expr,
                    Some(&value.expr),
                    span,
                ),
            ("ToDictionary" | "ToSet", []) => {
                let handle = self.load(receiver);
                let copy = self.result(format!("call ptr @lite_table_copy(ptr {handle})"));
                self.store(dst, &copy);
                Ok(())
            }
            ("Clear", []) => {
                let handle = self.load(receiver);
                self.line(format!("call void @lite_table_clear(ptr {handle})"));
                Ok(())
            }
            ("Reserve", [capacity]) => {
                let handle = self.load(receiver);
                let n = self.place(&capacity.expr)?;
                let n = self.load_as(&n, &Ty::Int);
                let site = self.module.site(span)?;
                self.line(format!(
                    "call void @lite_table_reserve(ptr {handle}, i32 {n}, ptr {site})"
                ));
                Ok(())
            }
            _ => Err(format!(
                "invalid table method {name} at byte {}",
                span.start
            )),
        }
    }

    fn table_read(
        &mut self,
        dst: &Slot,
        receiver: &Slot,
        name: &str,
        key: &Expr,
        span: Span,
    ) -> IrResult<()> {
        let (key_ty, value_ty) = parts(&receiver.ty)?;
        let handle = self.load(receiver);
        let view = matches!(name, "ContainsView" | "TryGetView");
        let key = self.place(key)?;
        let key = self.table_arg(key, if view { &Ty::View } else { key_ty })?;
        let payload = match name {
            "TryGet" | "TryGetView" | "Remove" => value_ty.map(|ty| self.slot(ty.clone())),
            _ => None,
        };
        let required = name == "Get";
        let out = if required {
            dst.addr.as_str()
        } else {
            payload.as_ref().map_or("null", |v| v.addr.as_str())
        };
        let call = if name == "Remove" {
            format!("call i32 @lite_table_remove(ptr {handle}, ptr {key}, ptr {out})")
        } else if view {
            format!("call i32 @lite_table_find_view(ptr {handle}, ptr {key}, ptr {out})")
        } else {
            let site = if required {
                self.module.site(span)?
            } else {
                "null".into()
            };
            format!(
                "call i32 @lite_table_find(ptr {handle}, ptr {key}, ptr {out}, i32 {}, ptr {site})",
                i32::from(required)
            )
        };
        let found = self.result(call);
        if !required {
            let hit = self.result(format!("icmp ne i32 {found}, 0"));
            if let Some(value) = payload {
                self.table_result(dst, &hit, &value, false)?;
            } else {
                self.store(dst, &hit);
            }
        }
        Ok(())
    }

    fn table_write(
        &mut self,
        dst: Option<&Slot>,
        receiver: &Slot,
        name: &str,
        key: &Expr,
        value: Option<&Expr>,
        span: Span,
    ) -> IrResult<()> {
        let (key_ty, value_ty) = parts(&receiver.ty)?;
        let handle = self.load(receiver);
        let view = name == "InsertView";
        // Method arguments are borrowed through the call. A literal or
        // indexed assignment can rebind the key while evaluating the value.
        let key = if dst.is_none()
            && value.is_some()
            && !self.borrows_element(key)
            && !matches!(key.kind, ExprKind::String(_))
        {
            self.temp(key)?
        } else {
            self.place(key)?
        };
        let key = self.table_arg(key, if view { &Ty::View } else { key_ty })?;
        let value = match (value, value_ty) {
            (Some(expr), Some(ty)) => {
                let slot = self.place(expr)?;
                self.table_arg(slot, ty)?
            }
            (None, None) => "null".into(),
            _ => return Err(format!("invalid entry for {}", receiver.ty)),
        };
        let old = match name {
            "Insert" | "InsertView" | "Upsert" => value_ty.map(|ty| self.slot(ty.clone())),
            _ => None,
        };
        let out = old.as_ref().map_or("null", |v| v.addr.as_str());
        let inserted = if view {
            self.result(format!(
                "call i32 @lite_table_put_view(ptr {handle}, ptr {key}, ptr {value}, ptr {out})"
            ))
        } else {
            let mode = match name {
                "Add" if value_ty.is_some() => 1,
                "Upsert" => 2,
                "Set" => 3,
                _ => 0,
            };
            let site = if matches!(mode, 1 | 3) {
                self.module.site(span)?
            } else {
                "null".into()
            };
            self.result(format!(
                "call i32 @lite_table_put(ptr {handle}, ptr {key}, ptr {value}, ptr {out}, i32 {mode}, ptr {site})"
            ))
        };
        if let Some(dst) = dst {
            if let Some(old) = old {
                let hit = self.result(format!("icmp eq i32 {inserted}, 0"));
                self.table_result(dst, &hit, &old, name != "Upsert")?;
            } else if dst.ty == Ty::Bool {
                let added = self.result(format!("icmp ne i32 {inserted}, 0"));
                self.store(dst, &added);
            }
        }
        Ok(())
    }

    // The out slot is initialized only on a hit. Move it into the active
    // variant exactly once, even when the stored value is itself an Option.
    fn table_result(&mut self, dst: &Slot, hit: &str, value: &Slot, insert: bool) -> IrResult<()> {
        let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
        let (present, absent) = if insert {
            ("Existing", "Inserted")
        } else {
            ("Some", "None")
        };
        self.line(format!("br i1 {hit}, label %{yes}, label %{no}"));
        self.label(&yes);
        self.construct(dst, present, Some(value))?;
        self.line(format!("br label %{done}"));
        self.label(&no);
        self.construct(dst, absent, None)?;
        self.line(format!("br label %{done}"));
        self.label(&done);
        Ok(())
    }
}

#[test]
fn descriptors_match_empty_fields_and_padded_pairs() {
    let source = r#"
        key type Marker {}
        int Main() {
            let tags = Set { Marker() };
            let both = Dictionary { Marker(): Marker() };
            let copy = DictionaryBuilder { ..both };
            let left = Dictionary { Marker(): 1 };
            let right = Dictionary { 2: Marker() };
            let aligned = Dictionary { b'A': "value" };
            return tags.Count + copy.Count + left.Count + right.Count + aligned.Count;
        }
    "#;
    let plan = crate::check(source, true).unwrap().native;
    let ir = emit(&plan.program, &plan.facts, &plan.reachable, source, false).unwrap();
    let layouts: Vec<_> = ir
        .lines()
        .filter(|s| s.starts_with("@table.layout."))
        .collect();
    // The builder reuses the immutable table's descriptor.
    assert_eq!(layouts.len(), 5);
    for fields in [
        "i64 1, i64 0, i64 0, i64 0",
        "i64 1, i64 0, i64 1, i64 0",
        "i64 4, i64 0, i64 0, i64 4",
        "i64 4, i64 4, i64 4, i64 0",
        "i64 16, i64 1, i64 8, i64 8",
    ] {
        assert!(
            layouts.iter().any(|line| line.contains(fields)),
            "{layouts:?}"
        );
    }
}
