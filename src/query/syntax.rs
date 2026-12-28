//! Additional context from the original AST, keyed by the identifier spans
//! in Index. No scanning of string contents or re-parsing of partial text.
use super::*;

pub(super) struct Call<'a> {
    pub span: Span,
    pub args: &'a [Arg],
    pub handling: &'static str,
    pub mapping: Option<&'a Name>,
}

#[derive(Default)]
pub(super) struct Evidence<'a> {
    pub calls: BTreeMap<Span, Call<'a>>,
    pub patterns: Vec<(Span, Span)>,
}

fn callee(e: &Expr) -> Option<Span> {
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
                Yield(e)
                | Expr(e)
                | Throw(e)
                | Return(Some(e))
                | Bind { init: e, .. }
                | Destructure { value: e, .. } => self.expr(e),
                Assign { target, value, .. } => {
                    self.expr(target);
                    self.expr(value);
                }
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

    fn expr(&mut self, e: &'a Expr) {
        self.handled(e, "none", None);
    }

    fn handled(&mut self, e: &'a Expr, handling: &'static str, mapping: Option<&'a Name>) {
        use ExprKind::*;
        match &e.kind {
            Call(target, args) => {
                if let Some(key) = callee(target) {
                    self.calls.insert(
                        key,
                        self::Call {
                            span: e.span,
                            args,
                            handling,
                            mapping,
                        },
                    );
                }
                self.expr(target);
                for arg in args {
                    self.expr(&arg.expr);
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
                    self.expr(&arm.body);
                }
            }
            Pair(l, r) | Binary(_, l, r) | Index(l, r) => {
                self.expr(l);
                self.expr(r);
            }
            Generic(x, _)
            | OptionalMember(x, _)
            | Member(x, _)
            | FromEnd(x)
            | Unary(_, x)
            | Spread(x)
            | Move(x) => self.expr(x),
            Slice(x, lo, hi) => {
                self.expr(x);
                for bound in lo.iter().chain(hi) {
                    self.expr(bound);
                }
            }
            Block(body) => self.block(body),
            Collection(_, _, items) | Interpolate(items) | List(items) => {
                for item in items {
                    self.expr(item);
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
                    self.expr(&arg.expr);
                }
            }
            Error | Byte(_) | Char(_) | Int(_) | Bool(_) | String(_) | Null | Name(_) => {}
        }
    }
}
