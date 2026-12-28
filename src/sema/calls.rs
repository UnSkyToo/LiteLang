use super::body::root_name;
use super::*;

#[cfg(test)]
mod tests;

impl Checker<'_, '_> {
    pub(super) fn call(&mut self, span: Span, callee: &Expr, args: &[Arg]) -> Value {
        self.call_expected(span, callee, args, None)
    }

    pub(super) fn call_expected(
        &mut self,
        span: Span,
        callee: &Expr,
        args: &[Arg],
        expected: Option<&Ty>,
    ) -> Value {
        // Earlier arguments and the receiver stay borrowed while evaluating
        // later arguments. A nested call releases only its own loans.
        let mark = self.loans.len();
        let before = self.errors.len();
        let (target, refs) = match &callee.kind {
            ExprKind::Generic(target, refs) => (target.as_ref(), refs.as_slice()),
            _ => (callee, &[][..]),
        };
        let value = match &target.kind {
            ExprKind::Name(n) if self.index(n).is_none() => {
                self.named_call(span, n, refs, args, expected)
            }
            ExprKind::Member(base, method) if !refs.is_empty() => {
                let receiver = self.expr(base);
                self.instance_with_args(span, base, &receiver, method, refs, args)
            }
            _ if !refs.is_empty() => {
                self.error("E1001", callee.span, "该调用目标不能指定类型实参");
                Value::new(Ty::Error)
            }
            ExprKind::Member(base, method) => self.method(span, base, method, args),
            ExprKind::OptionalMember(base, method) => self.optional(span, base, method, Some(args)),
            _ => self.indirect_call(span, callee, args),
        };
        self.activate_receiver(mark, span);
        self.loans.truncate(mark);
        if self.errors.len() != before
            || value.ty == Ty::Error
            || args
                .iter()
                .any(|a| self.facts.types.get(&a.expr.span) == Some(&Ty::Error))
        {
            self.facts.invalid_calls.insert(span);
            if let Some(&declaration) = self.call_sites.get(&span) {
                for d in &mut self.errors[before..] {
                    if d.primary == span && matches!(d.code, "E0109" | "E1001") {
                        d.related.push((declaration, "callee_declaration".into()));
                    }
                }
            }
        } else if !self.facts.invalid_calls.contains(&span)
            && let Some(name) = self.direct_target(span, target)
        {
            self.flow.record(Op::Call(name, span));
        }
        value
    }

    // Commit the execution edge only after argument and loan checks. The
    // candidate's source identity survives independently of call validity.
    fn direct_target(&self, span: Span, target: &Expr) -> Option<String> {
        if self.facts.indirect.contains(&span) || !self.call_sites.contains_key(&span) {
            return None;
        }
        match &target.kind {
            ExprKind::Name(n) => Some(n.text.clone()),
            ExprKind::Member(base, method) | ExprKind::OptionalMember(base, method) => {
                let ty = self.facts.types.get(&base.span)?;
                let ty = if let Ty::Option(inner) = ty {
                    inner
                } else {
                    ty
                };
                let (owner, _) = generic::parts(ty)?;
                Some(format!("{owner}.{}", method.text))
            }
            _ => None,
        }
    }

    fn unresolved_arguments(&mut self, span: Span, f: &Function, args: &[Arg]) -> Value {
        self.arity(span, f.params.len(), args.len());
        self.independent_arguments(args);
        Value::new(Ty::Error)
    }

    pub(super) fn independent_arguments(&mut self, args: &[Arg]) {
        // A missing callee cannot provide contextual types. Other operands
        // still have an evaluation order and independent type evidence.
        for arg in args {
            if !generic::needs_context(&arg.expr) {
                self.expr(&arg.expr);
            }
        }
    }

    fn named_call(
        &mut self,
        span: Span,
        n: &Name,
        refs: &[TypeRef],
        args: &[Arg],
        expected: Option<&Ty>,
    ) -> Value {
        let name = n.text.as_str();
        if self.symbols.interface_value(name, n.span, self.errors) {
            return Value::new(Ty::Error);
        }
        if self.symbols.types.contains_key(name) {
            return self.record(span, n, refs, args, false);
        }
        if let Some(&f) = self.symbols.functions.get(name) {
            self.facts.resolved.insert(n.span, f.name.span);
            self.call_sites.insert(span, f.name.span);
            let Some((_, types, valid)) = self.call_arguments(span, f, refs, args, &[], &[]) else {
                return self.unresolved_arguments(span, f, args);
            };
            if !valid {
                self.facts.invalid_calls.insert(span);
            }
            return self.user_call(span, f, args, &f.type_params, &types);
        }
        if collection_name(name) {
            return self.collection_call(span, n, refs, None, args);
        }
        if !refs.is_empty() {
            self.error(
                "E1001",
                n.span,
                format!("{} 不接受类型实参", display_name(name)),
            );
            return Value::new(Ty::Error);
        }
        match name {
            "print" => {
                self.facts
                    .io
                    .entry(self.function_name.clone())
                    .or_insert_with(|| vec!["stdout".into()]);
                self.arguments(span, args, [(Mode::Read, &Ty::String)]);
                Value::new(Ty::Void)
            }
            "StringBuilder" => {
                self.arity(span, 0, args.len());
                Value::new(Ty::Builder)
            }
            "Some" => self.some(span, args, expected),
            "None" | "Option" => {
                self.error("E1101", span, "请用 Some(value) 或无括号的 None 构造可选值");
                Value::new(Ty::Error)
            }
            _ => {
                self.error(
                    "E0103",
                    n.span,
                    format!("找不到函数或类型 {}", display_name(name)),
                );
                self.independent_arguments(args);
                Value::new(Ty::Error)
            }
        }
    }

    fn collection_call(
        &mut self,
        span: Span,
        n: &Name,
        refs: &[TypeRef],
        method: Option<&Name>,
        args: &[Arg],
    ) -> Value {
        let Some(types) = self.type_arguments(n.span, self.symbols.arity(&n.text).unwrap(), refs)
        else {
            return Value::new(Ty::Error);
        };
        let ty = Ty::applied(&n.text, types);
        if let Some((key, _, _)) = ty.table() {
            if !self.require_key(key, refs[0].span) {
                return Value::new(Ty::Error);
            }
            return self.table_static(span, &ty, method.map(|m| m.text.as_str()), args);
        }
        self.list_static(span, &ty, method, args)
    }

    fn method(&mut self, span: Span, base: &Expr, method: &Name, args: &[Arg]) -> Value {
        let name = method.text.as_str();
        if let Some((owner, _)) = static_name(base)
            && (collection_name(&owner.text)
                || matches!(owner.text.as_str(), "string" | "byte" | "char"))
        {
            self.facts
                .builtins
                .insert(method.span, format!("{}.{}", owner.text, name));
        }
        if let Some(value) = self.variant(base, method, Some(args), span) {
            return value;
        }
        if let Some((n, refs)) = static_name(base)
            && collection_name(&n.text)
        {
            return self.collection_call(span, n, refs, Some(method), args);
        }
        if let ExprKind::Name(n) = &base.kind
            && matches!(n.text.as_str(), "byte" | "char")
        {
            if name != "FromInt" {
                self.error(
                    "E0108",
                    method.span,
                    format!("{} 没有静态方法 {name}", n.text),
                );
                return Value::new(Ty::Error);
            }
            let (ty, error) = if n.text == "byte" {
                (Ty::Byte, "ByteError")
            } else {
                (Ty::Char, "ScalarError")
            };
            self.arguments(span, args, [(Mode::Read, &Ty::Int)]);
            self.facts.throws.insert(span, Ty::Named(error.into()));
            self.call_sites.insert(span, method.span);
            return Value::new(ty);
        }
        if matches!(&base.kind, ExprKind::Name(n) if n.text == "string") {
            if name == "From" {
                self.arguments(span, args, [(Mode::Move, &Ty::Builder)]);
                return Value::new(Ty::String);
            }
            self.error("E0108", method.span, format!("string 没有静态方法 {name}"));
            return Value::new(Ty::Error);
        }
        let receiver = self.expr(base);
        self.instance_method(span, base, &receiver, method, args)
    }

    pub(super) fn instance_method(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: &Value,
        method: &Name,
        args: &[Arg],
    ) -> Value {
        self.instance_with_args(span, base, receiver, method, &[], args)
    }

    fn instance_with_args(
        &mut self,
        span: Span,
        base: &Expr,
        receiver: &Value,
        method: &Name,
        refs: &[TypeRef],
        args: &[Arg],
    ) -> Value {
        let name = method.text.as_str();
        if receiver.ty.table().is_some()
            || matches!(
                receiver.ty,
                Ty::Byte
                    | Ty::Char
                    | Ty::Builder
                    | Ty::View
                    | Ty::String
                    | Ty::List(_)
                    | Ty::ListBuilder(_)
                    | Ty::ListView(_)
            )
        {
            self.facts
                .builtins
                .insert(method.span, format!("{}.{}", receiver.ty, name));
            if !refs.is_empty() {
                self.error("E1001", method.span, "内置方法不接受独立类型实参");
            }
        }
        match &receiver.ty {
            Ty::Param(p) => {
                let Some(contract) = self.symbols.method_contract(p, name) else {
                    let mut d = Diagnostic::new(
                        "E1502",
                        method.span,
                        format!("类型参数 {p} 的约束没有提供方法 {name}"),
                    );
                    for bound in self.symbols.bounds(p) {
                        d = d.related(bound.full_span, "available_bound");
                    }
                    self.errors.push(d);
                    return Value::new(Ty::Error);
                };
                let interface = contract.interface;
                let f = contract.method;
                if contract.origins.len() == 1 {
                    self.facts.resolved.insert(method.span, f.name.span);
                }
                self.facts
                    .contracts
                    .insert(method.span, contract.origins.clone());
                if !contract.consistent {
                    return self.unresolved_arguments(span, f, args);
                }
                self.facts.owner_arity.insert(span, contract.args.len());
                if !refs.is_empty() {
                    self.error("E1001", method.span, "接口方法不能指定独立类型实参");
                }
                if f.mutable {
                    let start = self.errors.len();
                    self.writable(base, receiver, false);
                    for d in &mut self.errors[start..] {
                        for &origin in &contract.origins {
                            d.related.push((origin, "interface_method".into()));
                        }
                    }
                }
                self.borrow_receiver(base, f.mutable, span);
                self.facts.dispatch.insert(
                    span,
                    crate::facts::Dispatch {
                        receiver: receiver.ty.clone(),
                        interface: interface.name.text.clone(),
                        method: name.into(),
                    },
                );
                return self.user_call(span, f, args, &interface.type_params, &contract.args);
            }
            ty if ty.table().is_some() => {
                return self.table_method(span, base, receiver, method, args);
            }
            Ty::Option(_) => {
                self.error(
                    "E1101",
                    method.span,
                    "可选值需要先用 if let、match 或 ?. 读取",
                );
                return Value::new(Ty::Error);
            }
            Ty::List(_) | Ty::ListView(_) | Ty::ListBuilder(_) => {
                return self.list_method(span, base, receiver, method, args);
            }
            Ty::Byte | Ty::Char if name == "ToInt" => {
                self.borrow_receiver(base, false, span);
                self.arity(span, 0, args.len());
                return Value {
                    constant: receiver.constant.clone(),
                    ..Value::new(Ty::Int)
                };
            }
            Ty::String | Ty::View => return self.text_method(span, base, receiver, method, args),
            Ty::Builder if name == "ViewBytes" => {
                self.error(
                    "E0901",
                    base.span,
                    "不能借用构建器缓冲区，请先用 string.From(move ...) 取得字符串并绑定到 let",
                );
                return Value::new(Ty::Error);
            }
            Ty::Builder if matches!(name, "Append" | "AppendChar") => {
                self.writable(base, receiver, false);
                self.borrow_receiver(base, true, span);
                let ty = if name == "AppendChar" {
                    Ty::Char
                } else {
                    Ty::String
                };
                self.arguments(span, args, [(Mode::Read, &ty)]);
                return Value::new(Ty::Void);
            }
            Ty::Shared(..) | Ty::Named(_) | Ty::Generic(..) if receiver.shared_path => {
                self.error(
                    "E0405",
                    base.span,
                    "共享路径只允许字段访问，不能调用用户方法",
                );
                return Value::new(Ty::Error);
            }
            Ty::Named(owner) | Ty::Generic(owner, _) => {
                if let Some(ty) = self.symbols.types.get(owner.as_str())
                    && let Some(f) = ty.methods.iter().find(|f| f.name.text == name)
                {
                    self.access_member(method, &f.name, f.public);
                    if f.mutable {
                        self.writable(base, receiver, false);
                    }
                    self.borrow_receiver(base, f.mutable, span);
                    self.call_sites.insert(span, f.name.span);
                    let (_, receiver_types) = generic::parts(&receiver.ty).unwrap();
                    self.facts.owner_arity.insert(span, ty.type_params.len());
                    let Some((params, types, valid)) =
                        self.call_arguments(span, f, refs, args, &ty.type_params, receiver_types)
                    else {
                        if !receiver_types.is_empty() {
                            self.facts.type_args.insert(span, receiver_types.to_vec());
                        }
                        return self.unresolved_arguments(span, f, args);
                    };
                    if !valid {
                        self.facts.invalid_calls.insert(span);
                    }
                    return self.user_call(span, f, args, &params, &types);
                }
            }
            Ty::Error => return Value::new(Ty::Error),
            _ => {}
        }
        self.error(
            "E0108",
            method.span,
            format!("{} 没有方法 {name}", receiver.ty),
        );
        Value::new(Ty::Error)
    }

    fn user_call(
        &mut self,
        span: Span,
        f: &Function,
        args: &[Arg],
        params: &[Name],
        types: &[Ty],
    ) -> Value {
        if !f.error_params.is_empty() {
            self.facts.invalid_calls.insert(span);
        }
        self.arity(span, f.params.len(), args.len());
        for (arg, param) in args.iter().zip(&f.params) {
            let ty = self.instantiate(arg.expr.span, &param.ty.ty, params, types);
            if param.mode == Mode::Mut && matches!(ty, Ty::ListView(_) | Ty::View) {
                self.errors.push(
                    Diagnostic::new("E1503", arg.span, "只读视图不能作为可写借用")
                        .related(param.ty.span, "borrow_parameter"),
                );
            }
            let before = self.errors.len();
            self.argument(arg, param.mode, &ty);
            for d in &mut self.errors[before..] {
                if (d.primary == arg.expr.span || d.primary == arg.span)
                    && matches!(d.code, "E0104" | "E0206" | "E1701" | "E1703" | "E1101")
                {
                    d.related.push((param.ty.span, "parameter_type".into()));
                }
            }
        }
        if !types.is_empty() {
            self.facts.type_args.insert(span, types.to_vec());
        }
        self.call_sites.insert(span, f.name.span);
        if let Some(error) = &f.throws {
            let error = self.instantiate(span, &error.ty, params, types);
            self.facts.throws.insert(span, error);
        }
        for arg in args.iter().skip(f.params.len()) {
            if !generic::needs_context(&arg.expr) {
                self.expr(&arg.expr);
            }
        }
        Value::new(self.instantiate(span, &f.ret.ty, params, types))
    }

    pub(super) fn access_member(&mut self, site: &Name, declaration: &Name, public: bool) {
        if declaration.span.file == FileId::MAX {
            self.facts
                .builtins
                .insert(site.span, declaration.text.clone());
        } else {
            self.facts.resolved.insert(site.span, declaration.span);
        }
        if !public && !self.same_module(self.function.name.span.file, declaration.span.file) {
            self.errors.push(
                Diagnostic::new("E0604", site.span, format!("成员 {} 未公开", site.text))
                    .related(declaration.span, "private_declaration"),
            );
        }
    }

    pub(super) fn access_constructor(&mut self, span: Span, ty: &TypeDecl) {
        if self.same_module(ty.name.span.file, self.function.name.span.file)
            || ty.constructor.is_some()
        {
            return;
        }
        let mut d = Diagnostic::new(
            "E0604",
            span,
            format!(
                "{} 未公开顺序构造，不能在模块外直接构造或用 with 修改",
                display_name(&ty.name.text)
            ),
        )
        .related(ty.name.span, "type_declaration");
        let returns = |f: &Function| {
            f.public && generic::parts(&f.ret.ty).is_some_and(|(name, _)| name == ty.name.text)
        };
        for f in self.symbols.functions.values().filter(|f| returns(f)) {
            d.candidates.push((display_name(&f.name.text), f.name.span));
        }
        for t in self.symbols.types.values().filter(|t| t.public) {
            for f in t.methods.iter().filter(|f| returns(f)) {
                d.candidates.push((
                    format!("{}.{}", display_name(&t.name.text), f.name.text),
                    f.name.span,
                ));
            }
        }
        d.candidates.sort_by_key(|(_, site)| *site);
        self.errors.push(d);
    }

    pub(super) fn construct(
        &mut self,
        span: Span,
        name: &Name,
        args: &[Arg],
        shared: bool,
    ) -> Value {
        self.record(span, name, &[], args, shared)
    }

    pub(super) fn record(
        &mut self,
        span: Span,
        name: &Name,
        refs: &[TypeRef],
        args: &[Arg],
        shared: bool,
    ) -> Value {
        let Some(&ty) = self.symbols.types.get(name.text.as_str()) else {
            self.error(
                "E0103",
                name.span,
                format!("找不到类型 {}", display_name(&name.text)),
            );
            return Value::new(Ty::Error);
        };
        self.access_constructor(name.span, ty);
        let Some(types) = self.type_arguments(name.span, ty.type_params.len(), refs) else {
            return Value::new(Ty::Error);
        };
        if !self.symbols.check_bounds(
            &ty.type_params,
            &ty.constraints,
            &types,
            name.span,
            self.errors,
        ) {
            return Value::new(Ty::Error);
        }
        let result = if shared {
            if !ty.mutable || ty.unique {
                self.error("E0402", name.span, "shared 只支持非独占的 mutable type");
            }
            Ty::Shared(
                SharedTarget {
                    name: name.text.clone(),
                    args: types.clone(),
                },
                false,
            )
        } else {
            if shared_only(ty) {
                self.error(
                    "E0402",
                    name.span,
                    format!(
                        "{} 含共享字段，必须用 shared 构造",
                        display_name(&name.text)
                    ),
                );
            }
            generic::applied(&name.text, types.clone())
        };
        self.arity(span, ty.fields.len(), args.len());
        for (arg, field) in args.iter().zip(&ty.fields) {
            let target = self.instantiate(arg.expr.span, &field.ty.ty, &ty.type_params, &types);
            let value = if self.symbols.unique(&target) && arg.mode == Mode::Move {
                self.move_value(&arg.expr)
            } else {
                if arg.mode != Mode::Read {
                    self.error("E0206", arg.span, "字段按值初始化，仅独占字段允许 move");
                }
                let value = self.expr_expected(&arg.expr, Some(&target));
                if self.symbols.unique(&target) && value.ty != Ty::Error {
                    self.check_builder_source(&arg.expr);
                }
                value
            };
            self.expect(arg.expr.span, &target, &value);
            if field.mutable && matches!(field.ty.ty, Ty::Shared(..)) {
                self.require_handle_write(&arg.expr, &value);
            }
        }
        if shared {
            self.flow.record(Op::Shared(name.text.clone(), span));
        }
        Value::new(result)
    }

    pub(super) fn arity(&mut self, span: Span, expected: usize, actual: usize) {
        if expected != actual {
            self.error(
                "E0109",
                span,
                format!("需要 {expected} 个实参，实际为 {actual} 个"),
            );
        }
    }

    pub(super) fn arguments<'p, P>(&mut self, span: Span, args: &[Arg], params: P)
    where
        P: IntoIterator<Item = (Mode, &'p Ty)>,
        P::IntoIter: ExactSizeIterator,
    {
        let params = params.into_iter();
        self.arity(span, params.len(), args.len());
        for (arg, (mode, ty)) in args.iter().zip(params) {
            self.argument(arg, mode, ty);
        }
    }
    pub(super) fn argument(&mut self, arg: &Arg, mode: Mode, ty: &Ty) -> Value {
        let expr = &arg.expr;
        let before = self.errors.len();
        let value = if arg.mode == Mode::Move {
            self.move_value(expr)
        } else {
            self.expr_expected(expr, Some(ty))
        };
        if let (Ty::Function(expected), Ty::Function(actual)) = (ty, &value.ty)
            && !expected.accepts(actual)
        {
            self.facts.expected.insert(expr.span, ty.clone());
            if self.errors.len() == before
                && (expected.mode != FnMode::Plain || !self.reject_escape(expr, &value.ty))
            {
                self.errors
                    .push(mismatch("E1701", expr.span, ty, &value.ty));
            }
        } else if mode != Mode::Read && value.ty != Ty::Error && *ty != Ty::Error && *ty != value.ty
        {
            self.facts.expected.insert(expr.span, ty.clone());
            self.errors.push(
                mismatch("E0104", expr.span, ty, &value.ty)
                    .suggest("exact_type", "可写借用和移交必须使用原类型，不能隐式转换"),
            );
        } else {
            self.expect(expr.span, ty, &value);
        }
        if mode != arg.mode {
            let expected = match mode {
                Mode::Read => "普通实参，去掉 mut 或 move",
                Mode::Mut => "显式 mut 实参",
                Mode::Move => "显式 move 实参",
            };
            self.error("E0206", arg.span, format!("此处需要{expected}"));
            return value;
        }
        if value.ty == Ty::Error {
            return value;
        }
        match mode {
            Mode::Read => self.borrow(
                expr,
                matches!(&value.ty, Ty::Function(sig) if sig.mode == FnMode::BorrowMut),
            ),
            Mode::Mut => {
                if value.shared_path {
                    self.error("E0405", expr.span, "不能将共享路径作为 mut 实参");
                } else if root_name(expr).and_then(|name| self.index(name)).is_none() {
                    self.error("E0206", expr.span, "mut 实参必须是可写变量或静态字段路径");
                } else {
                    self.writable(expr, &value, true);
                    self.borrow(expr, true);
                }
            }
            Mode::Move => {}
        }
        value
    }

    pub(super) fn writable(&mut self, expr: &Expr, value: &Value, argument: bool) {
        let Some(root) = root_name(expr) else {
            self.error("E0202", expr.span, "需要可写的变量或字段路径");
            return;
        };
        if let Some(at) = value.readonly {
            let name = &root.text;
            if argument && matches!(expr.kind, ExprKind::Name(_)) {
                let mut error = Diagnostic::new(
                    "E0201",
                    root.span,
                    format!("不能将只读绑定 {name} 作为 mut 实参"),
                )
                .related(at, "readonly_binding");
                if name == "this" {
                    error = error.suggest(
                        "allow_mutation",
                        "将方法声明为 mut 会要求调用方提供可写接收者",
                    );
                } else if self.index(root).is_some_and(|id| self.locals[id].owned) {
                    error = error.suggest("allow_mutation", "将声明改为 var 会放开写权限");
                } else {
                    error = error.suggest("allow_mutation", "声明 mut 借用会要求调用方授予写权限");
                }
                if !self.symbols.unique(&value.ty)
                    && self.symbols.borrowed_param(&value.ty).is_none()
                {
                    error = error.suggest(
                        "copy_value",
                        format!("修改局部副本，原绑定 {name} 的值保持不变"),
                    );
                }
                self.errors.push(error);
            } else {
                let code = if value.shared_path { "E0404" } else { "E0202" };
                let binding = self
                    .index(root)
                    .is_some_and(|id| self.locals[id].value.readonly == Some(at));
                let (reason, message) = if !binding {
                    ("readonly_field", format!("不能通过 {name} 的只读字段写入"))
                } else if name == "this" {
                    ("readonly_receiver", "当前方法的接收者 this 只读".into())
                } else if value.shared_path {
                    (
                        "readonly_binding",
                        format!("不能通过只读共享句柄 {name} 写入"),
                    )
                } else {
                    ("readonly_binding", format!("不能通过只读绑定 {name} 写入"))
                };
                self.errors
                    .push(Diagnostic::new(code, expr.span, message).related(at, reason));
            }
        }
    }
}

fn collection_name(name: &str) -> bool {
    matches!(
        name,
        "List"
            | "ListView"
            | "ListBuilder"
            | "Set"
            | "Dictionary"
            | "SetBuilder"
            | "DictionaryBuilder"
    )
}

pub(super) fn static_name(expr: &Expr) -> Option<(&Name, &[TypeRef])> {
    match &expr.kind {
        ExprKind::Name(n) => Some((n, &[])),
        ExprKind::Generic(base, refs) if let ExprKind::Name(n) = &base.kind => Some((n, refs)),
        _ => None,
    }
}
