//! Exit obligations live on the exiting CFG edge, before its source slots
//! leave scope. Never pop the checker's lexical stack while visiting one edge.
use super::*;
use std::collections::HashSet;

impl Symbols<'_> {
    // Classify open parameters conservatively. Check nominal components once
    // per type, bounding malformed recursive layouts during error recovery.
    fn resource(&self, ty: &Ty) -> bool {
        match ty {
            Ty::String
            | Ty::Builder
            | Ty::List(_)
            | Ty::ListBuilder(_)
            | Ty::Shared(..)
            | Ty::Param(_) => return true,
            Ty::Option(_) | Ty::Named(_) | Ty::Generic(..) => {}
            _ => return false,
        }
        let mut work = vec![ty.clone()];
        let mut seen = HashSet::new();
        while let Some(ty) = work.pop() {
            match ty {
                Ty::String
                | Ty::Builder
                | Ty::List(_)
                | Ty::ListBuilder(_)
                | Ty::Shared(..)
                | Ty::Param(_) => return true,
                Ty::Option(inner) => work.push(*inner),
                Ty::Named(_) | Ty::Generic(..) => {
                    if ty.table().is_some() || seen.len() >= 256 {
                        return true;
                    }
                    if !seen.insert(ty.clone()) {
                        continue;
                    }
                    let (name, args) = generic::parts(&ty).unwrap();
                    if let Some(t) = self.types.get(name) {
                        for f in &t.fields {
                            let Some(field) = generic::substitute(&f.ty.ty, &t.type_params, args)
                            else {
                                return true;
                            };
                            work.push(field);
                        }
                    } else if let Some(e) = self.enums.get(name) {
                        for p in e.variants.iter().filter_map(|v| v.payload.as_ref()) {
                            let Some(payload) = generic::substitute(&p.ty, &e.type_params, args)
                            else {
                                return true;
                            };
                            work.push(payload);
                        }
                    } else {
                        work.extend_from_slice(args);
                    }
                }
                _ => {}
            }
        }
        false
    }
}

struct Obligation {
    at: (usize, usize),
    definition: Span,
    slot: Option<Slot>,
    action: &'static str,
}

impl Checker<'_, '_> {
    pub(in crate::sema) fn cleanup_exit(
        &mut self,
        site: Span,
        exit: &'static str,
        first: usize,
        loans: usize,
    ) {
        if matches!(exit, "return" | "throw" | "yield") {
            self.flow.record(Op::Exit(site));
        }
        self.abandon_loans(loans, site);
        let mut items = vec![];
        if matches!(exit, "propagate" | "throw" | "return" | "fallthrough") {
            // A discarded move parameter still owns its incoming value.
            for p in &self.function.params {
                if p.mode == Mode::Move && p.name.text == "_" && self.symbols.resource(&p.ty.ty) {
                    items.push(Obligation {
                        at: (p.name.span.start, 0),
                        definition: p.name.span,
                        slot: None,
                        action: "drop_parameter",
                    });
                }
            }
        }
        for local in &self.locals[first..] {
            if !local.owned {
                continue;
            }
            let ty = &local.value.ty;
            let resource = if matches!(ty, Ty::Named(_) | Ty::Generic(..) | Ty::Option(_)) {
                if let Some(&resource) = self.flow.resource_types.get(ty) {
                    resource
                } else {
                    let resource = self.symbols.resource(ty);
                    self.flow.resource_types.insert(ty.clone(), resource);
                    resource
                }
            } else {
                self.symbols.resource(ty)
            };
            if !resource {
                continue;
            }
            let action = if matches!(local.value.ty, Ty::Shared(..)) {
                "pop_root"
            } else if self
                .function
                .params
                .iter()
                .any(|p| p.name.span == local.name.span)
            {
                "drop_parameter"
            } else {
                "drop"
            };
            items.push(Obligation {
                at: self
                    .flow
                    .field_order
                    .get(&local.name.span)
                    .copied()
                    .unwrap_or((local.name.span.start, 0)),
                definition: local.name.span,
                slot: Some(local.slot),
                action,
            });
        }
        let mut pending = Pending {
            checker: self,
            site,
            exit,
            items,
            elements: vec![],
        };
        if matches!(
            exit,
            "propagate" | "throw" | "return" | "break" | "continue" | "yield"
        ) || (!pending.items.is_empty() && matches!(exit, "scope" | "arm"))
        {
            pending.block(&self.function.body);
        }
        // A local declared inside an argument block can be newer than an
        // already staged argument. Order by acquisition, not owner declaration.
        let mut items = pending.items;
        items.retain(|item| !pending.elements.contains(&item.definition));
        items.sort_by_key(|item| item.at);
        for item in items.into_iter().rev() {
            self.flow.record(Op::Cleanup(
                item.slot,
                Cleanup {
                    site,
                    definition: item.definition,
                    exit,
                    action: item.action,
                },
            ));
        }
    }

    pub(in crate::sema) fn cleanup_temporary(
        &mut self,
        expr: &Expr,
        site: Span,
        exit: &'static str,
    ) {
        if self.temporary(expr) {
            self.flow.record(Op::Cleanup(
                None,
                Cleanup {
                    site,
                    definition: expr.span,
                    exit,
                    action: "drop_temporary",
                },
            ));
        }
    }

    pub(in crate::sema) fn temporary(&self, expr: &Expr) -> bool {
        if matches!(expr.kind, ExprKind::Name(_) | ExprKind::String(_)) {
            return false;
        }
        if let ExprKind::Member(base, field) = &expr.kind
            && self.facts.resolved.contains_key(&field.span)
            && body::root_name(base).is_some_and(|root| self.index(root).is_some())
        {
            return false;
        }
        self.facts
            .types
            .get(&expr.span)
            .is_some_and(|ty| self.symbols.resource(ty))
    }

    pub(in crate::sema) fn cleanup_fields(
        &mut self,
        decl: &TypeDecl,
        args: &[Ty],
        fields: &[(Name, Name)],
        source: &Expr,
    ) {
        let root = match &source.kind {
            ExprKind::Move(value) => body::root_name(value),
            _ => body::root_name(source),
        };
        let definition = root
            .and_then(|n| self.index(n))
            .map_or(source.span, |id| self.locals[id].name.span);
        // The ABI splits an aggregate in declaration order, independent of
        // the order chosen for spelling the pattern.
        for (index, f) in decl.fields.iter().enumerate().rev() {
            let Some((_, target)) = fields.iter().find(|(name, _)| name.text == f.name.text) else {
                continue;
            };
            if target.text != "_" {
                self.flow
                    .field_order
                    .insert(target.span, (source.span.start, index));
                continue;
            }
            let Some(ty) = generic::substitute(&f.ty.ty, &decl.type_params, args) else {
                continue;
            };
            if !self.symbols.resource(&ty) {
                continue;
            }
            let path = root.map_or_else(
                || f.name.text.clone(),
                |n| format!("{}.{}", n.text, f.name.text),
            );
            self.flow.record(Op::Access(Access {
                site: target.span,
                definition,
                path,
                action: "discard",
                related: Some(f.name.span),
            }));
            self.flow.record(Op::Cleanup(
                None,
                Cleanup {
                    site: target.span,
                    definition,
                    exit: "destructure",
                    action: "drop_ignored",
                },
            ));
        }
    }

    pub(in crate::sema) fn reinitialize(&mut self, slot: Slot, target: &Expr, ty: &Ty) {
        // A type-only probe can see outer locals but owns a fresh flow.
        let Some(local) = self.locals.iter().find(|l| l.slot == slot) else {
            return;
        };
        if self.symbols.resource(ty) && !matches!(ty, Ty::Shared(..)) {
            self.flow.record(Op::Cleanup(
                Some(slot),
                Cleanup {
                    site: target.span,
                    definition: local.name.span,
                    exit: "replace",
                    action: "drop",
                },
            ));
        }
        self.flow.record(Op::Access(Access {
            site: target.span,
            definition: local.name.span,
            path: local.name.text.clone(),
            action: "reinitialize",
            related: None,
        }));
        self.flow.record(Op::Write(slot));
    }
}

// Find enclosing evaluations, never recheck an expression or revisit a sibling
// body. At an argument failure the *outer* call's earlier moves are still
// pending. The failed call itself has already assumed ownership of its inputs.
struct Pending<'a, 's, 'out> {
    checker: &'a Checker<'s, 'out>,
    site: Span,
    exit: &'static str,
    items: Vec<Obligation>,
    elements: Vec<Span>,
}

impl Pending<'_, '_, '_> {
    fn contains(&self, span: Span) -> bool {
        span.file == self.site.file && span.start <= self.site.start && self.site.end <= span.end
    }

    fn push(&mut self, at: Span, definition: Span, action: &'static str) {
        if matches!(self.exit, "scope" | "arm") {
            // Ordinary scope exits leave enclosing evaluations alive.
            return;
        }
        self.items.push(Obligation {
            at: (at.start, 0),
            definition,
            slot: None,
            action,
        });
    }

    // if-let and match project a borrowed foreach element without taking a
    // snapshot. An explicit local initialized from that payload owns a copy.
    fn payload(&mut self, subject: &Expr, binding: Option<&Name>) {
        if let Some(binding) = binding
            && let Some(root) = body::root_name(subject)
            && let Some(index) = self.checker.index(root)
            && self
                .elements
                .contains(&self.checker.locals[index].name.span)
        {
            self.elements.push(binding.span);
        }
    }

    fn temp(&mut self, e: &Expr) {
        if self.checker.temporary(e) {
            self.push(e.span, e.span, "drop_temporary");
        }
    }

    fn boundary(&mut self, exit: &str) {
        // A jump out of an inner expression preserves outer evaluations.
        if self.exit == exit {
            self.items.retain(|o| o.slot.is_some());
        }
    }

    fn block(&mut self, body: &Block) {
        let i = body.partition_point(|s| s.span.end <= self.site.start);
        let Some(stmt) = body.get(i).filter(|s| self.contains(s.span)) else {
            return;
        };
        use StmtKind::*;
        match &stmt.kind {
            Error | Break | Continue | Return(None) => {}
            Expr(e)
            | Return(Some(e))
            | Throw(e)
            | Yield(e)
            | Bind { init: e, .. }
            | Destructure { value: e, .. } => self.expr(e),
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
                self.payload(condition, binding.as_ref());
                self.block(then_block);
                self.block(else_block);
            }
            While { condition, body } => {
                self.boundary("break");
                self.boundary("continue");
                self.expr(condition);
                self.block(body);
            }
            Foreach {
                binding,
                source,
                body,
            } => {
                if self.contains(source.span) {
                    self.expr(source);
                } else {
                    self.elements.push(binding.span);
                    self.temp(source);
                    // The shared loop-done block releases the source on break.
                    self.boundary("break");
                    self.boundary("continue");
                    self.block(body);
                }
            }
            Match(subject, arms) => {
                self.expr(subject);
                if let Some(arm) = arms.iter().find(|arm| self.contains(arm.span)) {
                    self.payload(subject, arm.binding.as_ref());
                    self.block(&arm.body);
                }
            }
        }
    }

    fn expr(&mut self, e: &Expr) {
        if !self.contains(e.span) || e.span == self.site {
            return;
        }
        use ExprKind::*;
        match &e.kind {
            Lambda(_) | Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null
            | Name(_) => {}
            Move(x)
            | Generic(x, _)
            | Member(x, _)
            | OptionalMember(x, _)
            | Try(x, _)
            | Unary(_, x)
            | FromEnd(x)
            | Spread(x) => self.expr(x),
            Binary(op, a, b) => {
                if self.contains(b.span) && !matches!(op, BinOp::And | BinOp::Or | BinOp::Coalesce)
                {
                    self.temp(a);
                }
                self.expr(a);
                self.expr(b);
            }
            Pair(key, value) | Index(key, value) => {
                if self.contains(value.span) {
                    self.temp(key);
                }
                self.expr(key);
                self.expr(value);
            }
            Slice(base, start, end) => {
                if !self.contains(base.span) {
                    self.temp(base);
                }
                self.expr(base);
                for bound in start.iter().chain(end) {
                    self.expr(bound);
                }
            }
            With(base, fields) => {
                self.expr(base);
                if !self.contains(base.span) {
                    self.push(base.span, base.span, "drop_partial");
                    for (_, value) in fields {
                        self.expr(value);
                    }
                }
            }
            Collection(_, _, items) | List(items) | Interpolate(items) => {
                self.push(e.span, e.span, "drop_partial");
                let i = items.partition_point(|item| item.span.end <= self.site.start);
                if let Some(item) = items.get(i) {
                    self.expr(item);
                }
            }
            Call(_, args) | Shared(_, args) | SharedGeneric(_, _, args) => {
                let mut constructor = true;
                if let Call(callee, _) = &e.kind {
                    if self.contains(callee.span) {
                        self.expr(callee);
                        return;
                    }
                    let callee = if let Generic(base, _) = &callee.kind {
                        base
                    } else {
                        callee
                    };
                    constructor = matches!(&callee.kind, Name(n) if self.checker.symbols.types.contains_key(n.text.as_str()));
                    if let Member(base, _) | OptionalMember(base, _) = &callee.kind {
                        self.temp(base);
                    }
                }
                for arg in args {
                    if self.contains(arg.expr.span) {
                        self.expr(&arg.expr);
                        break;
                    }
                    if arg.expr.span.end > self.site.start {
                        break;
                    }
                    if arg.mode == Mode::Move {
                        let definition = body::root_name(&arg.expr)
                            .and_then(|n| self.checker.index(n))
                            .map_or(arg.expr.span, |i| self.checker.locals[i].name.span);
                        self.push(arg.expr.span, definition, "drop_pending");
                    } else if constructor {
                        if self
                            .checker
                            .facts
                            .types
                            .get(&arg.expr.span)
                            .is_some_and(|ty| self.checker.symbols.resource(ty))
                        {
                            self.push(arg.expr.span, arg.expr.span, "drop_field");
                        }
                    } else {
                        self.temp(&arg.expr);
                    }
                }
            }
            Block(b) => {
                self.boundary("yield");
                self.block(b);
            }
            Match(subject, arms) => {
                self.expr(subject);
                if let Some(arm) = arms.iter().find(|arm| self.contains(arm.span)) {
                    self.payload(subject, arm.binding.as_ref());
                    self.expr(&arm.body);
                }
            }
        }
    }
}
