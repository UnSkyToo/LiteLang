use super::*;

type Names<'a> = HashMap<&'a str, Span>;

fn declare<'a>(names: &mut Names<'a>, name: &'a Name, errors: &mut Vec<Diagnostic>) {
    if reserved(name.text.rsplit('$').next().unwrap())
        && !matches!(name.text.as_str(), "Some" | "None")
    {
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
            Some(f) if f.ret.ty != Ty::Int || !f.params.is_empty() || !f.type_params.is_empty() => {
                errors.push(Diagnostic::new(
                    "E0102",
                    f.name.span,
                    "入口签名必须为 int Main()",
                ))
            }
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
                    symbols.storage(payload, false, &mut errors);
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
                    Ty::Shared(target, _) => {
                        for arg in &target.args {
                            symbols.constraint(arg, field.ty.span, &mut errors);
                        }
                        if !ty.mutable
                            || ty.unique
                            || !symbols.types.get(target.name.as_str()).is_some_and(|decl| {
                                decl.mutable
                                    && !decl.unique
                                    && decl.type_params.len() == target.args.len()
                            })
                        {
                            errors.push(Diagnostic::new(
                                "E0402",
                                field.ty.span,
                                format!(
                                    "{path} → {} 要求有效的非独占 mutable type 及匹配的类型实参",
                                    field.ty.ty
                                ),
                            ));
                        }
                    }
                    _ => symbols.storage(&field.ty, ty.unique, &mut errors),
                }
            }
            for method in &ty.methods {
                declare(&mut members, &method.name, &mut errors);
                if let Some(param) = method.type_params.first() {
                    errors.push(Diagnostic::new(
                        "E1001",
                        param.span,
                        "方法只能使用所属类型的类型参数",
                    ));
                }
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

    fn storage(&self, r: &TypeRef, unique_owner: bool, errors: &mut Vec<Diagnostic>) {
        if !unique_owner && self.unique(&r.ty) {
            errors.push(Diagnostic::new(
                "E0203",
                r.span,
                format!("独占值 {} 只能放入 unique 类型的字段", r.ty),
            ));
        }
        if matches!(r.ty, Ty::View | Ty::ListView(_)) {
            errors.push(Diagnostic::new(
                "E0902",
                r.span,
                format!(
                    "{} 只能用于局部 let 和只读形参，独立保存请用 ToOwned() 复制",
                    r.ty
                ),
            ));
        }
        self.value_type(r, errors);
    }

    // Validate the outer shape independently from its arguments. Mutable and
    // unique values are legal parameters but never ordinary type arguments.
    fn value_type(&self, r: &TypeRef, errors: &mut Vec<Diagnostic>) {
        match &r.ty {
            Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                self.constraint(t, r.span, errors);
            }
            Ty::Named(n) | Ty::Generic(n, _) => {
                let (_, args) = generic::parts(&r.ty).unwrap();
                let Some(count) = self.arity(n) else {
                    errors.push(Diagnostic::new(
                        "E0103",
                        r.span,
                        format!("未知类型 {}", r.ty),
                    ));
                    return;
                };
                if count != args.len()
                    || matches!(
                        n.as_str(),
                        "Option" | "List" | "ListBuilder" | "ListView" | "Shared"
                    )
                {
                    errors.push(Diagnostic::new(
                        "E1001",
                        r.span,
                        format!(
                            "{} 需要 {count} 个合法类型实参，实际为 {} 个",
                            display_name(n),
                            args.len()
                        ),
                    ));
                }
                for arg in args {
                    self.constraint(arg, r.span, errors);
                }
                if self.types.get(n.as_str()).is_some_and(|t| shared_only(t)) {
                    errors.push(Diagnostic::new(
                        "E0402",
                        r.span,
                        format!("{} 含共享字段，仅允许用 shared 构造，不能按值使用", r.ty),
                    ));
                }
            }
            Ty::Shared(..) => errors.push(Diagnostic::new(
                "E0402",
                r.span,
                "共享句柄只能用于局部变量和共享对象的直接字段",
            )),
            Ty::Void | Ty::Null => errors.push(Diagnostic::new(
                "E0103",
                r.span,
                format!("此处不允许使用类型 {}", r.ty),
            )),
            _ => {}
        }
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
            let valid = generic::parts(&error.ty).is_some() && self.storable(&error.ty);
            if !valid && error.ty != Ty::Error {
                let mut d = Diagnostic::new(
                    "E0802",
                    error.span,
                    format!("throws 需要不可变具名类型或枚举，实际为 {}", error.ty),
                )
                .related(f.name.span, "function_declaration");
                d.actual_type = Some(error.ty.to_string());
                if let Ty::Named(n) | Ty::Generic(n, _) = &error.ty
                    && let Some(t) = self.types.get(n.as_str())
                {
                    d = d.related(t.name.span, "type_declaration");
                }
                errors.push(d);
            }
        }
        // Check a view return alongside its body to point to the actual borrow.
        if f.ret.ty == Ty::Builder {
            errors.push(Diagnostic::new(
                "E0203",
                f.ret.span,
                "StringBuilder 不能直接返回，请转为 string 或交给 unique 类型持有",
            ));
        } else if f.ret.ty != Ty::Void {
            self.value_type(&f.ret, errors);
        }
        let mut names = Names::new();
        for p in &f.params {
            declare(&mut names, &p.name, errors);
            if matches!(p.name.text.as_str(), "Some" | "None") {
                errors.push(Diagnostic::new(
                    "E0101",
                    p.name.span,
                    "形参名与可选值构造冲突，请重命名",
                ));
            }
            self.value_type(&p.ty, errors);
            if matches!(p.ty.ty, Ty::View | Ty::ListView(_)) && p.mode != Mode::Read {
                errors.push(Diagnostic::new("E0902", p.ty.span, "视图只能作为只读参数"));
            } else if p.mode == Mode::Move && !self.unique(&p.ty.ty) && p.ty.ty != Ty::Error {
                errors.push(Diagnostic::new("E0203", p.ty.span, "move 参数要求独占类型"));
            } else if p.ty.ty == Ty::Builder && p.mode == Mode::Read {
                errors.push(Diagnostic::new(
                    "E0203",
                    p.ty.span,
                    "StringBuilder 只能作为 move 或 mut 参数",
                ));
            }
        }
    }

    // A Shared edge breaks the layout dependency.
    // Postorder lets a parent report a full path through an invalid child.
    fn layouts(&self, program: &'a Program, errors: &mut Vec<Diagnostic>) {
        // A nominal type in a nested argument is also a dependency. This
        // deliberately rejects cycles through a list or a phantom parameter.
        fn dependencies<'a>(
            (name, field): (&'a Name, &'a TypeRef),
        ) -> Vec<(&'a Name, &'a TypeRef, &'a str)> {
            let mut pending = vec![&field.ty];
            let mut result = vec![];
            while let Some(t) = pending.pop() {
                match t {
                    Ty::Named(n) => result.push((name, field, n.as_str())),
                    Ty::Generic(n, args) => {
                        result.push((name, field, n.as_str()));
                        pending.extend(args.iter().rev());
                    }
                    Ty::List(t) | Ty::Option(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                        pending.push(t)
                    }
                    _ => {}
                }
            }
            result
        }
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
                        .flat_map(dependencies)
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
                        .flat_map(dependencies)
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
                if let Some(&(_, field, child)) = fields.get(*next) {
                    *next += 1;
                    if let Some(&start) = visiting.get(child) {
                        let mut path = stack[start..]
                            .iter()
                            .map(|(t, i)| {
                                format!("{}.{}", display_name(t), edges[t].1[i - 1].0.text)
                            })
                            .collect::<Vec<_>>();
                        path.push(display_name(child));
                        errors.push(
                            Diagnostic::new(
                                if stack[start..]
                                    .iter()
                                    .any(|(t, i)| !matches!(edges[t].1[i - 1].1.ty, Ty::Named(_)))
                                {
                                    "E1003"
                                } else {
                                    "E0105"
                                },
                                field.span,
                                format!("按值递归包含类型：{}", path.join(" → ")),
                            )
                            .related(edges[child].1[stack[start].1 - 1].0.span, "cycle_start"),
                        );
                    } else if edges.contains_key(child) && !done.contains_key(child) {
                        visiting.insert(child, stack.len());
                        stack.push((child, 0));
                    }
                    continue;
                }
                let name = *name;
                stack.pop();
                visiting.remove(name);
                let mut invalid = mutable.then(|| display_name(name));
                if !mutable {
                    for &(member, field, child) in fields {
                        if let Some(Some(suffix)) = done.get(child) {
                            let path = format!("{}.{} → {suffix}", display_name(name), member.text);
                            if matches!(field.ty, Ty::Named(_) | Ty::Generic(..)) {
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
