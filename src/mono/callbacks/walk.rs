//! Abstract execution of the function-valued subset. All syntactic branches
//! participate, including constant-false paths. A plain assignment replaces a
//! binding, while alternatives join target sets and loops iterate to closure.
use super::*;

pub(super) struct Eval<'s, 'a> {
    solver: &'s mut Solver<'a>,
    id: usize,
    symbol: String,
    locals: Bindings,
    yields: Vec<(Targets, Bindings)>,
    jumps: Vec<Bindings>,
    pub(super) summary: Summary,
}

fn join(out: &mut Bindings, branch: &Bindings) {
    for (name, values) in out {
        if let Some(more) = branch.get(name) {
            values.extend(more.iter().cloned());
        }
    }
}

impl<'s, 'a> Eval<'s, 'a> {
    pub(super) fn new(
        solver: &'s mut Solver<'a>,
        id: usize,
        symbol: String,
        locals: Bindings,
    ) -> Self {
        Self {
            solver,
            id,
            symbol,
            locals,
            yields: vec![],
            jumps: vec![],
            summary: Summary::default(),
        }
    }

    fn callback(&self, e: &Expr) -> bool {
        matches!(self.solver.facts.types.get(&e.span), Some(Ty::Function(_)))
    }

    pub(super) fn block(&mut self, block: &Block) {
        use StmtKind::*;
        let mut declared = Vec::new();
        for s in block {
            match &s.kind {
                Bind { name, init, .. } => {
                    let v = self.expr(init);
                    if self.callback(init) {
                        declared.push(&name.text);
                        self.locals.insert(name.text.clone(), v);
                    }
                }
                Assign { target, value, .. } => {
                    self.expr(target);
                    let v = self.expr(value);
                    if let ExprKind::Name(n) = &target.kind
                        && self.locals.contains_key(&n.text)
                    {
                        if let Some(captures) = self.solver.writable.get(self.symbol.as_str()) {
                            for (&site, &name) in captures {
                                if n.text == name {
                                    self.summary
                                        .writes
                                        .entry(site)
                                        .or_default()
                                        .extend(v.iter().cloned());
                                }
                            }
                        }
                        self.locals.insert(n.text.clone(), v);
                    }
                }
                Return(Some(e)) => {
                    let result = self.expr(e);
                    self.summary.returned.extend(result);
                }
                Yield(e) => {
                    let result = self.expr(e);
                    if let Some((values, exits)) = self.yields.last_mut() {
                        values.extend(result);
                        join(exits, &self.locals);
                    }
                }
                Expr(e) | Throw(e) | Destructure { value: e, .. } => {
                    self.expr(e);
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(condition);
                    let mut other = self.locals.clone();
                    self.block(then_block);
                    std::mem::swap(&mut other, &mut self.locals);
                    self.block(else_block);
                    join(&mut self.locals, &other);
                }
                Match(e, arms) => {
                    self.arms(e, arms, |this, body| {
                        this.block(body);
                        Targets::new()
                    });
                }
                Foreach { source, body, .. } => {
                    self.expr(source);
                    self.repeat(None, body);
                }
                While { condition, body } => self.repeat(Some(condition), body),
                Block(inner) => self.block(inner),
                Break | Continue => {
                    if let Some(jumps) = self.jumps.last_mut() {
                        join(jumps, &self.locals);
                    }
                }
                Error | Return(None) => {}
            }
        }
        for name in declared {
            self.locals.remove(name);
        }
    }

    fn arms<T>(
        &mut self,
        subject: &Expr,
        arms: &[Arm<T>],
        visit: impl Fn(&mut Self, &T) -> Targets,
    ) -> Targets {
        let payload = self.expr(subject);
        let mut joined = self.locals.clone();
        for set in joined.values_mut() {
            set.clear();
        }
        let mut values = Targets::new();
        for arm in arms {
            let saved = self.locals.clone();
            if let Some(name) = &arm.binding
                && arm.pattern.text == "Ok"
                && self.callback(subject)
            {
                self.locals.insert(name.text.clone(), payload.clone());
            }
            values.extend(visit(self, &arm.body));
            join(&mut joined, &self.locals);
            self.locals = saved;
        }
        self.locals = joined;
        values
    }

    fn repeat(&mut self, condition: Option<&Expr>, body: &Block) {
        loop {
            let previous = self.locals.clone();
            if let Some(e) = condition {
                self.expr(e);
            }
            self.jumps.push(self.locals.clone());
            self.block(body);
            join(&mut self.locals, &self.jumps.pop().unwrap());
            join(&mut self.locals, &previous);
            if self.locals == previous {
                break;
            }
        }
    }

    fn invoke(&mut self, e: &Expr, callee: &Expr, args: &[Arg]) -> Targets {
        let value = self.expr(callee);
        let mut values = vec![];
        for (i, arg) in args.iter().enumerate() {
            let targets = self.expr(&arg.expr);
            if self.callback(&arg.expr) {
                values.push((i, targets));
            }
        }
        let choices = if self.solver.facts.indirect.contains(&e.span) {
            value
        } else if let Some(name) = self
            .solver
            .direct
            .get(self.symbol.as_str())
            .and_then(|calls| calls.get(&source(e.span)))
        {
            Targets::from([Target::Known((*name).into(), Bindings::new(), None)])
        } else {
            // Builtin, constructor or still-open constrained dispatch.
            if let Some(dispatch) = self.solver.facts.dispatch.get(&e.span) {
                self.summary.conditional.insert(format!(
                    "{}.{}",
                    display_name(&dispatch.interface),
                    dispatch.method
                ));
            }
            return if self.callback(e) {
                Targets::from([Target::Unknown])
            } else {
                Targets::new()
            };
        };
        let mut returned = Targets::new();
        if choices.is_empty() {
            // Can become known when a recursive return summary grows.
            self.summary.unknown.insert(e.span);
        }
        for target in choices {
            let Target::Known(symbol, mut bindings, origin) = target else {
                self.summary.unknown.insert(e.span);
                if self.callback(e) {
                    returned.insert(Target::Unknown);
                }
                continue;
            };
            let Some(f) = self.solver.functions.get(&symbol) else {
                self.summary.unknown.insert(e.span);
                continue;
            };
            // A reborrow can invoke the same environment more than once.
            if let Some(captures) = self.solver.writable.get(symbol.as_str()) {
                for (&site, &name) in captures {
                    if let Some(previous) = self.summary.writes.get(&site) {
                        bindings
                            .entry(name.into())
                            .or_default()
                            .extend(previous.iter().cloned());
                    }
                }
            }
            for (i, actual) in &values {
                if let Some(param) = f.params.get(*i) {
                    bindings.insert(param.name.text.clone(), actual.clone());
                }
            }
            let input = Invocation { symbol, bindings };
            // Bound the number of different callback combinations separately
            // from generic instance growth. Widen only callback inputs.
            let target = if self.solver.inputs.len() >= MAX_INVOCATIONS
                && !self.solver.indices.contains_key(&input)
            {
                self.summary.unknown.insert(e.span);
                self.solver.open(&input.symbol)
            } else {
                self.solver.request(input)
            };
            self.summary.calls.insert((e.span, target));
            if let Some(origin) = origin {
                self.summary
                    .origins
                    .entry((e.span, target))
                    .or_insert(origin);
            }
            let returns_callback = self.callback(e);
            if returns_callback || !self.solver.writable.is_empty() {
                let state = &mut self.solver.states[target];
                state.callers.insert(self.id);
                if returns_callback {
                    returned.extend(state.returned.iter().cloned());
                }
                for (&site, writes) in &state.writes {
                    let local = args
                        .iter()
                        .filter_map(|a| self.solver.facts.captures.get(&a.expr.span))
                        .flatten()
                        .find(|c| c.name.span == site);
                    if let Some(capture) = local {
                        self.locals
                            .entry(capture.name.text.clone())
                            .or_default()
                            .extend(writes.iter().cloned());
                    } else {
                        self.summary
                            .writes
                            .entry(site)
                            .or_default()
                            .extend(writes.iter().cloned());
                    }
                }
            }
        }
        returned
    }

    fn expr(&mut self, e: &Expr) -> Targets {
        use ExprKind::*;
        let facts = self.solver.facts;
        if let Some(symbol) = facts.function_values.get(&e.span) {
            let mut bindings = Bindings::new();
            for c in facts.captures.get(&e.span).into_iter().flatten() {
                if matches!(c.ty, Ty::Function(_)) {
                    let values = self
                        .locals
                        .get(&c.name.text)
                        .cloned()
                        .unwrap_or_else(|| Targets::from([Target::Unknown]));
                    bindings.insert(c.name.text.clone(), values);
                }
            }
            self.summary.addresses.insert((e.span, symbol.clone()));
            return Targets::from([Target::Known(symbol.clone(), bindings, Some(e.span))]);
        }
        match &e.kind {
            Name(n) if self.callback(e) => {
                return self
                    .locals
                    .get(&n.text)
                    .cloned()
                    .unwrap_or_else(|| Targets::from([Target::Unknown]));
            }
            Call(callee, args) => return self.invoke(e, callee, args),
            Try(inner, _) | Move(inner) => return self.expr(inner),
            Match(subject, arms) => return self.arms(subject, arms, Self::expr),
            Block(body) => {
                let mut exits = self.locals.clone();
                for set in exits.values_mut() {
                    set.clear();
                }
                self.yields.push((Targets::new(), exits));
                self.block(body);
                let (values, exits) = self.yields.pop().unwrap();
                self.locals = exits;
                return values;
            }
            Member(x, _)
            | OptionalMember(x, _)
            | Generic(x, _)
            | FromEnd(x)
            | Unary(_, x)
            | Spread(x) => {
                self.expr(x);
            }
            Binary(BinOp::And | BinOp::Or | BinOp::Coalesce, x, y) => {
                self.expr(x);
                let saved = self.locals.clone();
                self.expr(y);
                join(&mut self.locals, &saved);
            }
            Pair(x, y) | Binary(_, x, y) | Index(x, y) => {
                self.expr(x);
                self.expr(y);
            }
            Slice(base, start, end) => {
                self.expr(base);
                for item in start.iter().chain(end) {
                    self.expr(item);
                }
            }
            With(base, fields) => {
                self.expr(base);
                for (_, field) in fields {
                    self.expr(field);
                }
            }
            Shared(_, args) | SharedGeneric(_, _, args) => {
                for a in args {
                    self.expr(&a.expr);
                }
            }
            List(items) | Collection(_, _, items) | Interpolate(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            Lambda(_) | Name(_) | Error | Int(_) | Bool(_) | String(_) | Char(_) | Byte(_)
            | Null => {}
        }
        Targets::new()
    }
}
