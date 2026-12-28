use super::*;

impl Tree<'_> {
    pub(super) fn block(&mut self, role: &str, span: Span, body: &Block) -> Result<()> {
        self.node(role, "Block", span, body.len(), Plain)?;
        self.statements(body)
    }

    pub(super) fn statements(&mut self, body: &Block) -> Result<()> {
        for stmt in body {
            self.statement("stmt", stmt)?;
        }
        Ok(())
    }

    fn statement(&mut self, role: &str, stmt: &Stmt) -> Result<()> {
        use StmtKind::*;
        let span = stmt.span;
        match &stmt.kind {
            Error => self.error(role, "ErrorStmt", span),
            Break => self.node(role, "Break", span, 0, Plain),
            Continue => self.node(role, "Continue", span, 0, Plain),
            Block(body) => self.block(role, span, body),
            Foreach {
                binding,
                source,
                body,
            } => {
                self.node(role, "Foreach", span, 3, Plain)?;
                self.name("binding", binding)?;
                self.expr("source", source)?;
                self.block(
                    "body",
                    self.block_span(source.span.end, span.end, body),
                    body,
                )
            }
            While { condition, body } => {
                self.node(role, "While", span, 2, Plain)?;
                self.expr("condition", condition)?;
                self.block(
                    "body",
                    self.block_span(condition.span.end, span.end, body),
                    body,
                )
            }
            If {
                binding,
                condition,
                then_block,
                else_block,
            } => {
                let then = self.block_span(condition.span.end, span.end, then_block);
                // The seed uses an empty Vec both for "else {}" and absent else.
                // It also wraps "else if" in a one-element Vec.
                let otherwise = self
                    .tokens(then.end, span.end)
                    .next()
                    .filter(|t| t.text == "else");
                self.node(
                    role,
                    "If",
                    span,
                    2 + binding.is_some() as usize + otherwise.is_some() as usize,
                    Plain,
                )?;
                if let Some(name) = binding {
                    self.name("binding", name)?;
                }
                self.expr("condition", condition)?;
                self.block("then", then, then_block)?;
                if let Some(keyword) = otherwise {
                    let after = keyword.span.end;
                    if let [nested] = else_block.as_slice()
                        && self
                            .tokens(after, span.end)
                            .next()
                            .is_some_and(|t| t.text == "if")
                    {
                        self.statement("else", nested)?;
                    } else {
                        self.block(
                            "else",
                            self.block_span(after, span.end, else_block),
                            else_block,
                        )?;
                    }
                }
                Ok(())
            }
            Destructure { ty, fields, value } => {
                self.node(role, "Destructure", span, fields.len() + 2, Plain)?;
                self.ty("type", ty)?;
                for (name, binding) in fields {
                    let field = Span::new(name.span.start, binding.span.end);
                    self.node("field", "FieldBind", field, 2, Plain)?;
                    self.name("name", name)?;
                    self.name("binding", binding)?;
                }
                self.expr("value", value)
            }
            Bind {
                mutable,
                name,
                annotation,
                init,
            } => {
                self.node(
                    role,
                    "Bind",
                    span,
                    2 + usize::from(annotation.is_some()),
                    Op(if *mutable { "var" } else { "let" }),
                )?;
                self.name("name", name)?;
                if let Some(ty) = annotation {
                    self.ty("annotation", ty)?;
                }
                self.expr("value", init)
            }
            Assign { target, op, value } => {
                let text = match op {
                    AssignOp::Set => "=",
                    AssignOp::Add => "+=",
                    AssignOp::Sub => "-=",
                };
                self.node(role, "Assign", span, 2, Op(text))?;
                self.expr("target", target)?;
                self.expr("value", value)
            }
            Return(None) => self.node(role, "Return", span, 0, Plain),
            Return(Some(value)) | Expr(value) | Yield(value) | Throw(value) => {
                let kind = match stmt.kind {
                    Return(_) => "Return",
                    Expr(_) => "ExprStmt",
                    Yield(_) => "Yield",
                    _ => "Throw",
                };
                self.node(role, kind, span, 1, Plain)?;
                self.expr("value", value)
            }
            Match(subject, arms) => {
                let arms = self.recovered_items(subject.span.end, span.end, arms, |a| a.span);
                self.node(role, "MatchStmt", span, 1 + arms.len(), Plain)?;
                self.expr("subject", subject)?;
                for arm in arms {
                    let arm = match arm {
                        Ok(arm) => arm,
                        Err(bad) => {
                            self.error("arm", "ErrorStmt", bad)?;
                            continue;
                        }
                    };
                    self.arm(arm)?;
                    let after = arm.binding.as_ref().unwrap_or(&arm.pattern).span.end;
                    self.block(
                        "body",
                        self.block_span(after, arm.span.end, &arm.body),
                        &arm.body,
                    )?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn arm<T>(&mut self, arm: &Arm<T>) -> Result<()> {
        self.node(
            "arm",
            "Arm",
            arm.span,
            2 + arm.binding.is_some() as usize,
            Plain,
        )?;
        self.node(
            "pattern",
            "Pattern",
            arm.pattern.span,
            arm.type_args.len(),
            Text(&arm.pattern.text),
        )?;
        self.type_args(&arm.type_args)?;
        if let Some(binding) = &arm.binding {
            self.name("binding", binding)?;
        }
        Ok(())
    }
}
