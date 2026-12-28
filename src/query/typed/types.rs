use super::*;
use crate::type_pool::{Conversion, Definition, Status, TypeKey};

fn status(s: Status) -> &'static str {
    match s {
        Status::Known => "known",
        Status::Error => "error",
        Status::Blocked => "blocked",
        Status::Unchecked => "unchecked",
    }
}

pub(super) fn known(ty: Option<&Ty>) -> Option<&Ty> {
    ty.filter(|t| **t != Ty::Error)
}

impl View<'_> {
    fn declared_type(&self, def: Span) -> Option<Ty> {
        if let Some(f) = self.function(def) {
            return Some(Ty::Function(Box::new(FnType {
                mode: FnMode::Plain,
                params: f.params.iter().map(|p| (p.mode, p.ty.ty.clone())).collect(),
                ret: f.ret.ty.clone(),
                throws: f.throws.as_ref().map(|e| e.ty.clone()),
            })));
        }
        if let Some(ty) = self.facts.locals.get(&def) {
            return Some(ty.clone());
        }
        if let Some(field) = self
            .program
            .types
            .iter()
            .flat_map(|t| &t.fields)
            .find(|f| f.name.span == def)
        {
            return Some(field.ty.ty.clone());
        }
        let s = &self.a.index.symbols[self.a.index.symbol_at(def)?];
        match s.kind.as_str() {
            "type_parameter" => Some(Ty::Param(s.name.clone())),
            "type" | "enum" => Some(Ty::Named(s.qualified.clone())),
            _ => None,
        }
    }

    pub(super) fn initializer(&self, key: Span, evidence: &mut Vec<Value>) {
        let Some(def) = self.definition(key) else {
            return;
        };
        if let Some((init, annotation, _)) = self.tree.locals.get(&def) {
            if let Some(ty) = known(self.facts.types.get(&init.span)) {
                let mut row = self.loc(init.span);
                row["rule"] = json!("initializer");
                row["type"] = json!(ty.to_string());
                row["definition"] = self.loc(def);
                if !evidence.contains(&row) {
                    evidence.push(row);
                }
            }
            if let Some(r) = annotation
                && let Some(t) = known(self.facts.locals.get(&def))
            {
                evidence.push(
                    json!({"rule":"local_annotation","site":self.loc(r.span),"type":t.to_string()}),
                );
            }
        } else if let Some(t) = known(self.facts.locals.get(&def)) {
            evidence.push(json!({"rule":"binding_type","site":self.loc(def),"type":t.to_string()}));
        }
    }

    pub(super) fn types(&self, out: &mut Value, evidence: &mut Vec<Value>, why: bool) {
        let s = self.selected;
        let value = s.value();
        let pool = &self.a.types;
        let operand = pool
            .bodies(self.target)
            .filter(|(_, body)| contains(body.span, value))
            .find_map(|(_, body)| {
                body.operands()
                    .find(|(_, op)| op.site == value)
                    .map(|(id, op)| (body, id, op))
            });
        if let Some((_, id, _)) = operand
            && let Some(state) = self.a.operand_status(self.target, id)
        {
            out["status"] = json!(status(state));
        }
        let def = s.name.and_then(|n| self.definition(n));
        if let Some(def) = def {
            out["definition"] = self.loc(def);
        } else if let Some(b) = s.name.and_then(|n| self.builtin(n)) {
            out["definition"] = json!({"builtin":b});
        }
        let fallback = if s.expr.is_none() {
            def.and_then(|d| self.declared_type(d))
        } else {
            None
        };
        let raw = self.facts.types.get(&value).or(fallback.as_ref());
        let expected = self
            .facts
            .expected
            .get(&value)
            .filter(|_| operand.is_none_or(|(_, _, op)| op.expected.is_some()));
        let infer = self.problem.is_some_and(|d| {
            d.code == "E1002"
                && (d.primary == value || d.related_site("first_inference") == Some(value))
        });
        let direct = self
            .problem
            .is_some_and(|d| d.primary == s.site || d.primary == value);
        let expected = if infer { None } else { known(expected) };
        if let Some(t) = expected {
            out["expected"] = json!({"status":"known","type":t.to_string()});
        } else if infer {
            out["expected"] = json!({"status":"blocked","reason":"inference_failed"});
        }
        let Some(actual) =
            known(raw).filter(|_| operand.is_none_or(|(_, _, op)| op.actual.is_some()))
        else {
            out["actual"] = if direct {
                json!({"status":"error","reason":"invalid_expression"})
            } else if raw.is_some() || self.problem.is_some() {
                json!({"status":"blocked","reason":"dependency_failed"})
            } else {
                json!({"status":"unchecked","reason":"no_type_fact"})
            };
            out["conversion"] = json!({"status":"blocked","reason":"unknown_operand"});
            return;
        };
        let contextual = s.expr.is_some_and(|e| match &e.kind {
            ExprKind::Name(n) => n.text == "None",
            ExprKind::List(items) => items.is_empty(),
            ExprKind::Lambda(_) => true,
            _ => false,
        });
        out["actual"] = json!({"status":"known","type":actual.to_string()});
        if let Some((_, _, op)) = operand
            && let Some(key) = op.actual.and_then(|id| pool.resolve(id))
        {
            match key {
                TypeKey::Parameter { declaration, .. } => {
                    out["actual"]["definition"] = self.loc(*declaration)
                }
                TypeKey::Applied(Definition::Record(site) | Definition::Enum(site), _) => {
                    out["actual"]["definition"] = self.loc(*site)
                }
                _ => (),
            }
        }
        if contextual {
            out["actual"]["origin"] = json!("context");
        }
        if let Some((body, _, _)) = operand {
            self.specializations(body.declaration, actual, expected, out);
        }
        if why {
            if let Some(name) = s.name
                && s.expr.is_none_or(|e| !matches!(e.kind, ExprKind::Call(..)))
            {
                self.initializer(name, evidence);
            }
            if let Some(e) = s.expr {
                self.origin(e, actual, evidence);
            }
        }
        if infer {
            out["conversion"] = json!({"status":"blocked","reason":"inference_failed"});
            return;
        }
        let Some(t) = expected else {
            return;
        };
        let exact = s.call.is_some_and(|(_, c)| {
            c.args
                .iter()
                .any(|arg| arg.expr.span == value && arg.mode != Mode::Read)
        }) || self
            .errors
            .iter()
            .any(|d| d.primary == value && d.code == "E0104" && d.expected_type.is_some());
        let recorded = operand.and_then(|(body, id, _)| body.conversion(id));
        let kind = if actual == t {
            Some(if contextual { "contextual" } else { "identity" })
        } else if exact {
            None
        } else {
            recorded.map(|kind| match kind {
                Conversion::NumericWidening => "numeric_widening",
                Conversion::NullableHandle => "nullable_shared",
                Conversion::BorrowFunction => "borrow",
            })
        };
        if out["call"]["valid"] == false && s.call.is_some_and(|(_, c)| c.span == value) {
            out["conversion"] = json!({"status":"blocked","reason":"invalid_call"});
        } else if let Some(kind) = kind {
            out["conversion"] = json!({"status":"known","kind":kind,"to":t.to_string()});
            if !contextual {
                out["conversion"]["from"] = json!(actual.to_string());
            }
            if out["status"] == "known" {
                out["converted"] = json!({"status":"known","type":t.to_string()});
            }
        } else {
            out["conversion"] = json!({"status":"error","reason":"no_implicit_conversion"});
        }
    }

    fn origin(&self, e: &Expr, ty: &Ty, evidence: &mut Vec<Value>) {
        use ExprKind::*;
        let rule = match &e.kind {
            Name(n) if n.text == "None" => "contextual_none",
            List(v) if v.is_empty() => "contextual_list",
            Lambda(_) => "target_signature",
            Char(_) | Bool(_) | Int(_) | Byte(_) | String(_) | Null => "literal",
            Binary(..) | Unary(..) => "operator_result",
            Match(..) | Block(_) => "join",
            List(_) | Collection(..) => "collection",
            _ => "",
        };
        if !rule.is_empty() {
            evidence.push(json!({"rule":rule,"site":self.loc(e.span),"type":ty.to_string()}));
        }
        if let Some(parent) = self
            .selected
            .parent
            .and_then(|span| self.tree.expressions.iter().find(|p| p.span == span))
            && let Binary(_, l, r) = &parent.kind
        {
            let other = if l.span == e.span { r } else { l };
            if let Some(t) = known(self.facts.types.get(&other.span)) {
                evidence.push(json!({"rule":"other_operand","site":self.loc(other.span),"type":t.to_string()}));
            }
        }
        if let Some((_, Some(annotation), _)) = self
            .tree
            .locals
            .values()
            .find(|(init, _, _)| init.span == e.span)
        {
            evidence.push(json!({"rule":"local_annotation","site":self.loc(annotation.span)}));
        }
        if self.tree.roles.get(&e.span) == Some(&"return") {
            let body = self
                .program
                .functions
                .iter()
                .chain(self.program.types.iter().flat_map(|t| &t.methods))
                .chain(self.facts.lambdas.values())
                .filter(|f| contains(f.span, e.span))
                .min_by_key(|f| f.span.end - f.span.start);
            if let Some(f) = body {
                evidence.push(json!({"rule":"return_type","site":self.loc(f.ret.span),"type":f.ret.ty.to_string()}));
            }
        }
        if matches!(e.kind, Match(..) | Block(_) | List(_)) {
            let role = match e.kind {
                Match(..) => "branch",
                Block(_) => "yield",
                _ => "element",
            };
            for (&span, &r) in &self.tree.roles {
                if r == role
                    && contains(e.span, span)
                    && let Some(t) = known(self.facts.types.get(&span))
                {
                    evidence.push(json!({"rule":role,"site":self.loc(span),"type":t.to_string()}));
                }
            }
        }
    }
}
