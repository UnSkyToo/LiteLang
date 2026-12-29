//! Common coverage and value joins for both forms of match and for yield.
use super::*;
#[cfg(test)]
mod tests;

pub(super) struct YieldTarget {
    done: BlockId,
    expected: Option<Ty>,
    locals: usize,
    loans: usize,
    values: Vec<(BlockId, Span, Operand)>,
}

// Only context-dependent literals can wait until the join. In particular,
// neither a call nor a branch body is replayed, even for nested block results.
enum Operand {
    Known(Value),
    Literal(Box<Expr>),
    Group {
        live: Vec<(Span, Operand)>,
        dead: Vec<(Span, Operand)>,
    },
}

fn untyped_literal(expr: &Expr) -> bool {
    use ExprKind::*;
    match &expr.kind {
        Name(n) => n.text == "None",
        List(items) => items.iter().all(untyped_literal),
        Collection(_, refs, items) => refs.is_empty() && items.iter().all(untyped_literal),
        Spread(value) => untyped_literal(value),
        Pair(key, value) => untyped_literal(key) && untyped_literal(value),
        Call(callee, args) if matches!(&callee.kind, Name(n) if n.text == "Some") => {
            matches!(args.as_slice(), [arg] if arg.mode == Mode::Read && untyped_literal(&arg.expr))
        }
        _ => false,
    }
}

struct Case {
    path: String,
    payload: Option<Ty>,
    declaration: Span,
}

impl<'a> Checker<'a, '_> {
    pub(super) fn joined_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Value {
        let operand = self.result_group(expr, expected);
        self.complete_result(expr.span, operand, expected)
    }

    fn result_group(&mut self, expr: &Expr, expected: Option<&Ty>) -> Operand {
        match &expr.kind {
            ExprKind::Block(block) => self.block_expr(expr.span, block, expected),
            ExprKind::Match(subject, arms) => {
                let values = self.match_arms(expr.span, subject, arms, |c, e| {
                    Some((e.span, c.result_operand(e, expected)))
                });
                self.merge_results(values, vec![])
            }
            _ => unreachable!(),
        }
    }

    fn block_expr(&mut self, span: Span, block: &Block, expected: Option<&Ty>) -> Operand {
        let entry = self.flow.block();
        let done = self.flow.block();
        self.flow.jump(entry);
        self.flow.enter(entry);
        self.yields.push(YieldTarget {
            done,
            expected: expected.cloned(),
            locals: self.locals.len(),
            loans: self.loans.len(),
            values: vec![],
        });
        self.block(block, None);
        let target = self.yields.pop().unwrap();
        let reachable = self.flow.reachable_from(entry);
        let falls_through = reachable.contains(&self.flow.current());
        if falls_through || !reachable.contains(&done) {
            let message = if falls_through {
                "存在未提供 yield 值就到达块末尾的路径"
            } else {
                "块表达式至少需要一个可达的 yield"
            };
            // Parentheses widen the expression span. Only scan the gap
            // after the final statement, where a comment can also contain }.
            let mut end = Span::at(span.file, span.end.saturating_sub(1), span.end);
            if let Some(file) = self.symbols.sources.and_then(|s| s.files.get(span.file))
                && file.text.as_bytes().get(end.start) != Some(&b'}')
            {
                let start = block.last().map_or(span.start, |stmt| stmt.span.end);
                let tail = Span { start, ..span };
                if let Some(brace) = crate::project::tokens::Tokens::new(&file.text, tail, &[])
                    .find(|token| token.text == "}")
                {
                    end = brace.span;
                }
            }
            self.errors
                .push(Diagnostic::new("E0704", end, message).related(span, "block_expression"));
        }
        self.flow.enter(done);
        // A dead yield cannot satisfy the block's exit requirement or change
        // its inferred type. Its operand must still fit the result slot, just
        // as a return inside an unreachable if must fit the function type.
        let (mut live, mut dead) = (vec![], vec![]);
        for (id, at, v) in target.values {
            if reachable.contains(&id) {
                live.push((at, v));
            } else {
                dead.push((at, v));
            }
        }
        self.merge_results(live, dead)
    }

    fn merge_results(&mut self, live: Vec<(Span, Operand)>, dead: Vec<(Span, Operand)>) -> Operand {
        // If all live paths need a target, a surrounding join can supply it.
        // A dead operand still gets checked but cannot provide evidence.
        if !live.is_empty() && live.iter().all(|(_, v)| !matches!(v, Operand::Known(_))) {
            return Operand::Group { live, dead };
        }
        Operand::Known(self.complete_result_group(live, dead, None))
    }

    fn complete_result_group(
        &mut self,
        live: Vec<(Span, Operand)>,
        dead: Vec<(Span, Operand)>,
        expected: Option<&Ty>,
    ) -> Value {
        // Deferred forms have an outer constructor (Option, List, Set or
        // Dictionary). Unlike numeric operands these require an exact match.
        let hint = live
            .iter()
            .find_map(|(_, operand)| match operand {
                Operand::Known(v) if !matches!(v.ty, Ty::Error | Ty::Void | Ty::Null) => {
                    Some(&v.ty)
                }
                _ => None,
            })
            .or(expected)
            .cloned();
        let known: Vec<_> = live
            .into_iter()
            .map(|(at, operand)| (at, self.complete_result(at, operand, hint.as_ref())))
            .collect();
        let first = known
            .iter()
            .find_map(|(at, v)| (v.ty != Ty::Error).then_some(*at));
        let result = self.join_values(known);
        for (at, operand) in dead {
            let v = self.complete_result(at, operand, Some(&result.ty));
            if let Some(first) = first
                && result.ty != Ty::Error
            {
                self.facts.expected.insert(at, result.ty.clone());
                if v.ty != Ty::Error
                    && v.ty != result.ty
                    && !(v.ty == Ty::Byte && result.ty == Ty::Int)
                {
                    self.errors.push(
                        mismatch("E0703", at, &result.ty, &v.ty).related(first, "previous_result"),
                    );
                }
            }
        }
        result
    }

    pub(super) fn yield_value(&mut self, span: Span, expr: &Expr) {
        let expected = self.yields.last().and_then(|y| y.expected.clone());
        let Some(target) = self.yields.last() else {
            self.expr(expr);
            self.error("E0704", span, "yield 只能退出最近的块表达式");
            return;
        };
        let (locals, loans) = (target.locals, target.loans);
        let mut value = self.result_operand(expr, expected.as_ref());
        if let Operand::Known(v) = &value
            && v.origin.is_some_and(|o| o.required > locals)
        {
            self.view_escape(span, v);
            value = Operand::Known(Value::new(Ty::Error));
        }
        self.cleanup_exit(span, "yield", locals, loans);
        let target = self.yields.last_mut().unwrap();
        target.values.push((self.flow.current(), expr.span, value));
        self.flow.jump(target.done);
        self.flow.returned();
    }

    fn result_operand(&mut self, expr: &Expr, expected: Option<&Ty>) -> Operand {
        if expected.is_none() {
            if untyped_literal(expr) {
                return Operand::Literal(Box::new(expr.clone()));
            }
            if matches!(expr.kind, ExprKind::Block(_) | ExprKind::Match(..)) {
                let result = self.result_group(expr, None);
                if let Operand::Known(v) = &result {
                    self.facts.types.insert(expr.span, v.ty.clone());
                }
                return result;
            }
        }
        let mut v = self.expr_expected(expr, expected);
        if self.reject_escape(expr, &v.ty) {
            return Operand::Known(Value::new(Ty::Error));
        }
        if self.symbols.unique(&v.ty) {
            self.check_builder_source(expr);
        }
        if let Some(ty @ Ty::Shared(target, true)) = expected
            && (v.ty == Ty::Null || matches!(&v.ty, Ty::Shared(actual, false) if target == actual))
        {
            v.ty = ty.clone();
            v.shared_path = true;
        }
        Operand::Known(v)
    }

    pub(super) fn match_statement(&mut self, span: Span, subject: &Expr, arms: &[Arm<Block>]) {
        self.match_arms(span, subject, arms, |c, b| {
            c.statements(b);
            None
        });
    }

    fn complete_result(&mut self, at: Span, operand: Operand, expected: Option<&Ty>) -> Value {
        match operand {
            Operand::Known(v) => v,
            Operand::Literal(expr) => self.expr_expected(&expr, expected),
            Operand::Group { live, dead } => {
                let v = self.complete_result_group(live, dead, expected);
                self.facts.types.insert(at, v.ty.clone());
                if let Some(ty) = expected
                    && *ty != Ty::Error
                {
                    self.facts.expected.insert(at, ty.clone());
                }
                v
            }
        }
    }

    fn match_arms<T>(
        &mut self,
        span: Span,
        subject: &Expr,
        arms: &[Arm<T>],
        body: impl Fn(&mut Self, &T) -> Option<(Span, Operand)>,
    ) -> Vec<(Span, Operand)> {
        let (value, error) = self.handled_operand(subject);
        if value.ty == Ty::Error {
            return vec![];
        }
        let (owner, mut args): (&str, &[Ty]) = match &value.ty {
            Ty::Option(t) => ("Option", std::slice::from_ref(t.as_ref())),
            ty => generic::parts(ty).unwrap_or(("", &[])),
        };
        let en = self.symbols.enums.get(owner).copied();
        // Matching the success type directly does not handle an error exit.
        let success_patterns = error.is_some()
            && (en.is_some() || owner == "Option")
            && arms.iter().any(|a| {
                a.pattern
                    .text
                    .rsplit_once('.')
                    .is_some_and(|(n, _)| n == owner)
            });
        if success_patterns {
            self.check_unhandled(subject.span);
        }
        let cases = if let Some(error) = error
            && !success_patterns
        {
            args = &[];
            let declaration = self.call_sites[&subject.span];
            vec![
                Case {
                    path: "Ok".into(),
                    payload: (value.ty != Ty::Void).then(|| value.ty.clone()),
                    declaration,
                },
                Case {
                    path: "Err".into(),
                    payload: Some(error),
                    declaration,
                },
            ]
        } else if let Ty::Option(t) = &value.ty {
            // The implicit standard enum has no file in the caller's project.
            vec![
                Case {
                    path: "Option.Some".into(),
                    payload: Some((**t).clone()),
                    declaration: subject.span,
                },
                Case {
                    path: "Option.None".into(),
                    payload: None,
                    declaration: subject.span,
                },
            ]
        } else if let Some(en) = en {
            en.variants
                .iter()
                .map(|v| Case {
                    path: format!("{}.{}", en.name.text, v.name.text),
                    payload: v
                        .payload
                        .as_ref()
                        .map(|r| r.ty.substitute(&en.type_params, args)),
                    declaration: v.name.span,
                })
                .collect()
        } else {
            self.error(
                "E0702",
                subject.span,
                format!("match 需要枚举或可失败调用，实际为 {}", value.ty),
            );
            return vec![];
        };
        let by_path: HashMap<_, _> = cases.iter().map(|v| (v.path.as_str(), v)).collect();
        let mut seen = HashMap::new();
        let mut results = vec![];
        let done = self.flow.block();
        let dispatch = self.flow.current();
        for arm in arms {
            let pattern = &arm.pattern;
            let Some(case) = by_path.get(pattern.text.as_str()) else {
                self.errors.push(
                    Diagnostic::new(
                        "E0702",
                        pattern.span,
                        format!(
                            "无效模式 {}，必须显式列出分支，不能兜底",
                            display_name(&pattern.text)
                        ),
                    )
                    .related(subject.span, "match_subject"),
                );
                continue;
            };
            if let Some(types) = self.type_arguments(pattern.span, args.len(), &arm.type_args)
                && types != args
            {
                self.errors.push(
                    mismatch("E0702", pattern.span, &value.ty, &Ty::applied(owner, types))
                        .related(subject.span, "match_subject"),
                );
            }
            if let Some(first) = seen.insert(&case.path, pattern.span) {
                self.errors.push(
                    Diagnostic::new(
                        "E0702",
                        pattern.span,
                        format!("重复匹配 {}", display_name(&pattern.text)),
                    )
                    .related(first, "previous_pattern"),
                );
            }
            if case.payload.is_some() != arm.binding.is_some() {
                let message = if case.payload.is_some() {
                    "请绑定载荷或用 (_) 显式忽略"
                } else {
                    "此分支没有载荷，不能绑定"
                };
                self.errors.push(
                    Diagnostic::new("E0702", pattern.span, message)
                        .related(case.declaration, "pattern_declaration"),
                );
            }
            self.flow.enter(dispatch);
            let branch = self.flow.block();
            // A known tag prunes the ownership edge, never the coverage
            // requirement or type checking of the other arm.
            let possible = match value.constant {
                Some(Constant::Present(true)) => case.path != "Option.None",
                Some(Constant::Present(false)) => case.path != "Option.Some",
                _ => true,
            };
            if possible {
                self.flow.jump(branch);
            }
            self.flow.enter(branch);
            let previous = self.scope;
            self.scope = self.locals.len();
            if let Some(name) = &arm.binding
                && name.text != "_"
            {
                self.bind(
                    name,
                    Value::new(case.payload.clone().unwrap_or(Ty::Error)),
                    false,
                );
            }
            if let Some((at, v)) = body(self, &arm.body) {
                if let Operand::Known(value) = &v
                    && value.origin.is_some_and(|o| o.required > self.scope)
                {
                    self.view_escape(at, value);
                } else {
                    results.push((at, v));
                }
            }
            self.cleanup_exit(arm.span, "arm", self.scope, self.loans.len());
            self.locals.truncate(self.scope);
            self.scope = previous;
            self.flow.jump(done);
        }
        let mut missing = Diagnostic::new("E0701", span, "");
        for case in cases.iter().filter(|c| !seen.contains_key(&c.path)) {
            missing
                .missing_variants
                .push(case.path.rsplit('.').next().unwrap().to_owned());
            missing = missing.related(case.declaration, "missing_variant");
        }
        if !missing.missing_variants.is_empty() {
            missing.message = format!("match 缺少分支 {}", missing.missing_variants.join("、"));
            self.errors.push(missing);
        }
        self.flow.enter(done);
        results
    }

    fn join_values(&mut self, values: Vec<(Span, Value)>) -> Value {
        let mut result: Option<(Span, Value)> = None;
        let numeric_target = values.iter().any(|(_, v)| v.ty == Ty::Int);
        for (at, v) in values {
            if numeric_target && v.ty == Ty::Byte {
                self.facts.expected.insert(at, Ty::Int);
            }
            match v.ty {
                Ty::Error => continue,
                Ty::Void => {
                    self.error("E0703", at, "结果不能为 void");
                    continue;
                }
                Ty::Null => {
                    self.error("E0401", at, "不能从 null 推导分支或块的结果类型");
                    continue;
                }
                _ => {}
            }
            let Some((first, joined)) = &mut result else {
                result = Some((at, v));
                continue;
            };
            if matches!(
                (&joined.ty, &v.ty),
                (Ty::Int, Ty::Byte) | (Ty::Byte, Ty::Int)
            ) {
                if joined.ty == Ty::Byte {
                    *first = at;
                }
                joined.ty = Ty::Int;
            } else if joined.ty != v.ty {
                self.facts.expected.insert(at, joined.ty.clone());
                self.errors.push(
                    mismatch("E0703", at, &joined.ty, &v.ty).related(*first, "previous_result"),
                );
                continue;
            }
            if joined.constant != v.constant {
                joined.constant = joined
                    .byte_length()
                    .filter(|n| Some(*n) == v.byte_length())
                    .map(Constant::ByteLength);
            }
            joined.readonly = joined.readonly.or(v.readonly);
            joined.shared_path |= v.shared_path;
            if v.origin.map(|o| o.required) > joined.origin.map(|o| o.required) {
                joined.origin = v.origin;
            }
        }
        result.map_or_else(|| Value::new(Ty::Error), |(_, v)| v)
    }
}
