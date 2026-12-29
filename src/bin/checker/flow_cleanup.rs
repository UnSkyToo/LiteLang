//! The edge plan is authoritative for availability, including guarded drops.
//! Interleave it with transfers at the point the consumer actually takes
//! ownership. A move access alone is too early: later arguments can fail.
use super::*;
use lite::facts::{Access, Cleanup};
use std::collections::HashSet;

struct Projection<'v, 'a> {
    view: &'v View<'a>,
    rows: &'v mut Rows,
    exits: HashMap<(Span, &'static str), Vec<&'a Cleanup>>,
    writes: HashMap<Span, &'a Access>,
    moves: HashMap<Span, &'a Access>,
    discards: HashMap<Span, (usize, &'a Access)>,
    uninitialized: HashSet<Span>,
    ordinals: HashMap<Span, usize>,
    resources: HashMap<Ty, bool>,
}

impl View<'_> {
    pub(super) fn emit_cleanups(&self, rows: &mut Rows) {
        let mut p = Projection {
            view: self,
            rows,
            exits: HashMap::new(),
            writes: HashMap::new(),
            moves: HashMap::new(),
            discards: HashMap::new(),
            uninitialized: HashSet::new(),
            ordinals: HashMap::new(),
            resources: HashMap::new(),
        };
        for (order, op) in self.facts.accesses.iter().enumerate() {
            match op.action {
                "write" => {
                    p.writes.insert(op.site, op);
                }
                "move" => {
                    p.moves.insert(op.site, op);
                }
                "discard" => {
                    p.discards.insert(op.site, (order, op));
                }
                _ => {}
            }
        }
        for op in &self.facts.cleanups {
            p.exits.entry((op.site, op.exit)).or_default().push(op);
        }
        let mut lambdas = self.facts.lambdas.values().collect::<Vec<_>>();
        lambdas.sort_by_key(|f| f.span);
        for f in self
            .program
            .functions
            .iter()
            .chain(self.program.types.iter().flat_map(|t| &t.methods))
            .chain(lambdas)
        {
            p.block(&f.body);
            p.edge(f.span, "fallthrough");
        }
        // Recovered bodies can lack an enclosing syntax node. Never discard
        // the producer's remaining obligations or enumerate them in map order.
        for op in &self.facts.cleanups {
            p.edge(op.site, op.exit);
        }
    }
}

impl Projection<'_, '_> {
    fn emit(
        &mut self,
        site: Span,
        exit: &str,
        action: &str,
        owner: &str,
        origin: Span,
        path: &str,
    ) {
        // v1 describes normal completion uniformly. The location still
        // distinguishes a call, arm, assignment, statement or function.
        let exit = match exit {
            "return" | "throw" | "propagate" | "break" | "continue" | "yield" => exit,
            _ => "scope",
        };
        // Unnamed storage has no declaration. A byte-range path is stable
        // across both multiline expressions and arbitrary source spelling.
        let temporary;
        let path = if path.is_empty() {
            temporary = format!("$temp[{}..{}]", origin.start, origin.end);
            &temporary
        } else {
            path
        };
        let n = self.ordinals.entry(site).or_default();
        self.rows.add(
            "Cleanup",
            site,
            json!({
                "exit":exit, "action":action, "owner":owner, "path":path,
                "origin":self.view.s.location(origin), "ordinal":*n
            }),
        );
        *n += 1;
    }

    fn edge(&mut self, site: Span, exit: &'static str) {
        let Some(group) = self.exits.remove(&(site, exit)) else {
            return;
        };
        for op in group {
            let origin = op.definition;
            if self.uninitialized.contains(&origin) {
                continue;
            }
            let named =
                self.view.facts.locals.contains_key(&origin) || op.action == "drop_parameter";
            let path = if let Some((_, field)) = self.discards.get(&site) {
                &field.path
            } else if named {
                self.view.s.text(origin)
            } else {
                ""
            };
            let owner = if op.action == "drop_parameter"
                || named
                    && exit != "destructure"
                    && self.view.symbols.get(&origin).is_some_and(|d| {
                        d.kind == "parameter" && exit != "replace" && op.action != "drop_pending"
                    }) {
                "callee"
            } else {
                "caller"
            };
            let action = match op.action {
                "pop_root" | "release" => "release",
                "transfer" => "transfer",
                _ => "drop",
            };
            self.emit(site, exit, action, owner, origin, path);
        }
    }

    // A result or a materialized operand has no local slot in the exit
    // plan. Inspect its instantiated layout, including enum payloads.
    fn resource(&mut self, ty: &Ty, depth: usize) -> bool {
        if let Some(&answer) = self.resources.get(ty) {
            return answer;
        }
        if depth > 64 {
            return true;
        }
        let (key, args) = match ty {
            Ty::String
            | Ty::Builder
            | Ty::List(_)
            | Ty::ListBuilder(_)
            | Ty::Shared(..)
            | Ty::Param(_) => return true,
            Ty::Option(inner) => return self.resource(inner, depth + 1),
            Ty::Generic(_, _) if ty.table().is_some() => return true,
            Ty::Named(n) => (n, &[][..]),
            Ty::Generic(n, a) => (n, a.as_slice()),
            _ => return false,
        };
        self.resources.insert(ty.clone(), false);
        let owned = if let Some(d) = self.view.records.get(key.as_str()) {
            d.fields
                .iter()
                .any(|f| self.resource(&f.ty.ty.substitute(&d.type_params, args), depth + 1))
        } else if let Some(d) = self.view.program.enums.iter().find(|e| &e.name.text == key) {
            d.variants
                .iter()
                .filter_map(|v| v.payload.as_ref())
                .any(|p| self.resource(&p.ty.substitute(&d.type_params, args), depth + 1))
        } else {
            args.iter().any(|a| self.resource(a, depth + 1))
        };
        self.resources.insert(ty.clone(), owned);
        owned
    }

    fn owns(&mut self, e: &Expr) -> bool {
        self.view
            .facts
            .types
            .get(&e.span)
            .is_some_and(|t| self.resource(t, 0))
    }

    fn result(&mut self, at: Span, exit: &'static str, e: &Expr) {
        self.expr(e);
        if self.view.facts.reachable_exits.contains(&at) && self.owns(e) {
            if let ExprKind::Move(x) = &e.kind
                && let Some(m) = self.moves.get(&x.span)
            {
                self.emit(at, exit, "transfer", "caller", m.definition, &m.path);
            } else {
                self.emit(at, exit, "transfer", "caller", e.span, "");
            }
        }
    }

    fn block(&mut self, block: &Block) -> bool {
        use StmtKind::*;
        for s in block {
            let at = s.span;
            let mut falls = true;
            match &s.kind {
                Break => self.edge(at, "break"),
                Continue => self.edge(at, "continue"),
                Return(e) => {
                    if let Some(e) = e {
                        self.result(at, "return", e);
                    }
                    self.edge(at, "return");
                }
                Throw(e) => {
                    self.result(at, "throw", e);
                    self.edge(at, "throw");
                }
                Yield(e) => {
                    self.result(at, "yield", e);
                    self.edge(at, "yield");
                }
                Bind {
                    name,
                    annotation,
                    init,
                    mutable,
                } => {
                    self.expr(init);
                    // A rejected call can still supply an inferred type,
                    // but it never produced an owned result to drop.
                    // A mutable slot may acquire a value on a later path.
                    if !mutable
                        && annotation.is_none()
                        && self.view.facts.invalid_calls.contains(&init.span)
                    {
                        self.uninitialized.insert(name.span);
                    }
                }
                Destructure { fields, value, .. } => {
                    self.expr(value);
                    // Field destruction follows layout, not pattern spelling.
                    let mut ignored = fields
                        .iter()
                        .filter_map(|(_, n)| self.discards.get(&n.span).copied())
                        .collect::<Vec<_>>();
                    ignored.sort_by_key(|(order, _)| *order);
                    for (_, a) in ignored {
                        self.edge(a.site, "destructure");
                    }
                }
                Expr(e) => {
                    self.expr(e);
                    self.edge(at, "statement");
                }
                Assign { target, value, op } => {
                    self.expr(target);
                    self.expr(value);
                    if *op == AssignOp::Set
                        && matches!(target.kind, ExprKind::Member(..))
                        && self.owns(target)
                        && !matches!(
                            self.view.facts.types.get(&target.span),
                            Some(Ty::Shared(..))
                        )
                        && let Some(write) = self.writes.get(&target.span)
                        && self
                            .view
                            .operands
                            .get(&value.span)
                            .is_some_and(|(s, _)| *s == Status::Known)
                    {
                        self.emit(
                            target.span,
                            "replace",
                            "drop",
                            "caller",
                            write.definition,
                            &write.path,
                        );
                    }
                    self.edge(target.span, "replace");
                }
                Match(subject, arms) => {
                    self.expr(subject);
                    falls = arms.is_empty();
                    for a in arms {
                        falls |= self.block(&a.body);
                        self.edge(a.span, "arm");
                    }
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    binding,
                } => {
                    self.expr(condition);
                    let yes = truth(condition) != Some(false) && self.block(then_block);
                    if then_block.is_empty()
                        && let Some(n) = binding
                    {
                        self.edge(n.span, "scope");
                    }
                    let no = truth(condition) != Some(true) && self.block(else_block);
                    falls = yes || no;
                }
                While { condition, body } => {
                    self.expr(condition);
                    if truth(condition) != Some(false) {
                        self.block(body);
                    }
                }
                Foreach { source, body, .. } => {
                    self.expr(source);
                    if !matches!(&source.kind, ExprKind::List(items) if items.is_empty()) {
                        self.block(body);
                    }
                    self.edge(source.span, "iteration");
                    self.edge(source.span, "foreach");
                }
                Block(b) => falls = self.block(b),
                Error => {}
            }
            self.edge(at, "scope");
            if !falls || matches!(s.kind, Break | Continue | Yield(_) | Return(_) | Throw(_)) {
                return false;
            }
        }
        true
    }

    fn temporary(&mut self, at: Span, exit: &'static str, e: &Expr) {
        use ExprKind::*;
        if matches!(e.kind, Name(_) | String(_) | Lambda(_)) || !self.owns(e) {
            return;
        }
        let mut root = e;
        while let Member(base, name) = &root.kind {
            if !self.view.facts.resolved.contains_key(&name.span)
                && (root.span == e.span
                    || !matches!(self.view.facts.types.get(&base.span), Some(Ty::Generic(n,_)) if n == "KeyValuePair"))
            {
                break;
            }
            root = base;
        }
        if matches!(root.kind, Name(_)) {
            return;
        }
        self.emit(at, exit, "drop", "caller", e.span, "");
    }

    fn expr(&mut self, e: &Expr) {
        use ExprKind::*;
        let at = e.span;
        match &e.kind {
            Call(_, args) | Shared(_, args) | SharedGeneric(_, _, args) => {
                let mut receiver = None;
                let mut constructor = true;
                if let Call(head, _) = &e.kind {
                    let head = if let Generic(base, _) = &head.kind {
                        base
                    } else {
                        head
                    };
                    constructor = matches!(&head.kind, Name(n) if self.view.records.contains_key(n.text.as_str()) || n.text == "Some");
                    if let Member(base, n) | OptionalMember(base, n) = &head.kind {
                        constructor = self
                            .view
                            .resolved(n.span)
                            .is_some_and(|decl| self.view.symbols[&decl].kind == "variant");
                        receiver = Some(base.as_ref());
                        self.expr(base);
                    } else {
                        self.expr(head);
                    }
                }
                for a in args {
                    self.expr(&a.expr);
                }
                let valid = !self.view.facts.invalid_calls.contains(&at)
                    && self
                        .view
                        .operands
                        .get(&at)
                        .is_some_and(|(s, _)| *s == Status::Known);
                if valid {
                    for a in args {
                        if a.mode == Mode::Move
                            && let Some(m) = self.moves.get(&a.expr.span)
                        {
                            self.emit(at, "call", "transfer", "callee", m.definition, &m.path);
                        }
                    }
                } else {
                    // A rejected signature does not take pending arguments.
                    // A failed move itself never supplies an owned slot.
                    for a in args.iter().rev() {
                        if a.mode == Mode::Move
                            && let Some(m) = self.moves.get(&a.expr.span)
                            && !self
                                .view
                                .errors
                                .iter()
                                .any(|d| d.code == "E0205" && contains(at, d.primary))
                        {
                            self.emit(at, "call", "drop", "caller", m.definition, &m.path);
                        }
                    }
                }
                if self.exits.contains_key(&(at, "call")) {
                    self.edge(at, "call");
                } else if !constructor {
                    // Intrinsics can borrow a computed value without creating
                    // a user-function edge in the flow plan.
                    for a in args.iter().rev() {
                        if a.mode == Mode::Read {
                            self.temporary(at, "call", &a.expr);
                        }
                    }
                    if let Some(base) = receiver {
                        self.temporary(at, "call", base);
                    }
                }
            }
            Match(subject, arms) => {
                self.expr(subject);
                for a in arms {
                    self.expr(&a.body);
                    self.edge(a.span, "arm");
                }
            }
            Block(b) => {
                self.block(b);
            }
            With(base, fields) => {
                self.expr(base);
                for (_, x) in fields {
                    self.expr(x);
                }
            }
            Collection(_, _, xs) | List(xs) | Interpolate(xs) => {
                for x in xs {
                    self.expr(x);
                }
            }
            Pair(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            Index(a, b) => {
                self.expr(a);
                self.expr(b);
                self.edge(at, "index");
            }
            Slice(base, a, b) => {
                self.expr(base);
                for x in a.iter().chain(b) {
                    self.expr(x);
                }
                self.edge(at, "index");
            }
            Binary(op, a, b) => {
                self.expr(a);
                if matches!(
                    (op, truth(a)),
                    (BinOp::And, Some(false)) | (BinOp::Or, Some(true))
                ) {
                    return;
                }
                self.expr(b);
                if !matches!(op, BinOp::Coalesce | BinOp::And | BinOp::Or) {
                    self.temporary(at, "expression", b);
                    self.temporary(at, "expression", a);
                }
            }
            Member(base, _) | OptionalMember(base, _) => {
                self.expr(base);
                // A field chain addresses the enclosing record directly.
                // Only a computed base materializes a new receiver.
                if !matches!(&base.kind, Member(parent, _) if matches!(
                    self.view.facts.types.get(&parent.span), Some(Ty::Generic(n, _)) if n == "KeyValuePair"
                )) {
                    self.temporary(at, "expression", base);
                }
            }
            Try(x, _) => {
                self.expr(x);
                self.edge(at, "propagate");
            }
            Move(x) | Generic(x, _) | Unary(_, x) | Spread(x) | FromEnd(x) => self.expr(x),
            Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null | Name(_)
            | Lambda(_) => {}
        }
    }
}

// Additional transfers and materialized values follow short-circuiting;
// availability of named slots is always taken from the solved exit plan.
fn truth(value: &Expr) -> Option<bool> {
    match &value.kind {
        ExprKind::Bool(b) => Some(*b),
        ExprKind::Unary(UnOp::Not, e) => truth(e).map(|b| !b),
        ExprKind::Binary(BinOp::And, a, b) => Some(truth(a)? && truth(b)?),
        ExprKind::Binary(BinOp::Or, a, b) => Some(truth(a)? || truth(b)?),
        _ => None,
    }
}
