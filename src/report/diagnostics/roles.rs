//! Use exact AST edges for position-specific reasons. A mismatch somewhere
//! inside an argument is not necessarily a mismatch with the formal type.
use super::*;

// The checker reports the two argument sites of a conflict. A type parameter
// nested in a container can be just as relevant as a bare parameter.
fn mentions(ty: &Ty, name: &str) -> bool {
    match ty {
        Ty::Param(n) => n == name,
        Ty::Generic(_, args) => args.iter().any(|t| mentions(t, name)),
        Ty::Function(sig) => {
            sig.params.iter().any(|(_, t)| mentions(t, name))
                || mentions(&sig.ret, name)
                || sig.throws.as_ref().is_some_and(|t| mentions(t, name))
        }
        Ty::List(t) | Ty::ListView(t) | Ty::ListBuilder(t) | Ty::Option(t) => mentions(t, name),
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Roles {
    mismatches: HashMap<Span, &'static str>,
    arguments: HashMap<Span, (Span, usize)>,
    captures: HashMap<Span, bool>,
}

impl Roles {
    pub(super) fn collect(a: &Analysis) -> Self {
        let mut roles = Self::default();
        let mut files = BTreeSet::new();
        for d in &a.diagnostics {
            if matches!(d.code, "E0104" | "E1002" | "E1702") {
                files.insert(d.primary.file);
                roles.mismatches.insert(d.primary, "type_mismatch");
                if let Some(first) = d.related_site("first_inference") {
                    roles.mismatches.entry(first).or_insert("type_mismatch");
                }
            }
        }
        for id in files {
            let Some(file) = a.snapshot.files.get(id) else {
                continue;
            };
            let p = &file.tree;
            for f in p
                .functions
                .iter()
                .chain(p.types.iter().flat_map(|t| &t.methods))
            {
                roles.block(&f.body);
            }
        }
        roles
    }

    pub(super) fn mismatch(&self, site: Span) -> &'static str {
        self.mismatches
            .get(&site)
            .copied()
            .unwrap_or("type_mismatch")
    }

    pub(super) fn capture(&self, site: Span) -> &'static str {
        match self.captures.get(&site) {
            Some(true) => "invalid_capture_mode",
            Some(false) => "invalid_capture",
            None => "missing_capture",
        }
    }

    // Only consult the callee resolved for this failed target. In particular,
    // never use the first type parameter when several could have contributed.
    pub(super) fn parameter(&self, a: &Analysis, target: &str, d: &Diagnostic) -> Option<Span> {
        let &(callee, i) = self.arguments.get(&d.primary)?;
        let &(other, j) = self.arguments.get(&d.related_site("first_inference")?)?;
        if callee != other {
            return None;
        }
        let (p, facts) = a.evidence(target)?;
        let definition = facts.resolved.get(&callee).copied().or_else(|| {
            let usage = a
                .index
                .uses
                .iter()
                .find(|u| u.span == callee && !u.typed && u.state == "resolved")?;
            Some(a.index.symbols[usage.definition?].span)
        })?;
        let f = p
            .functions
            .iter()
            .chain(p.types.iter().flat_map(|t| &t.methods))
            .find(|f| f.name.span == definition)?;
        let current = &f.params.get(i)?.ty.ty;
        let previous = &f.params.get(j)?.ty.ty;
        let mut candidates = f
            .type_params
            .iter()
            .filter(|p| mentions(current, &p.text) && mentions(previous, &p.text));
        let only = candidates.next()?;
        candidates.next().is_none().then_some(only.span)
    }

    fn position(&mut self, e: &Expr, reason: &'static str) {
        if let Some(slot) = self.mismatches.get_mut(&e.span) {
            *slot = reason;
        }
        self.expr(e);
    }

    fn block(&mut self, block: &Block) {
        use StmtKind::*;
        for s in block {
            match &s.kind {
                Error | Break | Continue | Return(None) => {}
                Return(Some(e)) => self.position(e, "return_type_mismatch"),
                Bind { init, .. } => self.position(init, "initializer_type_mismatch"),
                Assign { target, value, .. } => {
                    self.expr(target);
                    self.position(value, "assignment_type_mismatch");
                }
                Yield(e) | Throw(e) | Expr(e) | Destructure { value: e, .. } => self.expr(e),
                Block(body) => self.block(body),
                While { condition, body }
                | Foreach {
                    source: condition,
                    body,
                    ..
                } => {
                    self.expr(condition);
                    self.block(body);
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(condition);
                    self.block(then_block);
                    self.block(else_block);
                }
                Match(e, arms) => {
                    self.expr(e);
                    for arm in arms {
                        self.block(&arm.body);
                    }
                }
            }
        }
    }

    fn expr(&mut self, e: &Expr) {
        use ExprKind::*;
        match &e.kind {
            Lambda(l) => {
                for c in &l.captures {
                    self.captures.insert(c.span, c.mode != Mode::Read);
                    self.captures.insert(c.name.span, c.mode != Mode::Read);
                }
                match &l.body {
                    LambdaBody::Expr(body) => self.position(body, "return_type_mismatch"),
                    LambdaBody::Block(body, _) => self.block(body),
                }
            }
            Call(callee, args) => {
                self.expr(callee);
                let key = match &callee.kind {
                    Member(_, n) | OptionalMember(_, n) | Name(n) => n.span,
                    _ => callee.span,
                };
                for (i, arg) in args.iter().enumerate() {
                    if self.mismatches.contains_key(&arg.expr.span) {
                        self.arguments.insert(arg.expr.span, (key, i));
                    }
                    self.position(&arg.expr, "argument_type_mismatch");
                }
            }
            Shared(_, args) | SharedGeneric(_, _, args) => {
                for arg in args {
                    self.position(&arg.expr, "argument_type_mismatch");
                }
            }
            Block(body) => self.block(body),
            Match(test, arms) => {
                self.expr(test);
                for arm in arms {
                    self.expr(&arm.body);
                }
            }
            Pair(x, y) | Binary(_, x, y) | Index(x, y) => {
                self.expr(x);
                self.expr(y);
            }
            Try(x, _)
            | OptionalMember(x, _)
            | Member(x, _)
            | Generic(x, _)
            | Spread(x)
            | Move(x)
            | FromEnd(x)
            | Unary(_, x) => self.expr(x),
            Slice(x, lo, hi) => {
                self.expr(x);
                for bound in lo.iter().chain(hi) {
                    self.expr(bound);
                }
            }
            Collection(_, _, items) | List(items) | Interpolate(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            With(base, fields) => {
                self.expr(base);
                for (_, field) in fields {
                    self.expr(field);
                }
            }
            Error | Byte(_) | Char(_) | Int(_) | Bool(_) | String(_) | Null | Name(_) => {}
        }
    }
}
