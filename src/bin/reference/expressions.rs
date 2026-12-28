use super::*;
use lite::parser::lexer::TokenKind;

impl Tree<'_> {
    pub(super) fn expr(&mut self, role: &str, expr: &Expr) -> Result<()> {
        use ExprKind::*;
        let span = expr.span;
        match &expr.kind {
            Error => self.error(role, "ErrorExpr", span),
            Lambda(lambda) => {
                self.node(
                    role,
                    "Lambda",
                    span,
                    1 + lambda.captures.len() + lambda.params.len(),
                    Plain,
                )?;
                for (role, kind, bindings) in [
                    ("capture", "Capture", &lambda.captures),
                    ("param", "LambdaParam", &lambda.params),
                ] {
                    for binding in bindings {
                        self.node(role, kind, binding.span, 1, Passing(binding.mode))?;
                        self.name("name", &binding.name)?;
                    }
                }
                match &lambda.body {
                    LambdaBody::Expr(value) => self.expr("body", value),
                    LambdaBody::Block(body, span) => self.block("body", *span, body),
                }
            }
            Name(n) => self.node(role, "Name", span, 0, Text(&n.text)),
            Int(_) => {
                // Grouping belongs to the node range, but not to decimal text.
                let raw = self
                    .tokens(span.start, span.end)
                    .find(|t| t.kind == TokenKind::Digits)
                    .map_or("", |t| t.text);
                self.node(role, "Integer", span, 0, Text(raw))
            }
            Byte(b) => self.node(role, "Byte", span, 0, Scalar(u32::from(*b))),
            Char(c) => self.node(role, "Char", span, 0, Scalar(u32::from(*c))),
            Bool(b) => self.node(role, "Boolean", span, 0, Boolean(*b)),
            String(s) => self.node(role, "String", span, 0, Decoded(s)),
            Null => self.node(role, "Null", span, 0, Plain),
            Collection(name, types, items) => {
                self.node(
                    role,
                    "Collection",
                    span,
                    types.len() + items.len(),
                    Text(&name.text),
                )?;
                for ty in types {
                    self.ty("type_arg", ty)?;
                }
                for item in items {
                    self.expr("item", item)?;
                }
                Ok(())
            }
            Spread(value) => {
                self.node(role, "Spread", span, 1, Plain)?;
                self.expr("value", value)
            }
            Pair(key, value) => {
                self.node(role, "Pair", span, 2, Plain)?;
                self.expr("key", key)?;
                self.expr("value", value)
            }
            Interpolate(parts) | List(parts) => {
                let (kind, child) = if matches!(expr.kind, List(_)) {
                    ("List", "item")
                } else {
                    ("Interpolate", "part")
                };
                self.node(role, kind, span, parts.len(), Plain)?;
                for part in parts {
                    self.expr(child, part)?;
                }
                Ok(())
            }
            Move(operand) | Unary(_, operand) => {
                let op = match expr.kind {
                    Unary(UnOp::Neg, _) => "-",
                    Unary(UnOp::Not, _) => "!",
                    _ => "move",
                };
                self.node(role, "Unary", span, 1, Op(op))?;
                self.expr("operand", operand)
            }
            Binary(op, left, right) => {
                self.node(role, "Binary", span, 2, Op(operator(*op)))?;
                self.expr("left", left)?;
                self.expr("right", right)
            }
            Call(target, args) => {
                self.node(role, "Call", span, args.len() + 1, Plain)?;
                self.expr("target", target)?;
                self.arguments(args)
            }
            Member(..) | OptionalMember(..) => self.member(role, span, expr, &[]),
            Generic(target, types) => match &target.kind {
                Name(name) => {
                    self.node(role, "Name", span, types.len(), Text(&name.text))?;
                    self.type_args(types)
                }
                _ => self.member(role, span, target, types),
            },
            Try(target, mapping) => {
                self.node(
                    role,
                    "Propagate",
                    span,
                    1 + mapping.is_some() as usize,
                    Plain,
                )?;
                self.expr("target", target)?;
                if let Some(path) = mapping {
                    self.name("mapping", path)?;
                }
                Ok(())
            }
            Shared(name, args) | SharedGeneric(name, _, args) => {
                let types = match &expr.kind {
                    SharedGeneric(_, types, _) => types.as_slice(),
                    _ => &[],
                };
                self.node(role, "Shared", span, args.len() + 1, Plain)?;
                self.applied("type", "Type", name, types, span.end)?;
                self.arguments(args)
            }
            With(target, fields) => {
                self.node(role, "With", span, fields.len() + 1, Plain)?;
                self.expr("target", target)?;
                for (name, value) in fields {
                    let update = Span::new(name.span.start, value.span.end);
                    self.node("field", "FieldUpdate", update, 2, Plain)?;
                    self.name("name", name)?;
                    self.expr("value", value)?;
                }
                Ok(())
            }
            Index(target, index) => {
                self.node(role, "Index", span, 2, Plain)?;
                self.expr("target", target)?;
                self.expr("index", index)
            }
            Slice(target, start, end) => {
                self.node(
                    role,
                    "Slice",
                    span,
                    1 + start.is_some() as usize + end.is_some() as usize,
                    Plain,
                )?;
                self.expr("target", target)?;
                if let Some(start) = start {
                    self.expr("start", start)?;
                }
                if let Some(end) = end {
                    self.expr("end", end)?;
                }
                Ok(())
            }
            FromEnd(value) => {
                self.node(role, "FromEnd", span, 1, Plain)?;
                self.expr("value", value)
            }
            Block(body) => {
                self.node(role, "BlockExpr", span, body.len(), Plain)?;
                self.statements(body)
            }
            Match(subject, arms) => {
                let arms = self.recovered_items(subject.span.end, span.end, arms, |a| a.span);
                self.node(role, "MatchExpr", span, arms.len() + 1, Plain)?;
                self.expr("subject", subject)?;
                for arm in arms {
                    match arm {
                        Ok(arm) => {
                            self.arm(arm)?;
                            self.expr("body", &arm.body)?;
                        }
                        Err(span) => self.error("arm", "ErrorExpr", span)?,
                    }
                }
                Ok(())
            }
        }
    }

    fn member(&mut self, role: &str, span: Span, expr: &Expr, types: &[TypeRef]) -> Result<()> {
        let (kind, target, name) = match &expr.kind {
            ExprKind::Member(t, n) => ("Member", t, n),
            ExprKind::OptionalMember(t, n) => ("OptionalMember", t, n),
            _ => unreachable!("generic application requires a name or member"),
        };
        self.node(role, kind, span, 2, Plain)?;
        self.expr("target", target)?;
        self.applied("name", "Name", name, types, span.end)
    }

    fn applied(
        &mut self,
        role: &str,
        kind: &str,
        name: &Name,
        types: &[TypeRef],
        end: usize,
    ) -> Result<()> {
        let mut span = name.span;
        if let Some(last) = types.last() {
            span.end = self.closed(last.span.end, end, ">");
        }
        self.node(role, kind, span, types.len(), Text(&name.text))?;
        self.type_args(types)
    }

    fn arguments(&mut self, args: &[Arg]) -> Result<()> {
        for arg in args {
            self.node("arg", "Argument", arg.span, 1, Passing(arg.mode))?;
            self.expr("value", &arg.expr)?;
        }
        Ok(())
    }
}

fn operator(op: BinOp) -> &'static str {
    use BinOp::*;
    match op {
        Coalesce => "??",
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Rem => "%",
        Lt => "<",
        Le => "<=",
        Gt => ">",
        Ge => ">=",
        Eq => "==",
        Ne => "!=",
        And => "&&",
        Or => "||",
    }
}
