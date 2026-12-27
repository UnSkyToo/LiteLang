use super::*;

type Names<'a> = HashMap<&'a str, Span>;

fn declare<'a>(names: &mut Names<'a>, name: &'a Name, errors: &mut Vec<Diagnostic>) {
    if reserved(name.text.rsplit('$').next().unwrap()) {
        errors.push(Diagnostic::new(
            "E0101",
            name.span,
            format!("不能重定义内置名称 {}，请重命名", display_name(&name.text)),
        ));
    } else if let Some(first) = names.insert(&name.text, name.span) {
        errors.push(
            Diagnostic::new(
                "E0101",
                name.span,
                format!("重复声明 {}", display_name(&name.text)),
            )
            .related(first, "previous_declaration"),
        );
    }
}

impl<'a> Symbols<'a> {
    pub(super) fn collect(program: &'a Program) -> Result<Self, Vec<Diagnostic>> {
        let mut symbols = Self::default();
        let mut globals = Names::new();
        let mut errors = vec![];
        for ty in &program.types {
            // Synthetic ByteError and ScalarError have no source declaration.
            if ty.name.span.file == FileId::MAX
                && matches!(ty.name.text.as_str(), "ByteError" | "ScalarError")
            {
                globals.insert(&ty.name.text, ty.name.span);
            } else {
                declare(&mut globals, &ty.name, &mut errors);
            }
            symbols.types.insert(&ty.name.text, ty);
        }
        for en in &program.enums {
            declare(&mut globals, &en.name, &mut errors);
            symbols.enums.insert(&en.name.text, en);
        }
        for f in &program.functions {
            declare(&mut globals, &f.name, &mut errors);
            symbols.functions.insert(&f.name.text, f);
        }
        match symbols.functions.get("Main") {
            None if program.allow_library => {}
            None => errors.push(Diagnostic::new(
                "E0102",
                Span::default(),
                "缺少入口 int Main()",
            )),
            Some(f) if f.ret.ty != Ty::Int || !f.params.is_empty() => errors.push(Diagnostic::new(
                "E0102",
                f.name.span,
                "入口签名必须为 int Main()",
            )),
            Some(f) if let Some(err) = &f.throws => errors.push(
                Diagnostic::new(
                    "E0802",
                    err.span,
                    "入口 int Main() 必须就地处理错误，不能声明 throws",
                )
                .related(f.name.span, "entry_point"),
            ),
            _ => {}
        }
        for en in &program.enums {
            if en.variants.is_empty() {
                errors.push(Diagnostic::new(
                    "E0103",
                    en.name.span,
                    "枚举至少需要一个分支",
                ));
            }
            let mut members = Names::new();
            for variant in &en.variants {
                declare(&mut members, &variant.name, &mut errors);
                if let Some(payload) = &variant.payload {
                    symbols.ordinary(payload, &mut errors);
                }
            }
        }
        for ty in &program.types {
            let mut members = Names::new();
            for field in &ty.fields {
                declare(&mut members, &field.name, &mut errors);
                let path = format!("{}.{}", display_name(&ty.name.text), field.name.text);
                if !ty.mutable && field.mutable {
                    errors.push(Diagnostic::new(
                        "E0202",
                        field.name.span,
                        format!("不可变类型不能声明 mut 字段 {path}"),
                    ));
                }
                match &field.ty.ty {
                    Ty::Shared(name, _) => {
                        if !ty.mutable
                            || !symbols
                                .types
                                .get(name.as_str())
                                .is_some_and(|target| target.mutable)
                        {
                            errors.push(Diagnostic::new(
                                "E0402",
                                field.ty.span,
                                format!(
                                    "{path} → {} 要求所在类型和目标类型均为 mutable type",
                                    field.ty.ty
                                ),
                            ));
                        }
                    }
                    Ty::Builder => errors.push(Diagnostic::new(
                        "E0203",
                        field.ty.span,
                        format!("{path} → StringBuilder 不能放入字段"),
                    )),
                    _ => symbols.ordinary(&field.ty, &mut errors),
                }
            }
            for method in &ty.methods {
                declare(&mut members, &method.name, &mut errors);
                symbols.signature(method, ty.mutable, &mut errors);
            }
        }
        for f in &program.functions {
            symbols.signature(f, false, &mut errors);
        }
        symbols.layouts(program, &mut errors);
        if errors.is_empty() {
            Ok(symbols)
        } else {
            errors.sort_by_key(|d| (d.primary, d.code));
            Err(errors)
        }
    }

    fn ordinary(&self, r: &TypeRef, errors: &mut Vec<Diagnostic>) {
        let (code, message) = match &r.ty {
            Ty::Int | Ty::Bool | Ty::String | Ty::Byte | Ty::Char => return,
            Ty::View => (
                "E0902",
                "StringView 只能用于局部 let 和只读形参，独立保存请用 ToOwned() 复制文本".into(),
            ),
            Ty::Named(name) if self.enums.contains_key(name.as_str()) => return,
            Ty::Named(name) => match self.types.get(name.as_str()) {
                None => ("E0103", format!("未知类型 {}", r.ty)),
                Some(t) if shared_only(t) => (
                    "E0402",
                    format!("{} 含共享字段，仅允许用 shared 构造，不能按值使用", r.ty),
                ),
                _ => return,
            },
            Ty::Shared(..) => (
                "E0402",
                "共享句柄只能用于局部变量和共享对象的直接字段".into(),
            ),
            Ty::Builder => (
                "E0203",
                "StringBuilder 只能用于局部变量、move 或 mut 参数".into(),
            ),
            _ => ("E0103", format!("此处不允许使用类型 {}", r.ty)),
        };
        errors.push(Diagnostic::new(code, r.span, message));
    }

    fn signature(&self, f: &Function, mutable_receiver: bool, errors: &mut Vec<Diagnostic>) {
        if f.mutable && !mutable_receiver {
            errors.push(Diagnostic::new(
                "E0202",
                f.name.span,
                "只有 mutable type 的实例方法可以声明 mut",
            ));
        }
        if let Some(error) = &f.throws {
            let valid = matches!(&error.ty,Ty::Named(n) if self.enums.contains_key(n.as_str()) ||
                self.types.get(n.as_str()).is_some_and(|t| !t.mutable));
            if !valid {
                let mut d = Diagnostic::new(
                    "E0802",
                    error.span,
                    format!("throws 需要不可变具名类型或枚举，实际为 {}", error.ty),
                )
                .related(f.name.span, "function_declaration");
                d.actual_type = Some(error.ty.to_string());
                if let Ty::Named(n) = &error.ty
                    && let Some(t) = self.types.get(n.as_str())
                {
                    d = d.related(t.name.span, "type_declaration");
                }
                errors.push(d);
            }
        }
        // Check a view return alongside its body to point to the actual borrow.
        if !matches!(f.ret.ty, Ty::Void | Ty::View) {
            self.ordinary(&f.ret, errors);
        }
        let mut names = Names::new();
        for p in &f.params {
            declare(&mut names, &p.name, errors);
            match (&p.ty.ty, p.mode) {
                (Ty::View, Mode::Read) | (Ty::Builder, Mode::Move | Mode::Mut) => {}
                (Ty::View, _) => self.ordinary(&p.ty, errors),
                (_, Mode::Move) => errors.push(Diagnostic::new(
                    "E0203",
                    p.ty.span,
                    "move 参数只支持 StringBuilder",
                )),
                _ => self.ordinary(&p.ty, errors),
            }
        }
    }

    // Traverse only inline fields. A Shared edge breaks the layout dependency.
    // Postorder lets a parent report a full path through an invalid child.
    fn layouts(&self, program: &'a Program, errors: &mut Vec<Diagnostic>) {
        let mut edges = HashMap::new();
        let mut roots = Vec::new();
        for t in &program.types {
            let key = t.name.text.as_str();
            roots.push(key);
            edges.insert(
                key,
                (
                    t.mutable,
                    t.fields
                        .iter()
                        .map(|f| (&f.name, &f.ty))
                        .collect::<Vec<_>>(),
                ),
            );
        }
        for en in &program.enums {
            let key = en.name.text.as_str();
            roots.push(key);
            edges.insert(
                key,
                (
                    false,
                    en.variants
                        .iter()
                        .filter_map(|v| Some((&v.name, v.payload.as_ref()?)))
                        .collect(),
                ),
            );
        }
        let mut done = HashMap::<&str, Option<String>>::new();
        let mut visiting = HashMap::new();
        for root in roots {
            if done.contains_key(root) {
                continue;
            }
            let mut stack = vec![(root, 0)];
            visiting.insert(root, 0);
            while let Some((name, next)) = stack.last_mut() {
                let (mutable, fields) = &edges[name];
                if let Some((_, field)) = fields.get(*next) {
                    *next += 1;
                    let Ty::Named(child) = &field.ty else {
                        continue;
                    };
                    if let Some(&start) = visiting.get(child.as_str()) {
                        let mut path = stack[start..]
                            .iter()
                            .map(|(t, i)| {
                                format!("{}.{}", display_name(t), edges[t].1[i - 1].0.text)
                            })
                            .collect::<Vec<_>>();
                        path.push(display_name(child));
                        errors.push(
                            Diagnostic::new(
                                "E0105",
                                field.span,
                                format!("按值递归包含类型：{}", path.join(" → ")),
                            )
                            .related(
                                edges[child.as_str()].1[stack[start].1 - 1].0.span,
                                "cycle_start",
                            ),
                        );
                    } else if edges.contains_key(child.as_str())
                        && !done.contains_key(child.as_str())
                    {
                        visiting.insert(child, stack.len());
                        stack.push((child.as_str(), 0));
                    }
                    continue;
                }
                let name = *name;
                stack.pop();
                visiting.remove(name);
                let mut invalid = mutable.then(|| display_name(name));
                if !mutable {
                    for (member, field) in fields {
                        let suffix = match &field.ty {
                            Ty::Named(child) => done.get(child.as_str()).cloned().flatten(),
                            Ty::Shared(..) | Ty::Builder | Ty::View => Some(field.ty.to_string()),
                            _ => None,
                        };
                        if let Some(suffix) = suffix {
                            let path = format!("{}.{} → {suffix}", display_name(name), member.text);
                            if matches!(field.ty, Ty::Named(_)) {
                                errors.push(Diagnostic::new(
                                    "E0106",
                                    field.span,
                                    format!("不可变类型不能包含可变状态：{path}"),
                                ));
                            }
                            invalid.get_or_insert(path);
                        }
                    }
                }
                done.insert(name, invalid);
            }
        }
    }
}
