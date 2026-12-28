//! A loan lives through later arguments of the same call or through the body
//! of a foreach. The flow slot identifies the declaration even under shadowing.
use super::*;

#[derive(Clone)]
pub(super) struct Loan {
    slot: Slot,
    definition: Span,
    path: String,
    shared: bool,
    access: Access,
    span: Span,
    reservation: Option<Span>,
    errors_at_start: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    Read,
    Write,
    Move,
}

impl Access {
    fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Move => "move",
        }
    }
}

impl Loan {
    fn event(&self, action: &'static str, related: Option<Span>) -> Op {
        Op::Access(crate::facts::Access {
            site: self.span,
            definition: self.definition,
            action,
            path: self.path.clone(),
            related,
        })
    }

    fn conflicts(&self, other: &Self) -> bool {
        // A reservation permits transient reads. A new reservation must
        // still exclude any earlier loan since that loan outlives this call.
        if self.reservation.is_some() && other.access == Access::Read {
            return false;
        }
        if self.access == Access::Read && other.access == Access::Read {
            return false;
        }
        if self.shared && other.shared {
            // Two different handles might reach the same object.
            return true;
        }
        fn covers(parent: &str, child: &str) -> bool {
            child
                .strip_prefix(parent)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('.'))
        }
        self.slot == other.slot
            && (covers(&self.path, &other.path) || covers(&other.path, &self.path))
    }

    fn diagnostic_path(&self) -> (String, String, Span) {
        (self.path.clone(), self.access.label().into(), self.span)
    }
}

impl Checker<'_, '_> {
    fn root_loan(&self, name: &Name, access: Access) -> Option<Loan> {
        let local = &self.locals[self.index(name)?];
        Some(Loan {
            slot: local.slot,
            definition: local.name.span,
            path: name.text.clone(),
            shared: local.value.shared_path,
            access,
            span: name.span,
            reservation: None,
            errors_at_start: self.errors.len(),
        })
    }

    fn place(&self, expr: &Expr, access: Access) -> Option<Loan> {
        let mut base = expr;
        let mut fields = vec![];
        loop {
            match &base.kind {
                ExprKind::Name(name) => {
                    let mut loan = self.root_loan(name, access)?;
                    loan.span = expr.span;
                    for field in fields.into_iter().rev() {
                        loan.path.push('.');
                        loan.path.push_str(field);
                    }
                    return Some(loan);
                }
                ExprKind::Member(parent, field) => {
                    fields.push(field.text.as_str());
                    base = parent;
                }
                ExprKind::Index(parent, _) | ExprKind::Slice(parent, ..) => {
                    // No proof of disjointness past a dynamic projection.
                    fields.clear();
                    base = parent;
                }
                _ => return None,
            }
        }
    }

    fn conflict(&mut self, current: &Loan) -> bool {
        let Some(first) = self.loans.iter().find(|loan| loan.conflicts(current)) else {
            return false;
        };
        let first = first.clone();
        self.report_conflict(&first, current);
        true
    }

    fn report_conflict(&mut self, first: &Loan, current: &Loan) {
        // The expression is read for type checking before the caller can
        // request a write loan. Report the final access mode just once.
        let mut d = Diagnostic::new(
            "E0204",
            current.span,
            format!(
                "{} 与仍在借用的路径 {} 重叠，不能同时访问",
                current.path, first.path
            ),
        )
        .related(first.span, "previous_borrow");
        if let Some(call) = first.reservation {
            d = d.related(call, "receiver_call");
        }
        d.paths = vec![first.diagnostic_path(), current.diagnostic_path()];
        if let Some(previous) = self.errors.last_mut()
            && previous.code == d.code
            && previous.primary == d.primary
            && previous.related == d.related
        {
            *previous = d;
        } else {
            // The value read and the following loan are two checks of the
            // same use. Its conflict has one cause and one site in the CFG.
            self.flow
                .record(current.event("conflict", Some(first.span)));
            self.errors.push(d);
        }
    }

    pub(super) fn read(&mut self, name: &Name) -> Value {
        let value = self.read_root(name);
        if !self.loans.is_empty()
            && let Some(loan) = self.root_loan(name, Access::Read)
        {
            self.conflict(&loan);
        }
        value
    }

    pub(super) fn check_access(&mut self, expr: &Expr, write: bool) {
        let access = if write { Access::Write } else { Access::Read };
        if let Some(loan) = self.place(expr, access) {
            self.flow.record(loan.event(access.label(), None));
            self.conflict(&loan);
        }
    }

    // A getter or an indexed load produces a value in a fresh destination.
    // A user field is an address passed to the callee, even for an int.
    // Keep the evaluation-time access checks on the original base in both cases.
    fn detached(&self, mut expr: &Expr) -> bool {
        loop {
            match &expr.kind {
                ExprKind::Member(base, field) => {
                    if self.facts.builtins.contains_key(&field.span) {
                        return true;
                    }
                    expr = base;
                }
                ExprKind::Index(..) => return true,
                _ => return false,
            }
        }
    }

    pub(super) fn borrow(&mut self, expr: &Expr, write: bool) {
        if !write && self.temporary(expr) {
            self.flow.stage_temporary(expr.span);
        }
        if !write && self.detached(expr) {
            return;
        }
        let access = if write { Access::Write } else { Access::Read };
        if let Some(loan) = self.place(expr, access)
            && !self.conflict(&loan)
        {
            if write {
                self.flow.set_count(loan.slot, None);
            }
            self.flow
                .record(loan.event(if write { "borrow_mut" } else { "borrow" }, None));
            self.loans.push(loan);
        }
    }

    pub(super) fn borrow_receiver(&mut self, base: &Expr, write: bool, call: Span) {
        self.facts
            .receiver_modes
            .insert(call, if write { Mode::Mut } else { Mode::Read });
        if !write || body::root_name(base).is_none() {
            self.borrow(base, write);
            return;
        }
        let Some(mut loan) = self.place(base, Access::Write) else {
            return;
        };
        if loan.shared {
            self.borrow(base, true);
        } else if !self.conflict(&loan) {
            loan.reservation = Some(call);
            self.flow.record(loan.event("reserve", Some(call)));
            self.loans.push(loan);
        }
    }

    pub(super) fn activate_receiver(&mut self, mark: usize, call: Span) {
        self.flow.finish_call(call);
        if let Some(receiver) = self.loans.get(mark).filter(|l| l.reservation == Some(call)) {
            let receiver = receiver.clone();
            let mut active = receiver.clone();
            active.reservation = None;
            if self.errors.len() != receiver.errors_at_start
                || self.facts.invalid_calls.contains(&call)
            {
                self.flow.record(receiver.event("cancel", Some(call)));
            } else if let Some(other) = self.loans[mark + 1..]
                .iter()
                .find(|l| active.conflicts(l))
                .cloned()
            {
                self.report_conflict(&receiver, &other);
                self.facts.invalid_calls.insert(call);
                self.flow.record(receiver.event("cancel", Some(other.span)));
            } else {
                // No writes are possible during preparation. Collection
                // primitives already committed their success postconditions.
                self.flow.record(receiver.event("activate", Some(call)));
            }
        }
        // Constructors consume their payloads. User calls (including
        // indirect ones) and instance methods borrow materialized operands.
        let borrowed =
            self.call_sites.contains_key(&call) || self.facts.receiver_modes.contains_key(&call);
        self.flow
            .finish_temporaries(call, borrowed.then_some("call"));
        self.release_loans(mark, call);
    }

    pub(super) fn end_loans(&mut self, mark: usize, site: Span) {
        self.flow.finish_temporaries(site, Some("index"));
        self.release_loans(mark, site);
    }

    fn release_loans(&mut self, mark: usize, site: Span) {
        for loan in self.loans[mark..].iter().rev() {
            self.flow.record(loan.event("release", Some(site)));
        }
    }

    pub(super) fn abandon_loans(&mut self, mark: usize, site: Span) {
        for loan in self.loans[mark..].iter().rev() {
            let action = if loan.reservation.is_some() {
                "cancel"
            } else {
                "release"
            };
            self.flow.record(loan.event(action, Some(site)));
        }
    }

    pub(super) fn move_value(&mut self, expr: &Expr) -> Value {
        let ExprKind::Name(name) = &expr.kind else {
            let value = self.expr(expr);
            if value.ty != Ty::Error {
                self.error(
                    "E0203",
                    expr.span,
                    "move 需要完整的独占绑定，不能单独移交字段或临时值",
                );
            }
            return value;
        };
        let value = self.read_root(name);
        self.facts.types.insert(expr.span, value.ty.clone());
        if value.ty == Ty::Error {
            return value;
        }
        let local = &self.locals[self.index(name).unwrap()];
        if self
            .symbols
            .reject_capture(&value.ty, expr.span, self.errors)
        {
            return Value::new(Ty::Error);
        }
        if !self.symbols.unique(&value.ty) || !local.owned {
            self.errors.push(
                Diagnostic::new(
                    "E0203",
                    expr.span,
                    "只能移交自己持有的独占值，不能移交借用参数",
                )
                .related(local.name.span, "binding_declaration"),
            );
        } else if let Some(loan) = self.place(expr, Access::Move)
            && !self.conflict(&loan)
        {
            self.flow.record(Op::Move(loan.slot, expr.span));
        }
        value
    }
}

#[derive(Default)]
pub(super) struct Loops(Vec<LoopTarget>);

struct LoopTarget {
    head: BlockId,
    done: BlockId,
    locals: usize,
    loans: usize,
    back: Option<Span>,
}

impl Checker<'_, '_> {
    pub(super) fn loop_exit(&mut self, span: Span, is_break: bool) {
        let Some(target) = self.loops.0.last() else {
            self.error(
                "E1303",
                span,
                "break 和 continue 只能用于 while 或 foreach 循环",
            );
            return;
        };
        let (head, done, locals, loans, back) = (
            target.head,
            target.done,
            target.locals,
            target.loans,
            target.back,
        );
        self.cleanup_exit(
            span,
            if is_break { "break" } else { "continue" },
            locals,
            loans,
        );
        if is_break {
            self.flow.jump(done);
        } else if let Some(edge) = back {
            self.flow.back_edge(head, edge);
        } else {
            self.flow.jump(head);
        }
        self.flow.returned();
    }

    pub(super) fn foreach(&mut self, binding: &Name, source: &Expr, body: &Block) {
        let value = self.expr(source);
        let element = match value.ty {
            Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => *t,
            ref ty if let Some((key, item, _)) = ty.table() => match item {
                Some(v) => Ty::Generic("KeyValuePair".into(), vec![key.clone(), v.clone()]),
                None => key.clone(),
            },
            Ty::Error => Ty::Error,
            _ => {
                self.error(
                    "E1301",
                    source.span,
                    "foreach 需要列表、列表视图、字典、集合或相应构建器",
                );
                Ty::Error
            }
        };
        let mark = self.loans.len();
        self.borrow(source, false);
        // Test the first iteration separately. An empty source has no
        // reachable body, a singleton has no back edge. Never re-evaluate
        // the expression which produced the collection.
        let enter = self.flow.block();
        let next = self.flow.block();
        let done = self.flow.block();
        let count = match value.constant {
            Some(Constant::Count(n)) => Some(n),
            _ => None,
        };
        self.flow.branch(count.map(|n| n > 0), enter, done);
        self.loops.0.push(LoopTarget {
            head: next,
            done,
            locals: self.locals.len(),
            loans: self.loans.len(),
            back: None,
        });
        self.flow.enter(enter);
        let old = self.scope;
        self.scope = self.locals.len();
        self.bind(binding, Value::new(element), false);
        if let Some(local) = self.locals.get_mut(self.scope) {
            // foreach projects an element of the borrowed source. It is not
            // a second owner of a string, list, or record payload.
            local.owned = false;
        }
        self.statements(body);
        self.cleanup_exit(source.span, "iteration", self.scope, self.loans.len());
        self.locals.truncate(self.scope);
        self.scope = old;
        self.flow.jump(next);
        self.flow.enter(next);
        if count.is_none_or(|n| n > 1) {
            self.flow.back_edge(enter, source.span);
        }
        self.flow.jump(done);
        self.loops.0.pop();
        self.flow.enter(done);
        self.flow.finish_temporaries(source.span, Some("foreach"));
        self.release_loans(mark, source.span);
        self.loans.truncate(mark);
    }

    pub(super) fn while_loop(&mut self, condition: &Expr, body: &Block) {
        let head = self.flow.block();
        let enter = self.flow.block();
        let done = self.flow.block();
        self.loops.0.push(LoopTarget {
            head,
            done,
            locals: self.locals.len(),
            loans: self.loans.len(),
            back: Some(condition.span),
        });
        self.flow.jump(head);
        self.flow.enter(head);
        self.condition(condition, enter, done);
        self.flow.enter(enter);
        self.block(body, None);
        self.flow.back_edge(head, condition.span);
        self.loops.0.pop();
        self.flow.enter(done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(source: &str, code: &str) -> Vec<Diagnostic> {
        let errors = crate::check(source, true).unwrap_err();
        assert!(
            errors.iter().all(|e| e.code == code),
            "{source}\n{errors:?}"
        );
        assert!(!errors.is_empty());
        errors
    }

    #[test]
    fn reservation_excludes_borrowed_fields_and_live_captures_but_allows_finished_reads() {
        let source = "mutable type T {
            mut int N;
            int Get() { return this.N; }
            mut void Add(int n) { this.N += n; }
            mut void Call(borrow fn() -> int f) { this.N += f(); }
        }
        int Main() { var t = T(21); t.Add(t.Get()); return t.N; }";
        crate::check(source, true).unwrap();
        for stmt in ["t.Add(t.N);", "t.Call([t] () => t.N);"] {
            let src = source.replace("t.Add(t.Get());", stmt);
            let ds = errors(&src, "E0204");
            assert_eq!(ds.len(), 1);
            assert_eq!(ds[0].paths[0].1, "write");
            assert_eq!(ds[0].paths[1].1, "read");
            assert!(ds[0].related.iter().any(|(_, r)| r == "receiver_call"));
        }
    }

    #[test]
    fn explicit_mut_and_rebinding_never_receive_reservation_privileges() {
        let source = "void Use(mut ListBuilder<int> rows, int n) {}
            int Main() { var b = ListBuilder<int>(); Use(mut b, b.Count); return 0; }";
        let ds = errors(source, "E0204");
        assert_eq!(ds.len(), 1);
        assert_eq!(ds[0].paths[1].0, "b.Count");
        for expr in [
            "b.Add({ b = ListBuilder<int>(); yield 1; });",
            "b.Add({ let old = move b; yield 1; });",
            "foreach (let n in b) { b.Add(n); }",
        ] {
            errors(&source.replace("Use(mut b, b.Count);", expr), "E0204");
        }
    }

    #[test]
    fn field_conflicts_report_both_full_places_and_the_final_access_mode() {
        let source = "mutable type Row { mut int A; mut int AA; }
            mutable type Table { mut Row Data; }
            void Swap(mut int a, mut int b) {}
            void F(mut Table t) { Swap(mut t.Data.A, mut t.Data.AA); }
            int Main() { return 0; }";
        crate::check(source, true).unwrap();
        let source = source.replace("t.Data.AA", "t.Data.A");
        let errors = errors(&source, "E0204");
        assert_eq!(errors.len(), 1);
        let d = &errors[0];
        assert_eq!(d.paths.len(), 2);
        for (path, access, at) in &d.paths {
            assert_eq!(path, "t.Data.A");
            assert_eq!(access, "write");
            assert_eq!(&source[at.start..at.end], path);
        }
        assert_eq!(d.paths[0].2, d.related[0].0);
        assert_eq!(d.paths[1].2, d.primary);
    }

    #[test]
    fn foreach_loans_end_at_the_loop_and_distinguish_shadowing() {
        let source = "unique mutable type Pair {
                mut ListBuilder<int> Items; mut ListBuilder<int> Output;
            }
            void F(move Pair p) {
                foreach (let x in p.Items) {
                    p.Output.Add(x);
                    { var inner = ListBuilder<int>(); inner.Add(x); }
                }
                let q = move p;
            }
            int Main() { return 0; }";
        crate::check(source, true).unwrap();
        errors(&source.replace("inner", "p"), "E1401");
        let invalid = source.replace("p.Output.Add(x);", "let first = move p;");
        let d = &errors(&invalid, "E0204")[0];
        assert_eq!(d.paths[0].0, "p.Items");
        assert_eq!(d.paths[1].0, "p");
        assert_eq!(d.paths[1].1, "move");
    }

    #[test]
    fn moves_across_loop_edges_and_field_assignment_rhs() {
        let program = |body: &str| {
            format!(
                "unique mutable type Token {{ mut int N; }}
            void Take(move Token x) {{}}
            void F(bool flag) {{ var t = Token(1); {body} }}
            int Main() {{ return 0; }}"
            )
        };
        for body in [
            "while (flag) { Take(move t); continue; }",
            "while (true) { Take(move t); break; } t.N = 1;",
            "foreach (let n in [1, 2]) { Take(move t); continue; }",
            "t.N = { Take(move t); yield 0; };",
        ] {
            errors(&program(body), "E0205");
        }
        for body in [
            "while (flag) { Take(move t); t = Token(2); continue; } Take(move t);",
            "foreach (let n in [1, 2]) { Take(move t); break; }",
            "foreach (let n in [1]) { Take(move t); continue; }",
            "foreach (let n in List<int>()) { Take(move t); } Take(move t);",
            "while (true) { while (flag) { break; } Take(move t); break; }",
        ] {
            crate::check(&program(body), true).unwrap();
        }
        errors(&program("t = move t;"), "E0203");
    }

    #[test]
    fn known_optional_exits_prune_only_the_skipped_move() {
        let source = "unique type Owner { int N; }
            int Take(move Owner o) { return o.N; }
            type Reader { int Read(int n) { return n; } }
            int Main() {
                let o = Owner(3);
                if (let n = Option<int>.None) { Take(move o); }
                let a = Some(1) ?? Take(move o);
                let b = Option<Reader>.None?.Read(Take(move o));
                match (Some(2)) {
                    Option<int>.Some(_) => {}
                    Option<int>.None => { Take(move o); }
                }
                return Take(move o);
            }";
        crate::check(source, true).unwrap();
        for invalid in [
            source.replace("Option<int>.None)", "Some(0))"),
            source.replace("Some(1)", "Option<int>.None"),
            source.replace("Option<Reader>.None", "Some(Reader())"),
            source.replace("Some(2)", "Option<int>.None"),
        ] {
            errors(&invalid, "E0205");
        }
    }

    #[test]
    fn generic_patterns_substitute_payloads_and_propagate_yield_context() {
        let source = "type Cell<T> { T Value; }
            enum Entry<T> { Present(Cell<T>), Absent }
            int? Get(Entry<int> e) {
                return match (e) {
                    Entry<int>.Present(cell) => {
                        let Cell<int> { Value: value } = cell;
                        yield Some(value);
                    },
                    Entry<int>.Absent => { yield None; }
                };
            }
            int Main() { return Get(Entry<int>.Absent) ?? 1; }";
        crate::check(source, true).unwrap();
        let invalid = source.replace("Entry<int>.Present", "Entry<byte>.Present");
        let d = &errors(&invalid, "E0702")[0];
        assert_eq!(d.expected_type.as_deref(), Some("Entry<int>"));
        assert_eq!(d.actual_type.as_deref(), Some("Entry<byte>"));
    }

    #[test]
    fn views_follow_match_bindings_and_reborrowed_aliases() {
        let source = "int F(List<int>? input) {
                let fallback = [1];
                let part = match (input) {
                    Option<List<int>>.Some(xs) => xs[..],
                    Option<List<int>>.None => fallback[..]
                };
                return part.Count;
            }
            int Main() { return F(None); }";
        let d = &errors(source, "E0902")[0];
        assert!(
            d.related
                .iter()
                .any(|(at, _)| &source[at.start..at.end] == "xs")
        );
        crate::check(&source.replace("xs[..]", "fallback[..][..]"), true).unwrap();
    }
}
