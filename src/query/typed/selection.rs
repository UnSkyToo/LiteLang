//! Exact byte selection on the original (unlowered) AST. Lex only a token
//! interval delimited by child nodes, never arbitrary text inside a comment.
use super::*;
use crate::parser::lexer::{Lexer, TokenKind};

pub(super) struct Selection<'a> {
    pub site: Span,
    pub role: &'static str,
    pub expr: Option<&'a Expr>,
    pub name: Option<Span>,
    pub parent: Option<Span>,
    pub call: Option<(Span, &'a syntax::Call<'a>)>,
}

fn hits(span: Span, at: usize) -> bool {
    span.start <= at && at < span.end
}

fn token(a: &Analysis, span: Span) -> Option<Span> {
    let mut lexer = Lexer::new(a.snapshot.text(span), span.file);
    loop {
        let word = lexer.next_token().ok()?;
        if word.text == "(" {
            continue;
        }
        if word.kind == TokenKind::Eof {
            return None;
        }
        let end = if word.kind == TokenKind::StringStart {
            lexer.string_part(word).ok()?.2.span.end
        } else {
            word.span.end
        };
        return Some(Span::at(
            span.file,
            span.start + word.span.start,
            span.start + end,
        ));
    }
}

fn hit(a: &Analysis, e: &Expr, at: usize, role: Option<&str>) -> Option<(Span, &'static str)> {
    use ExprKind::*;
    let span = e.span;
    let gap = |lo, hi| token(a, Span::at(span.file, lo, hi));
    let (site, role) = match &e.kind {
        Name(n) => (n.span, "name"),
        Member(base, n) | OptionalMember(base, n) => {
            if hits(n.span, at) {
                (n.span, "member")
            } else {
                (gap(base.span.end, n.span.start)?, "operator")
            }
        }
        String(_) if role == Some("interpolation") && !a.snapshot.text(span).starts_with('"') => {
            (span, "literal")
        }
        Byte(_) | Char(_) | String(_) | Int(_) | Bool(_) | Null => (token(a, span)?, "literal"),
        Binary(_, l, r) | Pair(l, r) => (gap(l.span.end, r.span.start)?, "operator"),
        Unary(_, x) | FromEnd(x) | Move(x) | Spread(x) => {
            (gap(span.start, x.span.start)?, "operator")
        }
        Try(x, _) => (gap(x.span.end, span.end)?, "operator"),
        Index(x, _) => (gap(x.span.end, span.end)?, "operator"),
        Slice(x, lo, hi) => {
            let opening = gap(x.span.end, span.end)?;
            if hits(opening, at) {
                (opening, "operator")
            } else {
                let start = lo.as_ref().map_or(opening.end, |e| e.span.end);
                let end = hi.as_ref().map_or(span.end, |e| e.span.start);
                (gap(start, end)?, "operator")
            }
        }
        List(_) | Match(..) | Block(_) | Interpolate(_) => (token(a, span)?, "expression"),
        Collection(n, ..) | Shared(n, _) | SharedGeneric(n, ..) => (n.span, "name"),
        With(x, _) => (gap(x.span.end, span.end)?, "operator"),
        Lambda(lambda) => {
            let start = lambda
                .params
                .last()
                .or_else(|| lambda.captures.last())
                .map_or(span.start, |param| param.span.end);
            let mut lexer = Lexer::new(
                a.snapshot.text(Span::at(span.file, start, span.end)),
                span.file,
            );
            loop {
                let t = lexer.next_token().ok()?;
                match t.text {
                    "=>" => {
                        break (
                            Span::at(span.file, start + t.span.start, start + t.span.end),
                            "operator",
                        );
                    }
                    "(" | ")" | "]" => (),
                    _ => return None,
                }
            }
        }
        _ => return None,
    };
    hits(site, at).then_some((site, role))
}

pub(super) fn locate<'a>(
    a: &'a Analysis,
    tree: &'a syntax::Evidence<'a>,
    file: FileId,
    offset: Option<usize>,
    exact: Option<Span>,
    diagnostic: bool,
) -> Option<Selection<'a>> {
    let at = offset.or(exact.map(|s| s.start))?;
    let mut nodes: Vec<_> = tree
        .expressions
        .iter()
        .copied()
        .filter(|e| hits(e.span, at))
        .collect();
    nodes.sort_by_key(|e| e.span.end - e.span.start);
    let exact_node = exact.and_then(|s| nodes.iter().find(|e| e.span == s).copied());
    let (site, mut role, mut expr) = if let Some(e) = exact_node {
        (e.span, "expression", Some(e))
    } else if exact.is_some() && !diagnostic {
        return None;
    } else if let Some((site, role, e)) = nodes.iter().find_map(|e| {
        let (s, r) = hit(a, e, at, tree.roles.get(&e.span).copied())?;
        Some((s, r, *e))
    }) {
        (site, role, Some(e))
    } else if let Some(s) = a
        .index
        .symbols
        .iter()
        .find(|s| s.span.file == file && hits(s.span, at))
    {
        (s.span, "declaration", None)
    } else if let Some(u) = a
        .index
        .uses
        .iter()
        .find(|u| u.span.file == file && hits(u.span, at))
    {
        (u.span, "reference", None)
    } else if let Some((site, rhs)) = tree.assignments.iter().find_map(|(gap, rhs)| {
        if !hits(*gap, at) {
            return None;
        }
        let site = token(a, *gap)?;
        hits(site, at).then_some((site, *rhs))
    }) {
        (site, "assignment_operator", Some(rhs))
    } else if let Some((arg, mode)) = tree.calls.values().flat_map(|c| c.args).find_map(|arg| {
        let range = Span::at(file, arg.span.start, arg.expr.span.start);
        let mode = token(a, range)?;
        hits(mode, at).then_some((arg, mode))
    }) {
        (mode, "argument_mode", Some(&arg.expr))
    } else if diagnostic {
        (exact?, "diagnostic", None)
    } else {
        return None;
    };

    let mut name = expr
        .and_then(syntax::callee)
        .or_else(|| expr.is_none().then_some(site));
    if let Some(e) = expr {
        if let Some(key) = name
            && let Some(call) = tree.calls.get(&key)
        {
            role = if matches!(e.kind, ExprKind::Member(..) | ExprKind::OptionalMember(..)) {
                "member"
            } else {
                "callee"
            };
            expr = nodes.iter().find(|n| n.span == call.span).copied();
        } else if !matches!(role, "assignment_operator" | "argument_mode" | "operator") {
            role = tree.roles.get(&e.span).copied().unwrap_or(role);
        }
        if let ExprKind::Call(target, _) = &e.kind {
            name = syntax::callee(target);
        }
    }
    for e in &nodes {
        if let ExprKind::Lambda(l) = &e.kind
            && l.captures.iter().any(|c| c.name.span == site)
        {
            role = "capture";
        }
    }
    let focus = expr.map_or(site, |e| e.span);
    let parent = nodes
        .iter()
        .find(|e| e.span != focus && contains(e.span, focus))
        .map(|e| e.span);
    let call = tree
        .calls
        .iter()
        .filter(|(_, c)| contains(c.span, focus))
        .min_by_key(|(_, c)| c.span.end - c.span.start)
        .map(|(&span, c)| (span, c));
    Some(Selection {
        site,
        role,
        expr,
        name,
        parent,
        call,
    })
}

impl Selection<'_> {
    pub fn value(&self) -> Span {
        self.expr.map_or(self.site, |e| e.span)
    }
    pub fn selected(&self, a: &Analysis) -> Value {
        let mut item = a.snapshot.location(self.site);
        item["role"] = json!(self.role);
        if self.value() != self.site {
            item["expression"] = a.snapshot.location(self.value());
        }
        if let Some(s) = self.parent {
            item["parent"] = a.snapshot.location(s);
        }
        if self.role == "declaration" {
            let uses=a.index.uses.iter().filter(|u|u.span==self.site && u.state=="resolved")
                .filter_map(|u|Some(json!({"role":u.role,"definition":a.snapshot.location(a.index.symbols[u.definition?].span)})))
                .collect::<Vec<_>>();
            if !uses.is_empty() {
                item["alternatives"] = Value::Array(uses);
            }
        }
        item
    }
}
