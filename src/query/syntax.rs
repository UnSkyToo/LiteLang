//! Additional context from the original AST, keyed by the identifier spans
//! in Index. No scanning of string contents or re-parsing of partial text.
use super::*;

pub(super) struct Call<'a> {
    pub span: Span,
    pub target: &'a Expr,
    pub args: &'a [Arg],
    pub handling: &'static str,
    pub mapping: Option<&'a Name>,
}

#[derive(Default)]
pub(super) struct Evidence<'a> {
    pub calls: BTreeMap<Span, Call<'a>>,
    pub patterns: Vec<(Span, Span)>,
    pub expressions: Vec<&'a Expr>,
    pub locals: BTreeMap<Span, (&'a Expr, Option<&'a TypeRef>, bool)>,
    pub assignments: Vec<(Span, &'a Expr)>,
    pub roles: BTreeMap<Span, &'static str>,
}

pub(super) fn callee(e: &Expr) -> Option<Span> {
    match &e.kind {
        ExprKind::Name(n) | ExprKind::Member(_, n) | ExprKind::OptionalMember(_, n) => Some(n.span),
        ExprKind::Generic(inner, _) => callee(inner),
        _ => None,
    }
}

impl<'a> Evidence<'a> {
    pub fn collect(a: &'a Analysis, files: BTreeSet<FileId>) -> Self {
        let mut result = Self::default();
        for id in files {
            let p = &a.snapshot.files[id].tree;
            for f in p
                .functions
                .iter()
                .chain(p.types.iter().flat_map(|t| &t.methods))
            {
                result.block(&f.body);
            }
        }
        result
    }

    fn block(&mut self, block: &'a Block) {
        use StmtKind::*;
        for stmt in block {
            match &stmt.kind {
                Error | Break | Continue | Return(None) => {}
                Yield(e) => self.role(e, "yield"),
                Throw(e) => self.role(e, "throw"),
                Return(Some(e)) => self.role(e, "return"),
                Bind {
                    name,
                    init,
                    annotation,
                    mutable,
                } => {
                    self.locals
                        .insert(name.span, (init, annotation.as_ref(), *mutable));
                    let start = annotation.as_ref().map_or(name.span.end, |t| t.span.end);
                    self.assignments
                        .push((Span::at(stmt.span.file, start, init.span.start), init));
                    self.role(init, "initializer");
                }
                Expr(e) | Destructure { value: e, .. } => self.expr(e),
                Assign { target, value, .. } => {
                    self.assignments.push((
                        Span::at(stmt.span.file, target.span.end, value.span.start),
                        value,
                    ));
                    self.role(target, "assignment_target");
                    self.role(value, "assignment");
                }
                Block(body) => self.block(body),
                While { condition, body }
                | Foreach {
                    source: condition,
                    body,
                    ..
                } => {
                    self.role(
                        condition,
                        if matches!(stmt.kind, While { .. }) {
                            "condition"
                        } else {
                            "source"
                        },
                    );
                    self.block(body);
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.role(condition, "condition");
                    self.block(then_block);
                    self.block(else_block);
                }
                Match(subject, arms) => {
                    self.handled(subject, "match", None);
                    for arm in arms {
                        self.patterns.push((stmt.span, arm.pattern.span));
                        self.block(&arm.body);
                    }
                }
            }
        }
    }

    fn role(&mut self, e: &'a Expr, role: &'static str) {
        self.roles.insert(e.span, role);
        self.expr(e);
    }

    fn expr(&mut self, e: &'a Expr) {
        self.handled(e, "none", None);
    }

    fn handled(&mut self, e: &'a Expr, handling: &'static str, mapping: Option<&'a Name>) {
        use ExprKind::*;
        self.expressions.push(e);
        match &e.kind {
            Lambda(lambda) => match &lambda.body {
                LambdaBody::Expr(body) => self.role(body, "lambda_return"),
                LambdaBody::Block(body, _) => self.block(body),
            },
            Call(target, args) => {
                self.calls.insert(
                    callee(target).unwrap_or(target.span),
                    self::Call {
                        span: e.span,
                        target,
                        args,
                        handling,
                        mapping,
                    },
                );
                self.role(target, "callee");
                for arg in args {
                    self.role(&arg.expr, "argument");
                }
            }
            Try(call, map) => self.handled(
                call,
                if map.is_some() { "map" } else { "propagate" },
                map.as_ref(),
            ),
            Match(subject, arms) => {
                self.handled(subject, "match", None);
                for arm in arms {
                    self.patterns.push((e.span, arm.pattern.span));
                    self.role(&arm.body, "branch");
                }
            }
            Pair(l, r) | Binary(_, l, r) | Index(l, r) => {
                self.expr(l);
                self.expr(r);
            }
            OptionalMember(x, _) | Member(x, _) => self.role(x, "receiver"),
            Generic(x, _) | FromEnd(x) | Unary(_, x) | Spread(x) | Move(x) => self.expr(x),
            Slice(x, lo, hi) => {
                self.expr(x);
                for bound in lo.iter().chain(hi) {
                    self.expr(bound);
                }
            }
            Block(body) => self.block(body),
            Collection(_, _, items) | List(items) => {
                for item in items {
                    self.role(item, "element");
                }
            }
            Interpolate(items) => {
                for item in items {
                    self.role(item, "interpolation");
                }
            }
            With(value, fields) => {
                self.expr(value);
                for (_, x) in fields {
                    self.expr(x);
                }
            }
            Shared(_, args) | SharedGeneric(_, _, args) => {
                for arg in args {
                    self.role(&arg.expr, "argument");
                }
            }
            Error | Byte(_) | Char(_) | Int(_) | Bool(_) | String(_) | Null | Name(_) => {}
        }
    }
}
