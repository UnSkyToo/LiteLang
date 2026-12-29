use super::*;

impl<'a, 'out> Checker<'a, 'out> {
    pub(super) fn function(
        symbols: &'out Symbols<'a>,
        facts: &'out mut Facts,
        errors: &'out mut Vec<Diagnostic>,
        owner: Option<&TypeDecl>,
        f: &'a Function,
    ) {
        if f.external {
            return;
        }
        let function_name = match owner {
            Some(t) => format!("{}.{}", t.name.text, f.name.text),
            None => f.name.text.clone(),
        };
        let mut c = Self {
            symbols,
            facts,
            errors,
            function: f,
            yields: vec![],
            call_sites: HashMap::new(),
            function_name,
            locals: vec![],
            scope: 0,
            flow: Flow::new(),
            loans: vec![],
            loops: Default::default(),
            extra: Default::default(),
        };
        if let Some(t) = owner {
            let ty = if shared_only(t) {
                Ty::Shared(
                    SharedTarget {
                        name: t.name.text.clone(),
                        args: t
                            .type_params
                            .iter()
                            .map(|param| Ty::Param(param.text.clone()))
                            .collect(),
                    },
                    false,
                )
            } else if !t.type_params.is_empty() {
                Ty::Generic(
                    t.name.text.clone(),
                    t.type_params
                        .iter()
                        .map(|p| Ty::Param(p.text.clone()))
                        .collect(),
                )
            } else {
                Ty::Named(t.name.text.clone())
            };
            let name = Name {
                text: "this".into(),
                span: f.name.span,
            };
            c.push(&name, Value::new(ty), f.mutable, false, false);
        }
        for p in &f.params {
            if p.name.text == "_" {
                continue;
            }
            let mut value = Value::new(p.ty.ty.clone());
            if matches!(value.ty, Ty::View | Ty::ListView(_)) {
                value.origin = Some(ViewOrigin {
                    required: c.locals.len() + 1,
                    source: p.name.span,
                    borrow: p.name.span,
                });
            }
            c.push(
                &p.name,
                value,
                p.mode != Mode::Read,
                false,
                p.mode == Mode::Move,
            );
        }
        let start = c.errors.len();
        c.statements(&f.body);
        c.cleanup_exit(f.span, "fallthrough", 0, 0);
        if matches!(f.ret.ty, Ty::View | Ty::ListView(_))
            && !c.errors[start..].iter().any(|d| d.code == "E0902")
        {
            c.error(
                "E0902",
                f.ret.span,
                format!(
                    "用户函数不能返回 {}，请返回位置或用 ToOwned() 复制所选内容",
                    f.ret.ty
                ),
            );
        }
        c.flow.summarize(&c.function_name, c.facts);
        if c.flow.check(c.errors) && f.ret.ty != Ty::Void {
            c.error(
                "E0107",
                f.name.span,
                format!(
                    "{} 存在未返回 {} 的路径",
                    display_name(&c.function_name),
                    f.ret.ty
                ),
            );
        }
    }

    pub(super) fn push(
        &mut self,
        name: &Name,
        mut value: Value,
        writable: bool,
        rebind: bool,
        owned: bool,
    ) {
        self.facts.locals.insert(name.span, value.ty.clone());
        if !matches!(value.ty, Ty::Shared(..)) {
            // An ordinary value is a copy even when read through a shared path.
            value.readonly = None;
            value.shared_path = false;
        }
        if !writable {
            value.readonly.get_or_insert(name.span);
        }
        let slot = self.flow.declare(name);
        if rebind {
            self.flow.set_count(slot, value.constant.take());
        }
        self.locals.push(Local {
            slot,
            name: name.clone(),
            value,
            rebind,
            owned,
        });
    }

    pub(super) fn bind(&mut self, name: &Name, value: Value, mutable: bool) {
        if name.text == "_" {
            return;
        }
        if reserved(&name.text) {
            self.error(
                "E0101",
                name.span,
                format!("不能重定义内置名称 {}，请重命名", name.text),
            );
        } else if let Some(first) = self.symbols.params.iter().find(|p| p.text == name.text) {
            self.errors.push(
                Diagnostic::new("E0101", name.span, "局部名称与类型参数重复")
                    .related(first.span, "type_parameter"),
            );
            return;
        } else if let Some(index) = self.index(name) {
            let first = &self.locals[index];
            let (code, reason) = if index < self.scope {
                ("E1401", "不能遮蔽外层绑定")
            } else {
                ("E0101", "重复声明")
            };
            self.errors.push(
                Diagnostic::new(code, name.span, format!("{reason} {}", name.text))
                    .related(first.name.span, "previous_declaration"),
            );
            // Keep the invalid inner scope usable for recovery. Same-scope
            // duplicates must keep resolving to the first declaration.
            if index >= self.scope {
                return;
            }
        }
        self.push(name, value, mutable, mutable, true);
    }

    pub(super) fn index(&self, name: &Name) -> Option<usize> {
        self.locals.iter().rposition(|l| l.name.text == name.text)
    }

    pub(super) fn read_root(&mut self, name: &Name) -> Value {
        let Some(id) = self.index(name) else {
            self.error(
                "E0103",
                name.span,
                format!("找不到变量 {}", display_name(&name.text)),
            );
            return Value::new(Ty::Error);
        };
        let local = &self.locals[id];
        self.flow.record(Op::Read(local.slot, name.span));
        let mut value = local.value.clone();
        if (matches!(value.ty, Ty::List(_) | Ty::ListBuilder(_)) || value.ty.table().is_some())
            && value.constant.is_none()
        {
            value.constant = self.flow.count(local.slot);
        }
        value
    }

    pub(super) fn block(&mut self, block: &Block, binding: Option<(&Name, Value)>) {
        let old = self.scope;
        self.scope = self.locals.len();
        if let Some((name, value)) = binding {
            self.bind(name, value, false);
        }
        self.statements(block);
        if self.locals.len() > self.scope {
            let at = block
                .last()
                .map_or(self.locals[self.scope].name.span, |s| s.span);
            self.cleanup_exit(at, "scope", self.scope, self.loans.len());
        }
        self.locals.truncate(self.scope);
        self.scope = old;
    }

    pub(super) fn statements(&mut self, block: &Block) {
        for stmt in block {
            match &stmt.kind {
                StmtKind::Error => {}
                StmtKind::Break => self.loop_exit(stmt.span, true),
                StmtKind::Continue => self.loop_exit(stmt.span, false),
                StmtKind::Foreach {
                    binding,
                    source,
                    body,
                } => self.foreach(binding, source, body),
                StmtKind::Destructure { ty, fields, value } => self.destructure(ty, fields, value),
                StmtKind::Match(subject, arms) => {
                    self.match_statement(stmt.span, subject, arms);
                }
                StmtKind::Yield(e) => self.yield_value(stmt.span, e),
                StmtKind::Throw(e) => self.throw(stmt.span, e),
                StmtKind::Block(b) => self.block(b, None),
                StmtKind::Bind {
                    annotation,
                    mutable,
                    name,
                    init,
                } => self.local_binding(name, *mutable, annotation.as_ref(), init),
                StmtKind::Assign { target, op, value } => self.assign(target, *op, value),
                StmtKind::Expr(e) => {
                    if self.expr(e).ty == Ty::Null {
                        self.error("E0401", e.span, "null 需要可空共享句柄作为上下文");
                    }
                    self.cleanup_temporary(e, stmt.span, "statement");
                }
                StmtKind::Return(e) => {
                    if let Some(e) = e {
                        self.return_value(e);
                    } else if self.function.ret.ty != Ty::Void {
                        self.error(
                            "E0107",
                            stmt.span,
                            format!("需要返回 {} 值", self.function.ret.ty),
                        );
                    }
                    self.cleanup_exit(stmt.span, "return", 0, 0);
                    self.flow.returned();
                }
                StmtKind::If {
                    binding,
                    condition,
                    then_block,
                    else_block,
                } => {
                    let yes = self.flow.block();
                    let no = self.flow.block();
                    let done = self.flow.block();
                    let view = if let Some(name) = binding {
                        let cond = self.expr(condition);
                        let present = match cond.constant {
                            Some(Constant::Present(v)) => Some(v),
                            _ => None,
                        };
                        self.flow.branch(present, yes, no);
                        let ty = match &cond.ty {
                            Ty::Shared(t, true) => Ty::Shared(t.clone(), false),
                            Ty::Option(t) => (**t).clone(),
                            _ => {
                                if cond.ty != Ty::Error {
                                    self.error(
                                        if matches!(cond.ty, Ty::Shared(..)) {
                                            "E0403"
                                        } else {
                                            "E1101"
                                        },
                                        condition.span,
                                        "if let 需要 Option<T> 或可空的共享句柄",
                                    );
                                }
                                Ty::Error
                            }
                        };
                        Some((name, Value::new(ty)))
                    } else {
                        self.condition(condition, yes, no);
                        None
                    };
                    self.flow.enter(yes);
                    self.block(then_block, view);
                    self.flow.jump(done);
                    self.flow.enter(no);
                    self.block(else_block, None);
                    self.flow.jump(done);
                    self.flow.enter(done);
                }
                StmtKind::While { condition, body } => {
                    self.while_loop(condition, body);
                }
            }
        }
    }

    fn return_value(&mut self, expr: &Expr) {
        let target = &self.function.ret.ty;
        let value = self.expr_expected(expr, Some(target));
        if self.reject_escape(expr, &value.ty) {
            return;
        }
        if matches!(value.ty, Ty::View | Ty::ListView(_)) {
            self.view_escape(expr.span, &value);
        } else if *target == Ty::Void {
            self.error("E0107", expr.span, "void 函数只能使用空 return");
        } else {
            self.expect_stored(expr.span, target, &value);
            if self.symbols.unique(&value.ty) {
                self.check_builder_source(expr);
            }
        }
    }

    pub(super) fn reject_escape(&mut self, expr: &Expr, ty: &Ty) -> bool {
        if matches!(ty, Ty::Function(sig) if sig.mode != FnMode::Plain) {
            let mut d = Diagnostic::new(
                "E1703",
                expr.span,
                "借用回调只能同步调用或转借，不能保存或返回",
            );
            if let ExprKind::Name(name) = &expr.kind
                && let Some(id) = self.index(name)
            {
                d = d.related(self.locals[id].name.span, "borrow_parameter");
            } else if let ExprKind::Lambda(lambda) = &expr.kind
                && let Some(first) = lambda.captures.first()
            {
                d = d.related(first.name.span, "capture");
            }
            self.errors.push(d);
            return true;
        }
        self.symbols.reject_capture(ty, expr.span, self.errors)
    }

    fn expect_stored(&mut self, at: Span, target: &Ty, value: &Value) {
        if let (Ty::Function(expected), Ty::Function(actual)) = (target, &value.ty)
            && !expected.accepts(actual)
        {
            self.errors.push(mismatch("E1701", at, target, &value.ty));
        } else {
            self.expect(at, target, value);
        }
    }

    fn local_annotation(&mut self, annotation: &TypeRef) {
        let at = annotation.span;
        match &annotation.ty {
            Ty::Shared(target, _) => {
                // Shared handles are allowed here, unlike in function signatures.
                for arg in &target.args {
                    self.symbols.constraint(arg, at, self.errors);
                }
                if self
                    .symbols
                    .types
                    .get(target.name.as_str())
                    .is_some_and(|decl| {
                        decl.mutable && !decl.unique && decl.type_params.len() == target.args.len()
                    })
                {
                    self.symbols
                        .applied_bounds(&target.record(), at, self.errors);
                } else {
                    self.error(
                        "E0402",
                        at,
                        format!(
                            "{} 需要非独占的 mutable type 和匹配的类型实参",
                            annotation.ty
                        ),
                    );
                }
            }
            Ty::Function(sig) if sig.mode != FnMode::Plain => {
                self.symbols.value_type(annotation, self.errors);
                self.error("E1703", at, "借用回调类型只能用于形参");
            }
            ty => {
                self.symbols.value_type(annotation, self.errors);
                self.symbols.reject_capture(ty, at, self.errors);
            }
        }
    }

    fn local_binding(
        &mut self,
        name: &Name,
        mutable: bool,
        annotation: Option<&TypeRef>,
        init: &Expr,
    ) {
        let before = self.errors.len();
        if let Some(r) = annotation {
            self.local_annotation(r);
        }
        let mut value = self.expr_expected(init, annotation.map(|r| &r.ty));
        let escape = self.reject_escape(init, &value.ty);
        if self.symbols.unique(&value.ty) {
            self.check_builder_source(init);
        }
        if let Some(r) = annotation {
            if !escape {
                let conversion = self.errors.len();
                if matches!(&r.ty, Ty::Option(t) if t.as_ref() == &value.ty) {
                    self.errors.push(
                        mismatch("E0104", init.span, &r.ty, &value.ty)
                            .suggest("explicit_some", "使用 Some 显式构造可选值"),
                    );
                } else {
                    self.expect_stored(init.span, &r.ty, &value);
                }
                for d in &mut self.errors[conversion..] {
                    d.related.push((r.span, "local_annotation".into()));
                }
            }
            // A broken initializer cannot supply a constant or a view origin.
            if self.errors.len() != before || value.ty == Ty::Error {
                value = Value::new(r.ty.clone());
            } else {
                value.ty = r.ty.clone();
                value.shared_path = matches!(r.ty, Ty::Shared(..));
            }
        } else {
            match value.ty {
                Ty::Void => self.error("E0104", init.span, "void 表达式不能初始化变量"),
                Ty::Null => self.error("E0401", init.span, "不能仅从 null 推导共享目标类型"),
                _ => {}
            }
        }
        if mutable && matches!(value.ty, Ty::View | Ty::ListView(_)) {
            self.error(
                "E0901",
                name.span,
                format!("{} 只能使用 let 只读绑定", value.ty),
            );
        }
        self.bind(name, value, mutable);
    }

    // Branches and yields check their own inputs. Successful throwing calls
    // also produce fresh owners. Reading an existing owner is never a copy.
    pub(super) fn check_builder_source(&mut self, e: &Expr) {
        if !matches!(
            e.kind,
            ExprKind::Call(..)
                | ExprKind::Collection(..)
                | ExprKind::Try(..)
                | ExprKind::Move(_)
                | ExprKind::Match(..)
                | ExprKind::Block(_)
        ) {
            let mut diagnostic = Diagnostic::new(
                "E0203",
                e.span,
                "不能复制独占值，请新建或用 move 移交整个所有者",
            );
            if let Some(id) = root_name(e).and_then(|name| self.index(name)) {
                diagnostic = diagnostic.related(self.locals[id].name.span, "binding_declaration");
            }
            self.errors.push(diagnostic);
        }
    }

    fn destructure(&mut self, ty: &TypeRef, fields: &[(Name, Name)], expr: &Expr) {
        // Resolve the entire initializer before adding any field bindings.
        let source = self.expr_expected(expr, Some(&ty.ty));
        self.expect(expr.span, &ty.ty, &source);
        if self.symbols.unique(&source.ty) {
            self.check_builder_source(expr);
        }
        let (name, args) = generic::parts(&ty.ty).unwrap_or(("", &[]));
        let Some(&decl) = self.symbols.types.get(name) else {
            if ty.ty != Ty::Error {
                self.error("E1202", ty.span, format!("{} 不能按字段解构", ty.ty));
            }
            for (_, target) in fields {
                if target.text != "_" {
                    self.bind(target, Value::new(Ty::Error), false);
                }
            }
            return;
        };
        if args.len() != decl.type_params.len() || args.iter().any(|t| !self.symbols.storable(t)) {
            self.errors.push(
                Diagnostic::new(
                    "E1001",
                    ty.span,
                    format!(
                        "{} 需要 {} 个可存储的类型实参",
                        display_name(name),
                        decl.type_params.len()
                    ),
                )
                .related(decl.name.span, "type_declaration"),
            );
            return;
        }
        self.symbols.applied_bounds(&ty.ty, ty.span, self.errors);
        self.cleanup_fields(decl, args, fields, expr);
        let external = !self.same_module(decl.name.span.file, self.function.name.span.file);
        let mut seen = HashMap::new();
        let mut targets = HashMap::new();
        for (field, target) in fields {
            if let Some(previous) = seen.insert(&field.text, field.span) {
                self.errors.push(
                    Diagnostic::new("E1202", field.span, format!("重复解构字段 {}", field.text))
                        .related(previous, "previous_field"),
                );
            }
            let field_ty = match decl.fields.iter().find(|f| f.name.text == field.text) {
                Some(f) if external && !f.public => {
                    self.errors.push(
                        Diagnostic::new(
                            "E0604",
                            field.span,
                            format!("字段 {} 仅在声明模块中可见", field.text),
                        )
                        .related(f.name.span, "private_field"),
                    );
                    Ty::Error
                }
                Some(f) => {
                    self.access_member(field, &f.name, f.public);
                    f.ty.ty.substitute(&decl.type_params, args)
                }
                None => {
                    self.error(
                        "E1202",
                        field.span,
                        format!("{} 没有字段 {}", ty.ty, field.text),
                    );
                    Ty::Error
                }
            };
            if target.text == "_" {
                continue;
            }
            if let Some(previous) = targets.insert(&target.text, target.span) {
                self.errors.push(
                    Diagnostic::new(
                        "E1202",
                        target.span,
                        format!("重复的解构目标 {}", target.text),
                    )
                    .related(previous, "previous_binding"),
                );
            } else {
                self.bind(target, Value::new(field_ty), false);
            }
        }
        let mut missing = Diagnostic::new("E1202", ty.span, "");
        for field in &decl.fields {
            if !seen.contains_key(&field.name.text) {
                missing.missing_fields.push(field.name.text.clone());
                missing = missing.related(field.name.span, "missing_field");
            }
        }
        if !missing.missing_fields.is_empty() {
            missing.message = format!(
                "解构 {} 缺少字段 {}",
                ty.ty,
                missing.missing_fields.join("、")
            );
            self.errors.push(missing);
        }
    }

    fn assign(&mut self, target: &Expr, op: AssignOp, value: &Expr) {
        let before = self.errors.len();
        if matches!(target.kind, ExprKind::Index(..) | ExprKind::Slice(..)) {
            self.list_assign(target, op, value);
            return;
        }
        let mut reinit = None;
        let dest = match &target.kind {
            ExprKind::Name(name) if let Some(id) = self.index(name) => {
                let local = &self.locals[id];
                if !local.rebind {
                    self.errors.push(
                        Diagnostic::new(
                            "E0202",
                            target.span,
                            format!("不能替换绑定 {}", name.text),
                        )
                        .related(local.name.span, "fixed_binding"),
                    );
                } else if op == AssignOp::Set {
                    reinit = Some(local.slot);
                    if let ExprKind::Move(source) = &value.kind
                        && matches!(&source.kind, ExprKind::Name(n) if n.text == name.text)
                    {
                        self.errors.push(
                            Diagnostic::new("E0203", value.span, "不能将独占值移交给自身")
                                .related(target.span, "assignment_target"),
                        );
                    }
                } else {
                    self.flow.record(Op::Read(local.slot, target.span));
                }
                self.facts.types.insert(target.span, local.value.ty.clone());
                local.value.clone()
            }
            _ => {
                let dest = self.expr(target);
                if dest.ty != Ty::Error {
                    if !matches!(target.kind, ExprKind::Member(..))
                        || root_name(target).and_then(|n| self.index(n)).is_none()
                    {
                        self.error("E0202", target.span, "赋值目标必须是变量或可写字段");
                    } else {
                        self.writable(target, &dest, false);
                    }
                }
                dest
            }
        };
        self.check_access(target, true);
        let source = self.expr_expected(value, Some(&dest.ty));
        // A block in the RHS can consume the enclosing owner before the
        // store. A field write cannot reinitialize a moved aggregate.
        if matches!(target.kind, ExprKind::Member(..))
            && let Some(root) = root_name(target)
            && let Some(id) = self.index(root)
        {
            self.flow.record(Op::Read(self.locals[id].slot, root.span));
        }
        if op != AssignOp::Set {
            if dest.ty == Ty::Byte {
                self.errors
                    .push(mismatch("E0104", target.span, &Ty::Byte, &Ty::Int).suggest(
                        "checked_conversion",
                        "算术结果为 int，写回 byte 前请用 byte.FromInt 检查范围",
                    ));
            } else {
                self.expect(target.span, &Ty::Int, &dest);
            }
            self.expect(value.span, &Ty::Int, &source);
        } else {
            if !self.reject_escape(value, &source.ty) {
                self.expect_stored(value.span, &dest.ty, &source);
            }
            if self.symbols.unique(&source.ty) {
                self.check_builder_source(value);
            }
            if matches!(dest.ty, Ty::Shared(..)) && dest.readonly.is_none() {
                self.require_handle_write(value, &source);
            }
            if let Some(slot) = reinit
                && self.errors.len() == before
                && source.ty != Ty::Error
            {
                self.reinitialize(slot, target, &dest.ty);
                self.flow.set_count(slot, source.constant);
            }
        }
    }

    pub(super) fn require_handle_write(&mut self, expr: &Expr, value: &Value) {
        if let Ty::Shared(..) = value.ty
            && let Some(at) = value.readonly
        {
            self.errors.push(
                Diagnostic::new("E0404", expr.span, "不能把只读句柄赋给要求写权限的位置")
                    .related(at, "readonly_binding"),
            );
        }
    }
}

pub(super) fn root_name(mut expr: &Expr) -> Option<&Name> {
    while let ExprKind::Member(base, _) = &expr.kind {
        expr = base;
    }
    if let ExprKind::Name(name) = &expr.kind {
        Some(name)
    } else {
        None
    }
}
