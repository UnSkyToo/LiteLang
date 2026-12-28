//! Project the checked storage operations, including loans which cross
//! arguments and exits. A root lookup, field selection and permission check
//! can all refer to one access. Evaluate the place once, at its use site.
use super::*;
use lite::facts::Access;
use lite::parser::lexer::{Lexer, TokenKind};
use std::collections::HashSet;

struct Place {
    at: Span,
    def: Span,
    path: String,
    stable: bool,
    related: Option<Span>,
    backedge: bool,
}

struct Loan {
    place: Place,
    pending: bool,
}

#[derive(Default)]
struct Loop {
    start: usize,
    keep: usize,
    breaks: bool,
    continues: bool,
}

// The CFG retains only reachable operations. Keep the evidence for each
// operand in encounter order, including failures discovered at fixed point.
struct Accesses<'v, 'a> {
    view: &'v View<'a>,
    rows: &'v mut Rows,
    ops: HashMap<Span, Vec<&'a Access>>,
    ordinals: HashMap<Span, usize>,
    loops: Vec<Loop>,
    yields: Vec<(usize, bool)>,
    nonempty: HashSet<Span>,
    diverged: bool,
    loans: Vec<Loan>,
    loop_sites: HashMap<Span, Span>,
    untyped_lambda: Option<Span>,
}

impl View<'_> {
    pub(super) fn emit_accesses(&self, rows: &mut Rows) {
        let mut out = Accesses {
            view: self,
            rows,
            ops: HashMap::new(),
            ordinals: HashMap::new(),
            loops: vec![],
            yields: vec![],
            nonempty: HashSet::new(),
            diverged: false,
            loans: vec![],
            loop_sites: HashMap::new(),
            untyped_lambda: None,
        };
        for op in &self.facts.accesses {
            out.ops.entry(op.site).or_default().push(op);
        }
        for f in self
            .program
            .functions
            .iter()
            .chain(self.program.types.iter().flat_map(|t| &t.methods))
        {
            out.block(&f.body);
        }
    }
}

impl Accesses<'_, '_> {
    fn event(&mut self, at: Span, mode: &str, p: &Place, related: Option<Span>) {
        if self.diverged {
            return;
        }
        let mut data = json!({"mode":mode,"path":p.path,"declaration":self.view.definition(p.def),
            "related":related.map(|site|self.view.s.location(site)),
            "ordinal":ordinal(&mut self.ordinals,at)});
        if p.backedge && !matches!(mode, "activate" | "cancel" | "release" | "reinitialize") {
            data["backedge"] = json!(true);
        }
        self.rows.add("Access", at, data);
    }

    fn op(&self, at: Span, action: &str) -> Option<&Access> {
        self.ops
            .get(&at)?
            .iter()
            .copied()
            .find(|o| o.action == action)
    }

    fn root(&self, at: Span) -> Option<Place> {
        // Without a contextual signature there is no typed callback CFG.
        // Name binding still proves which parameter a lexical use reads.
        if let Some(lambda) = self.untyped_lambda
            && let Some(def) = self.view.resolved(at)
            && contains(lambda, def)
            && matches!(self.view.symbols[&def].kind.as_str(), "local" | "parameter")
        {
            return Some(Place {
                at,
                def,
                path: self.view.s.text(def).to_owned(),
                stable: true,
                related: None,
                backedge: false,
            });
        }
        let ops = self.ops.get(&at)?;
        let op = ops.iter().find(|o| {
            !matches!(
                o.action,
                "initialize" | "back_edge" | "release" | "cancel" | "activate"
            )
        })?;
        let loss = ops
            .iter()
            .find(|o| matches!(o.action, "moved" | "possibly_moved"));
        let edge = loss
            .and_then(|_| {
                self.view
                    .errors
                    .iter()
                    .find(|e| e.primary == at && e.code == "E0205")
            })
            .and_then(|e| e.related_site("loop_back_edge"))
            .or_else(|| self.op(at, "move").and_then(|o| o.related));
        let related = edge
            .map(|site| self.loop_sites.get(&site).copied().unwrap_or(site))
            .or_else(|| loss.and_then(|o| o.related))
            .or_else(|| self.op(at, "conflict").and_then(|o| o.related));
        Some(Place {
            at,
            def: op.definition,
            path: op.path.clone(),
            stable: true,
            related,
            backedge: edge.is_some(),
        })
    }

    fn place(&self, e: &Expr) -> Option<Place> {
        use ExprKind::*;
        match &e.kind {
            Name(n) => self.root(n.span).map(|p| Place { at: e.span, ..p }),
            Member(base, n) | OptionalMember(base, n) => {
                let mut p = self.place(base)?;
                p.at = e.span;
                if self
                    .view
                    .resolved(n.span)
                    .is_some_and(|d| self.view.symbols[&d].kind == "field")
                {
                    p.path.push('.');
                    p.path.push_str(&n.text);
                    p.stable &= matches!(e.kind, Member(..));
                } else {
                    p.stable = false;
                }
                if p.related.is_none() {
                    p.related = self.op(e.span, "conflict").and_then(|o| o.related);
                }
                Some(p)
            }
            _ => None,
        }
    }

    fn acquire(&mut self, p: Place, mode: &str) {
        self.event(p.at, mode, &p, p.related);
        self.loans.push(Loan {
            place: p,
            pending: mode == "reserve",
        });
    }

    // A failure branches away from evaluation. Do not pop the loans of
    // its sibling success path when projecting the failure epilogue.
    fn unwind(&mut self, mark: usize, at: Span) {
        if self.diverged {
            return;
        }
        for i in (mark..self.loans.len()).rev() {
            let loan = &self.loans[i];
            let p = &loan.place;
            let (site, mode, related) = if loan.pending {
                (p.at, "cancel", at)
            } else {
                (at, "release", p.at)
            };
            self.rows.add(
                "Access",
                site,
                json!({"mode":mode,"path":p.path,
                "declaration":self.view.definition(p.def),"related":self.view.s.location(related),
                "ordinal":ordinal(&mut self.ordinals,site)}),
            );
        }
    }

    fn finish(&mut self, mark: usize, at: Span) {
        self.unwind(mark, at);
        self.loans.truncate(mark);
    }

    fn argument(&mut self, e: &Expr, mode: Mode) {
        if self.diverged {
            return;
        }
        if mode == Mode::Move {
            self.transfer(e);
        } else if let Some(p) = self.place(e).filter(|p| p.stable || mode == Mode::Mut) {
            let exclusive = mode == Mode::Mut
                || matches!(self.view.facts.types.get(&e.span),Some(Ty::Function(sig)) if sig.mode==FnMode::BorrowMut);
            self.acquire(p, if exclusive { "borrow_mut" } else { "borrow" });
        } else if let ExprKind::Lambda(lambda) = &e.kind {
            for c in &lambda.captures {
                // Resolving a capture reads its root even if the environment
                // or binding denies the requested permission. Only a loan
                // or an actual overlap check reached the borrowing step.
                let at = c.name.span;
                let mode = if c.mode == Mode::Mut {
                    "borrow_mut"
                } else {
                    "borrow"
                };
                if (self.op(at, mode).is_some() || self.op(at, "conflict").is_some())
                    && let Some(p) = self.root(at)
                {
                    self.acquire(p, mode);
                }
            }
            self.expr(e);
        } else {
            self.expr(e);
        }
    }

    fn transfer(&mut self, e: &Expr) {
        if let Some(p) = self.place(e) {
            // A rejected attempt to consume a capture never empties the
            // outer slot. Keep its declaration as the permission witness.
            let denied = self.view.errors.iter().any(|error| {
                error.primary == e.span
                    && error.code == "E0203"
                    && error.related_site("capture").is_some()
            });
            let moved = denied
                || self.op(e.span, "move").is_some()
                || self.op(e.span, "conflict").is_some();
            self.event(
                p.at,
                if moved { "move" } else { "read" },
                &p,
                p.related.or(denied.then_some(p.def)),
            );
        } else {
            self.expr(e);
        }
    }

    fn call(&mut self, at: Span, head: Option<&Expr>, args: &[Arg]) {
        use ExprKind::*;
        let mark = self.loans.len();
        if let Some(head) = head {
            let target = if let Generic(t, _) = &head.kind {
                t.as_ref()
            } else {
                head
            };
            if let Member(base, _) | OptionalMember(base, _) = &target.kind {
                if let Some(p) = self.place(base)
                    && (self.op(base.span, "reserve").is_some()
                        || self.view.facts.receiver_modes.get(&at) == Some(&Mode::Mut))
                {
                    let mode = if p.stable && self.op(base.span, "borrow_mut").is_none() {
                        "reserve"
                    } else {
                        "borrow_mut"
                    };
                    self.acquire(p, mode);
                } else {
                    self.argument(base, Mode::Read);
                }
            } else {
                self.argument(target, Mode::Read);
            }
        }
        for arg in args {
            self.argument(&arg.expr, arg.mode);
        }
        if let Some(loan) = self.loans.get(mark)
            && loan.pending
        {
            let receiver = loan.place.at;
            // A conflict during argument evaluation cancels entry before
            // closing the preparation scope. A conflict at activation is
            // discovered with a later loan still live and unwinds it first.
            let transition =
                if self.op(receiver, "activate").is_some() {
                    Some(("activate", receiver))
                } else if self.view.errors.iter().any(|d| {
                    d.code == "E0204" && d.related_site("previous_borrow") == Some(receiver)
                }) && self.ops.get(&receiver).is_some_and(|ops| {
                    ops.iter()
                        .any(|op| op.action == "cancel" && op.related == Some(at))
                }) {
                    Some(("cancel", at))
                } else {
                    None
                };
            if let Some((mode, related)) = transition {
                let mut loan = self.loans.remove(mark);
                loan.pending = false;
                self.event(receiver, mode, &loan.place, Some(related));
                self.loans.insert(mark, loan);
            }
        }
        self.finish(mark, at);
    }

    fn expr(&mut self, e: &Expr) {
        if self.diverged {
            return;
        }
        use ExprKind::*;
        match &e.kind {
            Name(_) | Member(..) | OptionalMember(..) => {
                if let Some(p) = self.place(e) {
                    self.event(p.at, "read", &p, p.related);
                } else if let Member(base, _) | OptionalMember(base, _) = &e.kind {
                    self.expr(base);
                }
            }
            Lambda(l) => {
                // Captured loans belong to the enclosing call. A return or
                // failure in the callback exits only the callback's body.
                let outer = self.untyped_lambda;
                self.untyped_lambda =
                    (!self.view.facts.lambdas.contains_key(&e.span)).then_some(e.span);
                let saved = (
                    std::mem::take(&mut self.loans),
                    std::mem::take(&mut self.loops),
                    std::mem::take(&mut self.yields),
                );
                match &l.body {
                    LambdaBody::Expr(x) => self.expr(x),
                    LambdaBody::Block(b, _) => {
                        self.block(b);
                    }
                }
                (self.loans, self.loops, self.yields) = saved;
                self.untyped_lambda = outer;
                self.diverged = false;
            }
            Call(t, args) => self.call(e.span, Some(t), args),
            Shared(_, args) | SharedGeneric(_, _, args) => self.call(e.span, None, args),
            Collection(_, _, items) | List(items) | Interpolate(items) => {
                for x in items {
                    self.expr(x);
                }
            }
            Block(b) => {
                self.yields.push((self.loans.len(), false));
                self.block(b);
                // Only a reachable yield continues evaluation of the parent.
                self.diverged = !self.yields.pop().unwrap().1;
            }
            Match(subject, arms) => {
                self.expr(subject);
                if self.diverged {
                    return;
                }
                let mut normal = arms.is_empty();
                for arm in arms {
                    self.expr(&arm.body);
                    normal |= !std::mem::take(&mut self.diverged);
                }
                self.diverged = !normal;
            }
            With(base, fields) => {
                self.expr(base);
                for (_, x) in fields {
                    self.expr(x);
                }
            }
            Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
                self.expr(a);
                let evaluate = *op == BinOp::And;
                let condition = truth(a);
                if !self.diverged && condition != Some(!evaluate) {
                    self.expr(b);
                    // The other branch can still bypass the right operand.
                    self.diverged &= condition == Some(evaluate);
                }
            }
            Pair(a, b) | Binary(_, a, b) => {
                self.expr(a);
                self.expr(b);
            }
            Index(base, index) => {
                let mark = self.loans.len();
                self.argument(base, Mode::Read);
                self.expr(index);
                self.finish(mark, e.span);
            }
            Slice(base, from, to) => {
                let mark = self.loans.len();
                self.argument(base, Mode::Read);
                for bound in from.iter().chain(to) {
                    self.expr(bound);
                }
                self.finish(mark, e.span);
            }
            Move(x) => self.transfer(x),
            Try(x, _) => {
                self.expr(x);
                self.unwind(0, e.span);
            }
            Unary(_, x) | FromEnd(x) | Spread(x) => self.expr(x),
            Generic(..) | Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null => {}
        }
    }

    fn assign(&mut self, target: &Expr, op: AssignOp, value: &Expr) {
        if let ExprKind::Index(base, index) = &target.kind {
            let mark = self.loans.len();
            self.argument(base, Mode::Mut);
            self.expr(index);
            self.expr(value);
            self.finish(mark, target.span);
            return;
        }
        let Some(p) = self.place(target) else {
            self.expr(target);
            self.expr(value);
            return;
        };
        if op != AssignOp::Set {
            self.event(p.at, "read", &p, p.related);
        }
        self.expr(value);
        // Replacement of a copyable variable is a plain store. A whole
        // owner restored after a move is a distinct flow transition.
        let reinit = self.op(p.at, "reinitialize").is_some()
            && self.view.facts.types.get(&p.at).is_some_and(|ty| match ty {
                Ty::Builder | Ty::ListBuilder(_) => true,
                Ty::Named(name) | Ty::Generic(name, _) => {
                    matches!(ty.table(), Some((_, _, true)))
                        || self
                            .view
                            .records
                            .get(name.as_str())
                            .is_some_and(|r| r.unique)
                }
                _ => false,
            });
        self.event(
            p.at,
            if reinit { "reinitialize" } else { "write" },
            &p,
            p.related,
        );
    }

    fn destructure(&mut self, fields: &[(Name, Name)], value: &Expr) {
        self.expr(value);
        let source = if let ExprKind::Move(x) = &value.kind {
            x.as_ref()
        } else {
            value
        };
        let Some(Ty::Named(name) | Ty::Generic(name, _)) = self.view.facts.types.get(&source.span)
        else {
            return;
        };
        let Some(record) = self.view.records.get(name.as_str()).filter(|r| r.unique) else {
            return;
        };
        let root = self.place(source);
        if matches!(source.kind, ExprKind::Name(_)) && root.is_none() {
            return;
        }
        // Unpack the consumed value, not the original (now empty) binding.
        // Aggregate projections exist even when their eventual drop is a
        // no-op. The ABI visits discarded fields in reverse layout order.
        for field in record.fields.iter().rev() {
            let Some((_, discard)) = fields.iter().find(|(n, _)| n.text == field.name.text) else {
                continue;
            };
            if discard.text != "_" {
                continue;
            }
            let aggregate = matches!(
                field.ty.ty,
                Ty::Named(_) | Ty::Generic(_, _) | Ty::Option(_) | Ty::List(_) | Ty::Param(_)
            );
            if !aggregate && self.op(discard.span, "discard").is_none() {
                continue;
            }
            let path = match &root {
                Some(p) => format!("{}.{}", p.path, field.name.text),
                None => field.name.text.clone(),
            };
            let p = Place {
                at: discard.span,
                def: field.name.span,
                path,
                stable: false,
                related: Some(source.span),
                backedge: false,
            };
            self.event(p.at, "read", &p, p.related);
        }
    }

    // A Block is a Vec in the seed AST. Read the opening token after the
    // source to retain the interval of the iteration body, including braces.
    fn iteration(&self, stmt: Span, source: Span) -> Span {
        let tail = Span {
            start: source.end,
            ..stmt
        };
        let mut lexer = Lexer::new(self.view.s.text(tail), stmt.file);
        while let Ok(token) = lexer.next_token() {
            if token.kind == TokenKind::Eof {
                break;
            }
            if token.text == "{" {
                return Span {
                    start: tail.start + token.span.start,
                    ..stmt
                };
            }
        }
        stmt
    }

    fn known_nonempty(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::List(items) => items.iter().any(|x| match &x.kind {
                ExprKind::Spread(source) => self.known_nonempty(source),
                _ => true,
            }),
            ExprKind::Name(n) => self
                .view
                .resolved(n.span)
                .is_some_and(|def| self.nonempty.contains(&def)),
            _ => false,
        }
    }

    fn foreach(&mut self, at: Span, binding: &Name, source: &Expr, body: &Block) -> bool {
        self.loop_sites.insert(source.span, at);
        let start = self.loans.len();
        self.argument(source, Mode::Read);
        let keep = self.loans.len();
        let entered = self.op(binding.span, "initialize").is_some();
        if entered {
            let p = Place {
                at: binding.span,
                def: binding.span,
                path: binding.text.clone(),
                stable: true,
                related: None,
                backedge: false,
            };
            self.acquire(p, "borrow");
        }
        self.loops.push(Loop {
            start,
            keep,
            ..Loop::default()
        });
        let fallthrough = (entered || binding.text == "_") && self.block(body);
        let control = self.loops.pop().unwrap();
        if fallthrough {
            self.unwind(keep, self.iteration(at, source.span));
        }
        self.loans.truncate(keep);
        let exhausted = !self.known_nonempty(source) || fallthrough || control.continues;
        if exhausted {
            self.unwind(start, at);
        }
        self.loans.truncate(start);
        exhausted || control.breaks
    }

    // Return whether a normal edge can reach the end of this statement.
    // An explicit terminator has already closed its own loans.
    fn statement(&mut self, s: &Stmt) -> bool {
        use StmtKind::*;
        match &s.kind {
            Bind {
                name,
                mutable,
                init,
                ..
            } => {
                self.expr(init);
                if !mutable && self.known_nonempty(init) {
                    self.nonempty.insert(name.span);
                }
            }
            Expr(init) => self.expr(init),
            Assign { target, op, value } => self.assign(target, *op, value),
            Destructure { fields, value, .. } => self.destructure(fields, value),
            Foreach {
                binding,
                source,
                body,
            } => return self.foreach(s.span, binding, source, body),
            While { condition, body } => {
                self.loop_sites.insert(condition.span, s.span);
                self.expr(condition);
                let start = self.loans.len();
                self.loops.push(Loop {
                    start,
                    keep: start,
                    ..Loop::default()
                });
                if truth(condition) != Some(false) {
                    self.block(body);
                }
                let control = self.loops.pop().unwrap();
                return control.breaks || truth(condition) != Some(true);
            }
            If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr(condition);
                let yes = truth(condition) != Some(false) && self.block(then_block);
                let no = truth(condition) != Some(true) && self.block(else_block);
                return yes || no;
            }
            Match(subject, arms) => {
                self.expr(subject);
                let mut normal = arms.is_empty();
                for arm in arms {
                    normal |= self.block(&arm.body);
                }
                return normal;
            }
            Return(_) | Throw(_) => {
                if let Return(Some(x)) | Throw(x) = &s.kind {
                    self.expr(x);
                }
                self.unwind(0, s.span);
                return false;
            }
            Yield(x) => {
                self.expr(x);
                if let Some((depth, reached)) = self.yields.last_mut() {
                    *reached |= !self.diverged;
                    let depth = *depth;
                    self.unwind(depth, s.span);
                    return false;
                }
            }
            Break | Continue => {
                if let Some(target) = self.loops.last_mut() {
                    let depth = if matches!(s.kind, Break) {
                        target.breaks = true;
                        target.start
                    } else {
                        target.continues = true;
                        target.keep
                    };
                    self.unwind(depth, s.span);
                    return false;
                }
            }
            Block(b) => return self.block(b),
            Error => {}
        }
        true
    }
    fn block(&mut self, b: &Block) -> bool {
        let normal = b.iter().all(|s| self.statement(s) && !self.diverged);
        self.diverged = false;
        normal
    }
}

// Only constant short-circuit outcomes can remove a conditional exit.
// Other paths retain their own borrow-end events.
fn truth(e: &Expr) -> Option<bool> {
    use ExprKind::*;
    match &e.kind {
        Bool(v) => Some(*v),
        Unary(UnOp::Not, x) => truth(x).map(|v| !v),
        Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
            let stop = *op == BinOp::Or;
            match truth(a) {
                Some(left) if left == stop => Some(stop),
                Some(_) => truth(b),
                None => truth(b).filter(|v| *v == stop),
            }
        }
        _ => None,
    }
}
