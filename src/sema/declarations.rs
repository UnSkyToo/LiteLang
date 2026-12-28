use super::*;

type Names<'a> = HashMap<&'a str, Span>;

fn declare<'a>(names: &mut Names<'a>, name: &'a Name, member: bool, errors: &mut Vec<Diagnostic>) {
    let short = name.text.rsplit('$').next().unwrap();
    let allowed_member = member
        && matches!(
            short,
            "Some"
                | "None"
                | "Key"
                | "Set"
                | "Equatable"
                | "Dictionary"
                | "DictionaryBuilder"
                | "SetBuilder"
                | "KeyValuePair"
                | "InsertResult"
        );
    if name.span.file != FileId::MAX && reserved(short) && !allowed_member {
        errors.push(Diagnostic::new(
            "E0101",
            name.span,
            format!("不能重定义内置名称 {}，请重命名", display_name(&name.text)),
        ));
    } else if let Some(&first) = names.get(name.text.as_str()) {
        errors.push(
            Diagnostic::new(
                "E0101",
                name.span,
                format!("重复声明 {}", display_name(&name.text)),
            )
            .related(first, "previous_declaration"),
        );
    } else {
        names.insert(&name.text, name.span);
    }
}

fn entry(f: &Function) -> bool {
    f.ret.ty == Ty::Int
        && f.type_params.is_empty()
        && (f.params.is_empty()
            || matches!(f.params.as_slice(), [p] if p.mode == Mode::Read && matches!(&p.ty.ty, Ty::List(t) if **t == Ty::String)))
}

impl<'a> Symbols<'a> {
    pub(super) fn collect(program: &'a Program) -> Result<Self, Vec<Diagnostic>> {
        let mut symbols = Self::index(program);
        let mut globals = Names::new();
        let mut errors = vec![];
        let mut headers = program
            .types
            .iter()
            .map(|t| &t.name)
            .chain(program.enums.iter().map(|e| &e.name))
            .chain(program.functions.iter().map(|f| &f.name))
            .chain(program.interfaces.iter().map(|i| &i.name))
            .collect::<Vec<_>>();
        headers.sort_by_key(|n| n.span);
        for name in headers {
            declare(&mut globals, name, false, &mut errors);
        }
        match symbols.functions.get("Main") {
            None if program.allow_library => {}
            None => errors.push(Diagnostic::new(
                "E0102",
                Span::default(),
                "缺少入口 int Main()",
            )),
            Some(f) if !entry(f) => errors.push(Diagnostic::new(
                "E0102",
                f.name.span,
                "入口签名必须为 int Main() 或 int Main(List<string> args)",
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
        for interface in &program.interfaces {
            symbols.scope(&interface.type_params, &interface.constraints, &[]);
            symbols.validate_constraints(interface.public, &mut errors);
            let mut members = Names::new();
            for method in &interface.methods {
                declare(&mut members, &method.name, true, &mut errors);
                if !method.type_params.is_empty() || !method.constraints.is_empty() {
                    errors.push(Diagnostic::new(
                        "E1001",
                        method.name.span,
                        "接口方法不能独立声明类型参数或约束",
                    ));
                }
                symbols.signature(method, true, &mut errors);
                if matches!(method.ret.ty, Ty::View | Ty::ListView(_)) {
                    errors.push(Diagnostic::new(
                        "E0902",
                        method.ret.span,
                        "接口方法不能返回借用视图",
                    ));
                }
            }
        }
        for en in &program.enums {
            symbols.scope(&en.type_params, &en.constraints, &[]);
            symbols.validate_constraints(en.public, &mut errors);
            if en.variants.is_empty() {
                errors.push(Diagnostic::new(
                    "E0103",
                    en.name.span,
                    "枚举至少需要一个分支",
                ));
            }
            let mut members = Names::new();
            for variant in &en.variants {
                declare(&mut members, &variant.name, true, &mut errors);
                if let Some(payload) = &variant.payload {
                    symbols.storage(payload, false, &mut errors);
                    if en.key {
                        symbols.require_capability(&payload.ty, payload.span, "Key", &mut errors);
                    }
                }
            }
        }
        for ty in &program.types {
            symbols.scope(&ty.type_params, &ty.constraints, &[]);
            symbols.validate_constraints(ty.public, &mut errors);
            symbols.implementations(ty, &mut errors);
            if ty.key && (ty.mutable || ty.unique) {
                errors.push(Diagnostic::new(
                    "E1501",
                    ty.name.span,
                    "key 只允许用于不可变值类型",
                ));
            }
            let mut members = Names::new();
            let mut names = ty
                .fields
                .iter()
                .map(|f| &f.name)
                .chain(ty.methods.iter().map(|m| &m.name))
                .collect::<Vec<_>>();
            names.sort_by_key(|n| n.span);
            for n in names {
                declare(&mut members, n, true, &mut errors);
            }
            for field in &ty.fields {
                if ty.key {
                    symbols.require_capability(&field.ty.ty, field.ty.span, "Key", &mut errors);
                }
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
                        symbols.applied_bounds(&target.record(), field.ty.span, &mut errors);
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
                symbols.method_scope(ty, method);
                // Project resolution already rejects shadowing when it
                // extends the owner scope. Retain a check for raw AST users.
                if !program.modules.contains_key(&method.name.span.file) {
                    for param in &method.type_params {
                        if let Some(owner) = ty.type_params.iter().find(|p| p.text == param.text) {
                            errors.push(
                                Diagnostic::new(
                                    "E1001",
                                    param.span,
                                    "方法类型参数不能遮蔽所属类型的形参",
                                )
                                .related(owner.span, "previous_declaration"),
                            );
                        }
                    }
                }
                symbols.validate_clauses(
                    ty.public && method.public,
                    ty.constraints.len(),
                    &mut errors,
                );
                symbols.signature(method, ty.mutable, &mut errors);
            }
        }
        for f in &program.functions {
            symbols.scope(&f.type_params, &f.constraints, &f.borrowed);
            symbols.validate_constraints(f.public, &mut errors);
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
        if let Ty::Function(sig) = &r.ty {
            errors.push(Diagnostic::new(
                if sig.mode == FnMode::Plain {
                    "E1701"
                } else {
                    "E1703"
                },
                r.span,
                "函数值不能保存到字段或枚举载荷",
            ));
        }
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
    pub(super) fn value_type(&self, r: &TypeRef, errors: &mut Vec<Diagnostic>) {
        match &r.ty {
            Ty::Function(sig) => self.callback_signature(sig, r.span, errors),
            Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
                self.constraint(t, r.span, errors);
            }
            Ty::Named(n) | Ty::Generic(n, _) => {
                let (_, args) = generic::parts(&r.ty).unwrap();
                if self.interface_value(n, r.span, errors) {
                    return;
                }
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
                self.applied_bounds(&r.ty, r.span, errors);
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

    fn callback_signature(&self, sig: &FnType, span: Span, errors: &mut Vec<Diagnostic>) {
        for (mode, ty) in &sig.params {
            self.parameter_type(
                *mode,
                &TypeRef {
                    ty: ty.clone(),
                    span,
                },
                errors,
            );
        }
        if matches!(sig.ret, Ty::View | Ty::ListView(_)) {
            errors.push(Diagnostic::new("E0902", span, "函数类型不能返回借用视图"));
        } else {
            self.return_type(
                &TypeRef {
                    ty: sig.ret.clone(),
                    span,
                },
                errors,
            );
        }
        if let Some(ty) = &sig.throws {
            self.error_type(
                &TypeRef {
                    ty: ty.clone(),
                    span,
                },
                span,
                errors,
            );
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
            self.error_type(error, f.name.span, errors);
        }
        self.return_type(&f.ret, errors);
        let mut names = Names::new();
        for p in &f.params {
            if p.name.text != "_" {
                declare(&mut names, &p.name, false, errors);
            }
            if let Some(t) = self.params.iter().find(|t| t.text == p.name.text) {
                errors.push(
                    Diagnostic::new("E0101", p.name.span, "形参名与类型参数重复")
                        .related(t.span, "type_parameter"),
                );
            }
            self.parameter_type(p.mode, &p.ty, errors);
        }
    }

    fn error_type(&self, error: &TypeRef, declaration: Span, errors: &mut Vec<Diagnostic>) {
        let valid = generic::parts(&error.ty).is_some()
            && error.ty.table().is_none()
            && self.storable(&error.ty);
        if valid {
            self.value_type(error, errors);
        }
        if !valid && error.ty != Ty::Error {
            let mut d = Diagnostic::new(
                "E0802",
                error.span,
                format!("throws 需要不可变具名类型或枚举，实际为 {}", error.ty),
            )
            .related(declaration, "function_declaration");
            d.actual_type = Some(error.ty.to_string());
            if let Ty::Named(n) | Ty::Generic(n, _) = &error.ty
                && let Some(t) = self.types.get(n.as_str())
            {
                d = d.related(t.name.span, "type_declaration");
            }
            errors.push(d);
        }
    }

    fn return_type(&self, ret: &TypeRef, errors: &mut Vec<Diagnostic>) {
        if matches!(&ret.ty, Ty::Function(sig) if sig.mode != FnMode::Plain) {
            errors.push(Diagnostic::new(
                "E1703",
                ret.span,
                "借用回调只能作为形参，不能返回",
            ));
        }
        // Check a view return alongside its body to point to the actual borrow.
        if self.borrowed_param(&ret.ty).is_some() {
            self.reject_capture(&ret.ty, ret.span, errors);
        } else if ret.ty == Ty::Builder {
            errors.push(Diagnostic::new(
                "E0203",
                ret.span,
                "StringBuilder 不能直接返回，请转为 string 或交给 unique 类型持有",
            ));
        } else if ret.ty != Ty::Void {
            self.value_type(ret, errors);
        }
    }

    fn parameter_type(&self, mode: Mode, ty: &TypeRef, errors: &mut Vec<Diagnostic>) {
        if mode != Mode::Read && matches!(&ty.ty, Ty::Function(sig) if sig.mode != FnMode::Plain) {
            errors.push(Diagnostic::new(
                "E1701",
                ty.span,
                "借用回调不能移交或换绑，请用 borrow mut fn 声明环境写权限",
            ));
        }
        self.value_type(ty, errors);
        if self.borrowed_param(&ty.ty).is_some() && mode == Mode::Move {
            self.reject_capture(&ty.ty, ty.span, errors);
        } else if matches!(ty.ty, Ty::View | Ty::ListView(_)) && mode != Mode::Read {
            errors.push(Diagnostic::new("E0902", ty.span, "视图只能作为只读参数"));
        } else if mode == Mode::Move && !self.unique(&ty.ty) && ty.ty != Ty::Error {
            errors.push(Diagnostic::new("E0203", ty.span, "move 参数要求独占类型"));
        } else if ty.ty == Ty::Builder && mode == Mode::Read {
            errors.push(Diagnostic::new(
                "E0203",
                ty.span,
                "StringBuilder 只能作为 move 或 mut 参数",
            ));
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
