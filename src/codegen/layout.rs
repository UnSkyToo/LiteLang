use super::*;

// Windows x64 allocation sizes, including tail padding. LLVM computes the
// actual GEP offsets. Enum payload arrays and list strides need a Rust size.
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub(super) size: usize,
    pub(super) align: usize,
    pub(super) needs_drop: bool,
    // A fixed vector of string offsets cannot describe this GC finalizer.
    pub(super) dynamic: bool,
}

impl Shape {
    fn plain(size: usize) -> Self {
        Self {
            size,
            align: size,
            needs_drop: false,
            dynamic: false,
        }
    }

    pub(super) fn pad(&mut self, align: usize) -> IrResult<()> {
        self.size = self
            .size
            .checked_next_multiple_of(align)
            .ok_or("value layout overflow")?;
        Ok(())
    }
}

pub(super) fn pointer_op(ty: &Ty, op: &str) -> &'static str {
    match (ty, op) {
        (Ty::String, "retain") => "lite_retain",
        (Ty::String, "release") => "lite_release",
        (Ty::List(_), "retain") => "lite_list_retain",
        (Ty::List(_) | Ty::ListBuilder(_), "release") => "lite_list_release",
        (_, "retain") if matches!(ty.table(), Some((_, _, false))) => "lite_table_retain",
        (_, "release") if ty.table().is_some() => "lite_table_release",
        (Ty::Builder, "release") => "lite_drop",
        _ => unreachable!("invalid {op} of {ty}"),
    }
}

impl Module<'_> {
    pub(super) fn shape(&self, ty: &Ty) -> Option<Shape> {
        Some(match ty {
            Ty::Named(n) => *self.shapes.get(n)?,
            Ty::Byte | Ty::Bool => Shape::plain(1),
            Ty::Int | Ty::Char => Shape::plain(4),
            Ty::Shared(..) => Shape::plain(8),
            Ty::String => Shape {
                needs_drop: true,
                ..Shape::plain(8)
            },
            // After specialization the only generic handles are tables.
            Ty::List(_) | Ty::ListBuilder(_) | Ty::Builder | Ty::Generic(..) => Shape {
                needs_drop: true,
                dynamic: true,
                ..Shape::plain(8)
            },
            _ => unreachable!("invalid field type {ty}"),
        })
    }

    pub(super) fn define_layouts(&mut self) -> IrResult<()> {
        // Resolve once per declaration, without recursively walking a type
        // graph for every expression (or depending on declaration order).
        let mut pending = self
            .types
            .keys()
            .chain(self.enums.keys())
            .copied()
            .collect::<Vec<_>>();
        while !pending.is_empty() {
            let mut next = vec![];
            'decl: for &name in &pending {
                let layout = if let Some(e) = self.enums.get(name) {
                    let mut shape = Shape::plain(4);
                    let mut words = None;
                    for p in e.variants.iter().filter_map(|v| v.payload.as_ref()) {
                        let Some(field) = self.shape(&p.ty) else {
                            next.push(name);
                            continue 'decl;
                        };
                        words = Some(field.size.div_ceil(8).max(words.unwrap_or(0)));
                        shape.needs_drop |= field.needs_drop;
                    }
                    if let Some(words) = words {
                        shape.align = 8;
                        shape.size = words
                            .checked_mul(8)
                            .and_then(|n| n.checked_add(8))
                            .ok_or("enum layout overflow")?;
                        shape.dynamic = shape.needs_drop;
                        writeln!(self.globals, "%T.{name} = type {{ i32, [{words} x i64] }}")
                            .unwrap();
                    } else {
                        writeln!(self.globals, "%T.{name} = type i32").unwrap();
                    }
                    shape
                } else {
                    let mut shape = Shape {
                        size: 0,
                        ..Shape::plain(1)
                    };
                    for f in &self.types[name].fields {
                        let Some(field) = self.shape(&f.ty.ty) else {
                            next.push(name);
                            continue 'decl;
                        };
                        shape.pad(field.align)?;
                        shape.size = shape
                            .size
                            .checked_add(field.size)
                            .ok_or("value layout overflow")?;
                        shape.align = shape.align.max(field.align);
                        shape.needs_drop |= field.needs_drop;
                        shape.dynamic |= field.dynamic;
                    }
                    shape.pad(shape.align)?;
                    shape
                };
                self.shapes.insert(name.into(), layout);
            }
            if next.len() == pending.len() {
                return Err(format!("unresolved value layout {}", display_name(next[0])));
            }
            pending = next;
        }
        Ok(())
    }

    pub(super) fn string_paths(&self, name: &str, prefix: &str, paths: &mut Vec<String>) {
        for (i, f) in self.types[name].fields.iter().enumerate() {
            let path = format!("{prefix}, i32 {i}");
            match &f.ty.ty {
                Ty::String => paths.push(path),
                Ty::Named(n) if self.shapes[n].needs_drop => self.string_paths(n, &path, paths),
                _ => {}
            }
        }
    }

    pub(super) fn stride(&self, element: &Ty) -> u64 {
        self.shape(element).expect("concrete element").size.max(1) as u64
    }

    pub(super) fn list_ops(&mut self, element: &Ty) -> (u64, u64, String, String) {
        let shape = self.shape(element).expect("concrete element");
        let mut callback = |op: &'static str| {
            if !shape.needs_drop {
                return "null".into();
            }
            if let Ty::Named(name) = element {
                self.helpers.insert((name.clone(), op));
                format!("@{op}.{name}")
            } else {
                // C passes an element address, even when T is itself a pointer.
                let callee = pointer_op(element, op);
                self.element_ops.insert(callee);
                format!("@element.{callee}")
            }
        };
        let retain = callback("retain");
        let release = callback("release");
        (self.stride(element), shape.align as u64, retain, release)
    }

    fn adjust_field(&mut self, ty: &Ty, op: &'static str, id: usize) {
        match ty {
            Ty::String | Ty::Builder | Ty::List(_) | Ty::ListBuilder(_) | Ty::Generic(..) => {
                let callee = pointer_op(ty, op);
                writeln!(
                    self.globals,
                    "  %s{id} = load ptr, ptr %p{id}\n  call void @{callee}(ptr %s{id})"
                )
                .unwrap();
            }
            Ty::Named(n) => {
                self.helpers.insert((n.clone(), op));
                writeln!(self.globals, "  call void @{op}.{n}(ptr %p{id})").unwrap();
            }
            _ => unreachable!(),
        }
    }

    // Generate each required helper just once. Nested types call their own
    // helper, so aggregate copies and multiple exits do not expand a tree.
    pub(super) fn emit_helpers(&mut self) {
        for callee in &self.element_ops {
            writeln!(self.globals, "\ndefine internal void @element.{callee}(ptr %slot) {{\nentry:\n  %p = load ptr, ptr %slot\n  call void @{callee}(ptr %p)\n  ret void\n}}").unwrap();
        }
        let mut emitted = BTreeSet::new();
        while let Some((name, op)) = self.helpers.pop_first() {
            if !emitted.insert((name.clone(), op)) {
                continue;
            }
            writeln!(
                self.globals,
                "\ndefine internal void @{op}.{name}(ptr %obj) {{\nentry:"
            )
            .unwrap();
            if let Some(drop) = crate::platform::resource_drop(&name) {
                // An opaque platform slot is transferred as one word. The
                // runtime handles null after move and never publishes on drop.
                assert_eq!(op, "release");
                writeln!(self.globals, "  call void @{drop}(ptr %obj)").unwrap();
            } else if let Some(&e) = self.enums.get(name.as_str()) {
                let cases: Vec<_> = e
                    .variants
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        let ty = &v.payload.as_ref()?.ty;
                        self.shape(ty)?.needs_drop.then_some((i, ty))
                    })
                    .collect();
                self.globals
                    .push_str("  %tag = load i32, ptr %obj\n  switch i32 %tag, label %done [\n");
                for (i, _) in &cases {
                    writeln!(self.globals, "    i32 {i}, label %case{i}").unwrap();
                }
                self.globals.push_str("  ]\n");
                for (i, ty) in cases {
                    writeln!(
                        self.globals,
                        "case{i}:\n  %p{i} = getelementptr %T.{name}, ptr %obj, i32 0, i32 1"
                    )
                    .unwrap();
                    self.adjust_field(ty, op, i);
                    self.globals.push_str("  br label %done\n");
                }
                self.globals.push_str("done:\n");
            } else {
                let t = self.types[name.as_str()];
                for (i, f) in t.fields.iter().enumerate().rev() {
                    if self.shape(&f.ty.ty).is_some_and(|s| s.needs_drop) {
                        writeln!(
                            self.globals,
                            "  %p{i} = getelementptr %T.{name}, ptr %obj, i32 0, i32 {i}"
                        )
                        .unwrap();
                        self.adjust_field(&f.ty.ty, op, i);
                    }
                }
            }
            self.globals.push_str("  ret void\n}\n");
        }
    }
}
