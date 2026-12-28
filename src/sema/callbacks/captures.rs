use super::*;
use std::collections::HashSet;

impl Checker<'_, '_> {
    // Every listed place is borrowed at the argument site, including an unused
    // capture. The enclosing call releases these loans along with its arguments.
    pub(super) fn capture_list(
        &mut self,
        site: Span,
        lambda: &Lambda,
        target: Option<&FnType>,
    ) -> Vec<Capture> {
        let mut seen = HashMap::new();
        let mut captures = vec![];
        let nested = self.function.name.span == self.function.span;
        if let Some(first) = lambda.captures.first() {
            if target.is_none() {
                self.errors.push(
                    Diagnostic::new("E1703", site, "带捕获的 Lambda 只能直接传给借用回调形参")
                        .related(first.name.span, "capture"),
                );
            }
            if nested {
                self.errors.push(
                    Diagnostic::new("E1702", first.name.span, "暂不支持嵌套捕获")
                        .related(self.function.name.span, "outer_lambda"),
                );
            }
        }
        for item in &lambda.captures {
            let n = &item.name;
            let Some(id) = self.index(n) else {
                self.error(
                    "E1702",
                    n.span,
                    format!("{} 不是可捕获的局部绑定或形参", n.text),
                );
                continue;
            };
            let definition = self.locals[id].name.span;
            self.facts.resolved.insert(n.span, definition);
            if let Some(&first) = seen.get(&definition) {
                self.errors.push(
                    Diagnostic::new("E1702", n.span, format!("重复捕获 {}", n.text))
                        .related(first, "previous_capture")
                        .related(definition, "binding_declaration"),
                );
                continue;
            }
            seen.insert(definition, n.span);
            let write = item.mode == Mode::Mut;
            let value = self.read_root(n);
            let reason = if n.text == "this" {
                Some("不能捕获 this，请显式传入所需参数")
            } else if item.mode == Mode::Move {
                Some("只能只读或可写借用捕获，不能移交")
            } else if matches!(&value.ty, Ty::Function(sig) if sig.mode != FnMode::Plain) {
                Some("借用回调只能同步调用或转借，不能再次捕获")
            } else if write && target.is_some_and(|sig| sig.mode == FnMode::Borrow) {
                Some("只读回调不能使用可写捕获")
            } else if write && value.readonly.is_some() {
                Some("不能对只读绑定作可写捕获")
            } else {
                None
            };
            if let Some(message) = reason {
                self.errors.push(
                    Diagnostic::new("E1702", n.span, message)
                        .related(definition, "binding_declaration")
                        .related(site, "lambda"),
                );
            } else if !nested && target.is_some_and(|sig| sig.mode != FnMode::Plain) {
                self.borrow(
                    &Expr {
                        kind: ExprKind::Name(n.clone()),
                        span: n.span,
                    },
                    write,
                );
            }
            captures.push(Capture {
                name: n.clone(),
                definition,
                mode: item.mode,
                ty: value.ty,
            });
        }
        captures
    }

    pub(super) fn capture_scope(
        &mut self,
        outer: &[Local],
        captures: &[Capture],
        writable: bool,
    ) -> HashSet<Span> {
        let mut blocked = HashSet::new();
        let by_declaration = captures
            .iter()
            .map(|c| (c.definition, c))
            .collect::<HashMap<_, _>>();
        let mut scope = Scope::default();
        for p in &self.function.params {
            scope.bind(&p.name);
        }
        scope.block(&self.function.body);
        for local in outer.iter().rev() {
            let definition = local.name.span;
            let capture = by_declaration.get(&definition);
            let Some(uses) = scope.outer.remove(local.name.text.as_str()) else {
                continue;
            };
            // Shadowing is rejected by the regular binding checks. Missing
            // captures still resolve to the outer name for error recovery,
            // without changing the environment or borrowing the missing place.
            for site in uses {
                self.facts.resolved.insert(site, definition);
                if capture.is_none() {
                    self.errors.push(
                        Diagnostic::new(
                            "E1702",
                            site,
                            format!("Lambda 未显式捕获 {}", local.name.text),
                        )
                        .related(definition, "binding_declaration")
                        .related(self.function.name.span, "lambda"),
                    );
                }
            }
            let requested_write = capture.is_some_and(|c| c.mode == Mode::Mut);
            let write = requested_write
                && writable
                && local.name.text != "this"
                && local.value.readonly.is_none();
            if capture.is_none() || requested_write && !write {
                blocked.insert(definition);
            }
            let value = self.callback_binding(&local.value.ty, definition);
            self.push(&local.name, value, write, write && local.rebind, false);
        }
        blocked
    }
}

// Collect free uses before checking the body. A flow-only walk would miss
// unreachable uses, writes without a read, and the base of a member chain.
// Keep declarations as empty entries to check the no-shadowing rule too.
#[derive(Default)]
struct Scope<'a> {
    bound: Vec<&'a str>,
    outer: HashMap<&'a str, Vec<Span>>,
}

impl<'a> Scope<'a> {
    fn bind(&mut self, name: &'a Name) {
        self.outer.entry(&name.text).or_default();
        self.bound.push(&name.text);
    }

    fn block(&mut self, body: &'a Block) {
        use StmtKind::*;
        let mark = self.bound.len();
        for stmt in body {
            match &stmt.kind {
                Error | Break | Continue | Return(None) => {}
                Expr(e) | Return(Some(e)) | Throw(e) | Yield(e) => self.expr(e),
                Bind { name, init, .. } => {
                    self.expr(init);
                    self.bind(name);
                }
                Destructure { fields, value, .. } => {
                    self.expr(value);
                    for (_, n) in fields {
                        self.bind(n);
                    }
                }
                Assign { target, value, .. } => {
                    self.expr(target);
                    self.expr(value);
                }
                Block(b) => self.block(b),
                If {
                    binding,
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expr(condition);
                    self.branch(binding.as_ref(), then_block);
                    self.block(else_block);
                }
                While { condition, body } => {
                    self.expr(condition);
                    self.block(body);
                }
                Foreach {
                    binding,
                    source,
                    body,
                } => {
                    self.expr(source);
                    self.branch(Some(binding), body);
                }
                Match(subject, arms) => {
                    self.expr(subject);
                    for arm in arms {
                        self.branch(arm.binding.as_ref(), &arm.body);
                    }
                }
            }
        }
        self.bound.truncate(mark);
    }

    fn branch(&mut self, binding: Option<&'a Name>, body: &'a Block) {
        let mark = self.bound.len();
        if let Some(n) = binding {
            self.bind(n);
        }
        self.block(body);
        self.bound.truncate(mark);
    }

    fn expr(&mut self, e: &'a Expr) {
        use ExprKind::*;
        match &e.kind {
            Name(n) => {
                if !self.bound.contains(&n.text.as_str()) {
                    self.outer.entry(&n.text).or_default().push(n.span);
                }
            }
            Lambda(inner) => {
                // Carry the lexical context to the next body for diagnostics,
                // without treating its references as captures in this body.
                let mut nested = Scope::default();
                for b in inner.params.iter().chain(&inner.captures) {
                    nested.bind(&b.name);
                }
                match &inner.body {
                    LambdaBody::Expr(value) => nested.expr(value),
                    LambdaBody::Block(body, _) => nested.block(body),
                }
                for name in nested.outer.keys() {
                    self.outer.entry(name).or_default();
                }
            }
            Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null => {}
            Move(x)
            | Generic(x, _)
            | Member(x, _)
            | OptionalMember(x, _)
            | Try(x, _)
            | Unary(_, x)
            | FromEnd(x)
            | Spread(x) => self.expr(x),
            Binary(_, a, b) | Index(a, b) | Pair(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            Slice(base, start, end) => {
                self.expr(base);
                for bound in start.iter().chain(end) {
                    self.expr(bound);
                }
            }
            With(base, fields) => {
                self.expr(base);
                for (_, value) in fields {
                    self.expr(value);
                }
            }
            Collection(_, _, items) | List(items) | Interpolate(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            Call(_, args) | Shared(_, args) | SharedGeneric(_, _, args) => {
                if let Call(callee, _) = &e.kind {
                    self.expr(callee);
                }
                for arg in args {
                    self.expr(&arg.expr);
                }
            }
            Block(b) => self.block(b),
            Match(subject, arms) => {
                self.expr(subject);
                for arm in arms {
                    let mark = self.bound.len();
                    if let Some(n) = &arm.binding {
                        self.bind(n);
                    }
                    self.expr(&arm.body);
                    self.bound.truncate(mark);
                }
            }
        }
    }
}
