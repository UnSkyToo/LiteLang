use super::*;
use uses::Base;

impl<'a> Binder<'a, '_> {
    pub(super) fn declarations(&mut self, tree: &'a Program) {
        for t in &tree.types {
            self.parameters(&t.name, t.span, &t.type_params);
            self.bounds(&t.implements);
            self.constraints(&t.constraints);
            for field in &t.fields {
                self.ty(&field.ty);
            }
            for f in &t.methods {
                self.function(f, false);
            }
            self.frames.pop();
        }
        for e in &tree.enums {
            self.parameters(&e.name, e.span, &e.type_params);
            self.constraints(&e.constraints);
            for v in &e.variants {
                if let Some(ty) = &v.payload {
                    self.ty(ty);
                }
            }
            self.frames.pop();
        }
        for i in &tree.interfaces {
            self.parameters(&i.name, i.span, &i.type_params);
            self.constraints(&i.constraints);
            for f in &i.methods {
                self.function(f, true);
            }
            self.frames.pop();
        }
        for f in &tree.functions {
            self.function(f, false);
        }
    }

    fn parameters(&mut self, name: &Name, span: Span, params: &'a [Name]) {
        let parent = self.tables.declarations.get(&name.span).copied();
        self.push(span, None);
        for p in params {
            self.local(p, "type_parameter", parent, p.span);
        }
    }

    fn constraints(&mut self, clauses: &[Constraint]) {
        for c in clauses {
            self.simple(&c.parameter, "type");
            self.bounds(&c.bounds);
        }
    }

    fn bounds(&mut self, bounds: &[InterfaceRef]) {
        for bound in bounds {
            self.path(&self.path_parts(&bound.name), "type");
            for arg in &bound.args {
                self.ty(arg);
            }
        }
    }

    fn function(&mut self, f: &'a Function, contract: bool) {
        let id = self.tables.declarations.get(&f.name.span).copied();
        self.owner = id;
        self.parameters(&f.name, f.span, &f.type_params);
        self.ty(&f.ret);
        for p in &f.params {
            self.ty(&p.ty);
        }
        if let Some(err) = &f.throws {
            self.ty(err);
        }
        self.constraints(&f.constraints);

        if contract || f.external {
            self.push(f.span, None);
        } else {
            let span = self.block_span(f.span, f.name.span.end, &f.body);
            self.push(span, Some("function"));
        }
        for p in &f.params {
            self.local(&p.name, "parameter", id, p.name.span);
        }
        self.statements(&f.body);
        self.frames.pop();
        self.frames.pop();
        self.owner = None;
    }

    fn binding(&mut self, name: &'a Name, extent: Span) {
        self.local(name, "local", self.owner, extent);
    }

    fn block(
        &mut self,
        outer: Span,
        after: usize,
        body: &'a Block,
        binding: Option<&'a Name>,
    ) -> Span {
        let span = self.block_span(outer, after, body);
        self.push(span, Some("block"));
        if let Some(n) = binding {
            self.binding(n, n.span);
        }
        self.statements(body);
        self.frames.pop();
        span
    }

    fn pattern<T>(&mut self, arm: &Arm<T>) {
        self.path(&self.path_parts(&arm.pattern), "variant");
        for t in &arm.type_args {
            self.ty(t);
        }
    }

    fn statements(&mut self, body: &'a Block) {
        use StmtKind::*;
        for stmt in body {
            let span = stmt.span;
            match &stmt.kind {
                Error | Continue | Break | Return(None) => {}
                Block(body) => {
                    self.block(span, span.start, body, None);
                }
                If {
                    binding,
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expr(condition, "read");
                    let then = self.block(span, condition.span.end, then_block, binding.as_ref());
                    // An absent else and an empty block are both empty Vecs.
                    // "else if" is stored as a single statement without braces.
                    let mut tail =
                        positions::tokens(self.source, Span::at(span.file, then.end, span.end));
                    if let Some(keyword) = tail.next().filter(|t| t.text == "else") {
                        if tail.next().is_some_and(|t| t.text == "if") {
                            self.statements(else_block);
                        } else {
                            self.block(span, keyword.span.end, else_block, None);
                        }
                    }
                }
                While { condition, body } => {
                    self.expr(condition, "read");
                    self.block(span, condition.span.end, body, None);
                }
                Foreach {
                    binding,
                    source,
                    body,
                } => {
                    self.expr(source, "read");
                    self.block(span, source.span.end, body, Some(binding));
                }
                Destructure { ty, fields, value } => {
                    self.ty(ty);
                    self.expr(value, "read");
                    for (field, target) in fields {
                        self.member(Base::Value, field, "field");
                        self.binding(target, span);
                    }
                }
                Bind {
                    name,
                    annotation,
                    init,
                    ..
                } => {
                    if let Some(ty) = annotation {
                        self.ty(ty);
                    }
                    self.expr(init, "read");
                    self.binding(name, span);
                }
                Assign { target, value, .. } => {
                    self.expr(target, "write");
                    self.expr(value, "read");
                }
                Match(subject, arms) => {
                    self.expr(subject, "read");
                    for arm in arms {
                        self.pattern(arm);
                        self.block(
                            arm.span,
                            arm.pattern.span.end,
                            &arm.body,
                            arm.binding.as_ref(),
                        );
                    }
                }
                Return(Some(value)) | Expr(value) | Throw(value) | Yield(value) => {
                    self.expr(value, "read");
                }
            }
        }
    }

    fn argument_list(&mut self, args: &'a [Arg]) {
        for arg in args {
            let role = match arg.mode {
                Mode::Read => "read",
                Mode::Mut => "write",
                Mode::Move => "move",
            };
            self.expr(&arg.expr, role);
        }
    }

    fn expression_arm(&mut self, arm: &'a Arm<Expr>) {
        self.pattern(arm);
        if let ExprKind::Block(body) = &arm.body.kind {
            self.block(
                arm.body.span,
                arm.body.span.start,
                body,
                arm.binding.as_ref(),
            );
        } else if let Some(n) = &arm.binding
            && n.text != "_"
        {
            self.push(arm.span, Some("arm"));
            self.binding(n, n.span);
            self.expr(&arm.body, "read");
            self.frames.pop();
        } else {
            self.expr(&arm.body, "read");
        }
    }

    fn expr(&mut self, expr: &'a Expr, role: &str) -> Base {
        use ExprKind::*;
        match &expr.kind {
            Error => return Base::Blocked,
            Name(name) => return self.simple(name, role),
            Lambda(lambda) => {
                // Captures are uses in the enclosing scope, never new declarations.
                // Leave outer bindings visible even for a missing capture so the
                // checker can relate the offending use to its original declaration.
                for capture in &lambda.captures {
                    let role = if capture.mode == Mode::Mut {
                        "write"
                    } else {
                        "read"
                    };
                    self.simple(&capture.name, role);
                }
                self.push(expr.span, Some("function"));
                for param in &lambda.params {
                    self.local(&param.name, "parameter", self.owner, param.name.span);
                }
                match &lambda.body {
                    LambdaBody::Expr(value) => {
                        self.expr(value, "read");
                    }
                    LambdaBody::Block(body, _) => self.statements(body),
                }
                self.frames.pop();
            }
            Member(obj, name) | OptionalMember(obj, name) => {
                let base = self.expr(obj, "base");
                return self.member(base, name, role);
            }
            Generic(callee, types) => {
                let base = self.expr(callee, role);
                for ty in types {
                    self.ty(ty);
                }
                return base;
            }
            Call(callee, args) => {
                let base = self.expr(callee, "call");
                self.argument_list(args);
                if matches!(base, Base::Blocked) {
                    return Base::Blocked;
                }
            }
            Shared(path, args) | SharedGeneric(path, _, args) => {
                self.path(&self.path_parts(path), "construct");
                if let SharedGeneric(_, types, _) = &expr.kind {
                    for t in types {
                        self.ty(t);
                    }
                }
                self.argument_list(args);
            }
            With(value, fields) => {
                self.expr(value, "read");
                for (name, init) in fields {
                    self.member(Base::Value, name, "field");
                    self.expr(init, "read");
                }
            }
            Try(value, mapping) => {
                self.expr(value, "read");
                if let Some(path) = mapping {
                    self.path(&self.path_parts(path), "variant");
                }
            }
            Move(value) => {
                self.expr(value, "move");
            }
            Unary(_, value) | FromEnd(value) | Spread(value) => {
                self.expr(value, "read");
            }
            Binary(_, left, right) | Pair(left, right) | Index(left, right) => {
                self.expr(left, "read");
                self.expr(right, "read");
            }
            Slice(value, lo, hi) => {
                self.expr(value, "read");
                if let Some(e) = lo {
                    self.expr(e, "read");
                }
                if let Some(e) = hi {
                    self.expr(e, "read");
                }
            }
            Collection(_, _, items) | List(items) | Interpolate(items) => {
                if let Collection(name, types, _) = &expr.kind {
                    self.simple(name, "construct");
                    for t in types {
                        self.ty(t);
                    }
                }
                for item in items {
                    self.expr(item, "read");
                }
            }
            Block(body) => {
                self.block(expr.span, expr.span.start, body, None);
            }
            Match(subject, arms) => {
                self.expr(subject, "read");
                for arm in arms {
                    self.expression_arm(arm);
                }
            }
            Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null => {}
        }
        Base::Value
    }
}
