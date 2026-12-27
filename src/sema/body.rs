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
        };
        if let Some(t) = owner {
            let ty = if shared_only(t) {
                Ty::Shared(t.name.text.clone(), false)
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
            let mut value = Value::new(p.ty.ty.clone());
            if value.ty == Ty::View {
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
        if f.ret.ty == Ty::View && !c.errors[start..].iter().any(|d| d.code == "E0902") {
            c.error(
                "E0902",
                f.ret.span,
                "用户函数不能返回 StringView，请返回位置或用 ToOwned() 复制文本",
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

    fn push(&mut self, name: &Name, mut value: Value, writable: bool, rebind: bool, owned: bool) {
        if !matches!(value.ty, Ty::Shared(..)) {
            // An ordinary value is a copy even when read through a shared path.
            value.readonly = None;
            value.shared_path = false;
        }
        if !writable {
            value.readonly.get_or_insert(name.span);
        }
        if rebind {
            value.constant = None;
        }
        self.locals.push(Local {
            slot: self.flow.declare(name, &value.ty),
            name: name.clone(),
            value,
            rebind,
            owned,
        });
    }

    pub(super) fn bind(&mut self, name: &Name, value: Value, mutable: bool) {
        if reserved(&name.text) {
            self.error(
                "E0101",
                name.span,
                format!("不能重定义内置名称 {}，请重命名", name.text),
            );
        } else if let Some(first) = self.locals[self.scope..]
            .iter()
            .find(|l| l.name.text == name.text)
        {
            self.errors.push(
                Diagnostic::new("E0101", name.span, format!("重复声明 {}", name.text))
                    .related(first.name.span, "previous_declaration"),
            );
        }
        self.push(name, value, mutable, mutable, true);
    }

    pub(super) fn index(&self, name: &Name) -> Option<usize> {
        self.locals.iter().rposition(|l| l.name.text == name.text)
    }

    pub(super) fn read(&mut self, name: &Name) -> Value {
        let Some(id) = self.index(name) else {
            self.error(
                "E0103",
                name.span,
                format!("找不到变量 {}", display_name(&name.text)),
            );
            return Value::new(Ty::Error);
        };
        self.flow.record(Op::Read(self.locals[id].slot, name.span));
        if let Some(loan) = self.loans.iter().find(|l| l.local == id && l.write) {
            self.errors.push(
                Diagnostic::new("E0204", name.span, format!("{} 已被独占借用", name.text))
                    .related(loan.span, "previous_borrow"),
            );
        }
        self.locals[id].value.clone()
    }

    pub(super) fn block(&mut self, block: &Block, binding: Option<(&Name, Value)>) {
        let old = self.scope;
        self.scope = self.locals.len();
        if let Some((name, value)) = binding {
            self.bind(name, value, false);
        }
        self.statements(block);
        self.locals.truncate(self.scope);
        self.scope = old;
    }

    pub(super) fn statements(&mut self, block: &Block) {
        for stmt in block {
            match &stmt.kind {
                StmtKind::Match(subject, arms) => {
                    self.match_statement(stmt.span, subject, arms);
                }
                StmtKind::Yield(e) => self.yield_value(stmt.span, e),
                StmtKind::Throw(e) => self.throw(stmt.span, e),
                StmtKind::Block(b) => self.block(b, None),
                StmtKind::Bind {
                    mutable,
                    name,
                    init,
                } => {
                    let value = self.expr(init);
                    match value.ty {
                        Ty::Void => self.error("E0104", init.span, "void 表达式不能初始化变量"),
                        Ty::Null => {
                            self.error("E0401", init.span, "不能仅从 null 推导共享目标类型")
                        }
                        Ty::Builder => self.check_builder_source(init),
                        Ty::View if *mutable => {
                            self.error("E0901", name.span, "StringView 只能使用 let 只读绑定")
                        }
                        _ => {}
                    }
                    self.bind(name, value, *mutable);
                }
                StmtKind::Assign { target, op, value } => self.assign(target, *op, value),
                StmtKind::Expr(e) => {
                    if self.expr(e).ty == Ty::Null {
                        self.error("E0401", e.span, "null 需要可空共享句柄作为上下文");
                    }
                }
                StmtKind::Return(e) => {
                    if let Some(e) = e {
                        let v = self.expr(e);
                        if v.ty == Ty::View {
                            self.view_escape(e.span, &v);
                        } else if self.function.ret.ty == Ty::Void {
                            self.error("E0107", e.span, "void 函数只能使用空 return");
                        } else {
                            self.expect(e.span, &self.function.ret.ty, &v);
                        }
                    } else if self.function.ret.ty != Ty::Void {
                        self.error(
                            "E0107",
                            stmt.span,
                            format!("需要返回 {} 值", self.function.ret.ty),
                        );
                    }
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
                        self.flow.branch(None, yes, no);
                        let ty = match &cond.ty {
                            Ty::Shared(t, true) => Ty::Shared(t.clone(), false),
                            _ => {
                                if cond.ty != Ty::Error {
                                    self.error(
                                        "E0403",
                                        condition.span,
                                        "if let 需要可空的共享句柄",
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
                    let head = self.flow.block();
                    let enter = self.flow.block();
                    let done = self.flow.block();
                    self.flow.jump(head);
                    self.flow.enter(head);
                    self.condition(condition, enter, done);
                    self.flow.enter(enter);
                    self.block(body, None);
                    self.flow.jump(head);
                    self.flow.enter(done);
                }
            }
        }
    }

    // Branches and yields check their own inputs. A newly constructed
    // builder can initialize a result, an existing owner cannot be copied.
    pub(super) fn check_builder_source(&mut self, e: &Expr) {
        if !matches!(
            e.kind,
            ExprKind::Call(..) | ExprKind::Match(..) | ExprKind::Block(_)
        ) {
            self.error(
                "E0203",
                e.span,
                "不能复制 StringBuilder，请用 StringBuilder() 新建，或向 move 参数移交整个构建器",
            );
        }
    }

    fn assign(&mut self, target: &Expr, op: AssignOp, value: &Expr) {
        // An assignment nested in a later argument can invalidate a previous
        // argument or receiver even when it never reads the old binding.
        if let Some(root) = root_name(target)
            && let Some(id) = self.index(root)
            && let Some(loan) = self.loans.iter().find(|l| l.local == id)
            && (!loan.write || matches!(target.kind, ExprKind::Name(_)))
        {
            self.errors.push(
                Diagnostic::new(
                    "E0204",
                    root.span,
                    format!("{} 已被借用，不能在调用期间写入", root.text),
                )
                .related(loan.span, "previous_borrow"),
            );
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
        let source = self.expr(value);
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
            self.expect(value.span, &dest.ty, &source);
            if dest.ty == Ty::Builder {
                self.check_builder_source(value);
            }
            if matches!(dest.ty, Ty::Shared(..)) && dest.readonly.is_none() {
                self.require_handle_write(value, &source);
            }
            if let Some(slot) = reinit {
                self.flow.record(Op::Write(slot));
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
