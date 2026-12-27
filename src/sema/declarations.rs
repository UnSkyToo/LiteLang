use super::*;

type Names<'a> = HashMap<&'a str, Span>;

fn declare<'a>(names: &mut Names<'a>, name: &'a Name, errors: &mut Vec<Diagnostic>) {
    if reserved(&name.text) {
        errors.push(Diagnostic::new(
            "E0101",
            name.span,
            format!("不能重定义内置名称 {}", name.text),
        ));
    } else if let Some(first) = names.insert(&name.text, name.span) {
        errors.push(
            Diagnostic::new("E0101", name.span, format!("重复声明 {}", name.text))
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
            declare(&mut globals, &ty.name, &mut errors);
            symbols.types.insert(&ty.name.text, ty);
        }
        for f in &program.functions {
            declare(&mut globals, &f.name, &mut errors);
            symbols.functions.insert(&f.name.text, f);
        }
        match symbols.functions.get("Main") {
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
            _ => {}
        }
        for ty in &program.types {
            let mut members = Names::new();
            for field in &ty.fields {
                declare(&mut members, &field.name, &mut errors);
                let path = format!("{}.{}", ty.name.text, field.name.text);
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
            errors.sort_by_key(|d| d.primary);
            Err(errors)
        }
    }

    fn ordinary(&self, r: &TypeRef, errors: &mut Vec<Diagnostic>) {
        let (code, message) = match &r.ty {
            Ty::Int | Ty::Bool | Ty::String => return,
            Ty::Named(name) => match self.types.get(name.as_str()) {
                None => ("E0103", format!("未知类型 {name}")),
                Some(t) if shared_only(t) => (
                    "E0402",
                    format!("{name} 含共享字段，仅允许用 shared 构造，不能按值使用"),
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
        if f.ret.ty != Ty::Void {
            self.ordinary(&f.ret, errors);
        }
        let mut names = Names::new();
        for p in &f.params {
            declare(&mut names, &p.name, errors);
            match (&p.ty.ty, p.mode) {
                (Ty::Builder, Mode::Move | Mode::Mut) => {}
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
        let mut done = HashMap::<&str, Option<String>>::new();
        let mut visiting = HashMap::new();
        for root in &program.types {
            if done.contains_key(root.name.text.as_str()) {
                continue;
            }
            let mut stack = vec![(root, 0)];
            visiting.insert(root.name.text.as_str(), 0);
            while let Some((ty, next)) = stack.last_mut() {
                if let Some(field) = ty.fields.get(*next) {
                    *next += 1;
                    let Ty::Named(name) = &field.ty.ty else {
                        continue;
                    };
                    let Some(&child) = self.types.get(name.as_str()) else {
                        continue;
                    };
                    if let Some(&start) = visiting.get(name.as_str()) {
                        let mut path = stack[start..]
                            .iter()
                            .map(|(t, i)| format!("{}.{}", t.name.text, t.fields[i - 1].name.text))
                            .collect::<Vec<_>>();
                        path.push(name.clone());
                        errors.push(Diagnostic::new(
                            "E0105",
                            field.ty.span,
                            format!("按值递归包含类型：{}", path.join(" → ")),
                        ));
                    } else if !done.contains_key(name.as_str()) {
                        visiting.insert(name, stack.len());
                        stack.push((child, 0));
                    }
                    continue;
                }

                let (ty, _) = stack.pop().unwrap();
                let name = ty.name.text.as_str();
                visiting.remove(name);
                let mut invalid = ty.mutable.then(|| name.to_owned());
                if !ty.mutable {
                    for field in &ty.fields {
                        let suffix = match &field.ty.ty {
                            Ty::Named(child) => done.get(child.as_str()).cloned().flatten(),
                            Ty::Shared(..) | Ty::Builder => Some(field.ty.ty.to_string()),
                            _ => None,
                        };
                        if let Some(suffix) = suffix {
                            let path = format!("{name}.{} → {suffix}", field.name.text);
                            if matches!(field.ty.ty, Ty::Named(_)) {
                                errors.push(Diagnostic::new(
                                    "E0106",
                                    field.ty.span,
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
