//! Follow function-valued expressions using the seed's declaration bindings.
//! Evaluation here tracks target sets only. It never type-checks a second time.
use super::*;

struct Walk<'g, 'v, 'a> {
    g: &'g mut Graph<'v, 'a>,
    id: Id,
    params: Vec<Name>,
    args: Vec<Ty>,
    env: Env,
    state: State,
    yielded: Values,
    loop_exits: Env,
}

pub(super) fn evaluate(g: &mut Graph<'_, '_>, id: Id, input: Context) -> State {
    let node = &g.nodes[input.node];
    let Some(def) = node.def else {
        // Uncontextualized lambda. Its syntax establishes the address, but
        // calls inside such a body could not be checked.
        let blocked = g.view.analysis.types.bodies(g.view.target).any(|(_, b)| {
            b.declaration == node.instance.site && b.operands().any(|(id, _)| b.call(id).is_some())
        });
        return State {
            blocked,
            ..State::default()
        };
    };
    let mut walk = Walk {
        args: node.args.clone(),
        params: def.params().cloned().collect(),
        g,
        id,
        env: input.env,
        state: State::default(),
        yielded: Values::new(),
        loop_exits: Env::new(),
    };
    walk.block(&def.function.body);
    for c in walk
        .g
        .view
        .facts
        .captures
        .get(&def.function.name.span)
        .into_iter()
        .flatten()
    {
        if c.mode == Mode::Mut
            && let Some(values) = walk.env.get(&c.definition)
        {
            walk.state.writes.insert(c.definition, values.clone());
        }
    }
    walk.state
}

fn join(env: &mut Env, other: &Env) {
    for (&k, vs) in other {
        env.entry(k).or_default().extend(vs);
    }
}

impl Walk<'_, '_, '_> {
    fn specialize(&mut self, key: &str, site: Span) -> Option<Id> {
        let Some(args) = self.g.view.facts.type_args.get(&site) else {
            return self.g.register(key, vec![], None);
        };
        let callee = self.g.defs.get(key)?.function.name.span;
        let caller = self.g.nodes[self.g.contexts[self.id].node].instance.site;
        // Even if another source error stopped native planning, reject an
        // expanding cycle before cloning the next substitution. Constants
        // interrupt the dependency, and a permutation alone is finite.
        if !self.params.is_empty() && !self.g.view.errors.is_empty() {
            let mut added = vec![];
            for (i, arg) in args.iter().enumerate() {
                let wrapped = !matches!(arg, Ty::Param(_));
                if !bounded(arg, 1, &mut 16384, &mut |name| {
                    if let Some(j) = self.params.iter().position(|p| p.text == name) {
                        added.push(((callee, i), ((caller, j), wrapped)));
                    }
                }) {
                    return None;
                }
            }
            let dependencies = &mut self.g.parameters;
            added.retain(|&(to, edge)| dependencies.entry(to).or_default().insert(edge));
            for &(slot, edge) in &added {
                let mut pending = vec![edge];
                let mut seen = BTreeSet::new();
                while let Some((at, grows)) = pending.pop() {
                    if at == slot && grows {
                        for (to, edge) in &added {
                            dependencies.get_mut(to).unwrap().remove(edge);
                        }
                        return None;
                    }
                    if seen.insert((at, grows))
                        && let Some(sources) = dependencies.get(&at)
                    {
                        pending.extend(
                            sources
                                .iter()
                                .map(|&(source, nested)| (source, nested || grows)),
                        );
                    }
                }
            }
        }
        let actual = args
            .iter()
            .map(|t| t.substitute(&self.params, &self.args))
            .collect();
        self.g.register(key, actual, None)
    }

    fn take(&mut self, site: Span, lambda: bool) -> Values {
        let facts = self.g.view.facts;
        let node = if lambda {
            self.g.register(
                &lite::facts::lambda_name(site),
                self.args.clone(),
                Some(site),
            )
        } else if let Some(key) = facts.function_values.get(&site) {
            self.specialize(key, site)
        } else {
            return Values::new();
        };
        let Some(node) = node else {
            self.state.blocked = true;
            return Values::new();
        };
        let mut env = Env::new();
        for capture in facts.captures.get(&site).into_iter().flatten() {
            if let Some(values) = self.env.get(&capture.definition) {
                env.insert(capture.definition, values.clone());
            }
        }
        let Some(value) = self.g.address(Context { node, env }) else {
            self.state.blocked = true;
            return Values::from([Origin::Rejected]);
        };
        self.state.addresses.insert((site, value));
        Values::from([Origin::Function(value)])
    }

    fn invoke(
        &mut self,
        site: Span,
        kind: &'static str,
        mut target: Context,
        args: &[Values],
    ) -> Values {
        let Some(def) = self.g.nodes[target.node].def else {
            self.state.blocked = true;
            return Values::new();
        };
        // A second invocation of the same borrowed closure observes the
        // first invocation's writes, even inside a forwarding wrapper.
        for (place, values) in &mut target.env {
            if let Some(written) = self.state.writes.get(place) {
                values.extend(written);
            }
        }
        for (p, actual) in def.function.params.iter().zip(args) {
            if !actual.is_empty() {
                target.env.insert(p.name.span, actual.clone());
            }
        }
        let Some(callee) = self.g.enter(target, Origin::External) else {
            self.state.blocked = true;
            return Values::new();
        };
        self.state.calls.insert((site, kind, Some(callee)));
        self.g.dependents[callee].insert(self.id);
        let result = &self.g.states[callee];
        // Writable borrowed callbacks can run zero or many times. Forward
        // their updates through an intermediate borrowing wrapper as well.
        for (&k, vs) in &result.writes {
            if let Some(local) = self.env.get_mut(&k) {
                local.extend(vs);
            } else {
                self.state.writes.entry(k).or_default().extend(vs);
            }
        }
        result.returned.clone()
    }

    fn call(&mut self, site: Span, head: &Expr, actual: &[Arg]) -> Values {
        let facts = self.g.view.facts;
        let values = self.expr(head);
        let args: Vec<_> = actual.iter().map(|arg| self.expr(&arg.expr)).collect();
        if !self.g.view.valid_invocation(site) {
            self.state.blocked = true;
            if matches!(facts.types.get(&site), Some(Ty::Function(_))) {
                return Values::from([Origin::Rejected]);
            }
            return Values::new();
        }
        if facts.indirect.contains(&site) {
            let mut results = Values::new();
            if values.is_empty() || values.contains(&Origin::External) {
                self.state.calls.insert((site, "indirect", None));
            }
            for origin in values {
                match origin {
                    Origin::Function(id) => {
                        let value = self.g.values[id].clone();
                        results.extend(self.invoke(site, "indirect", value, &args));
                    }
                    Origin::Rejected => {
                        self.state.rejected.insert(site);
                    }
                    Origin::External | Origin::NoCaller => {}
                }
                if !matches!(origin, Origin::Function(_))
                    && matches!(facts.types.get(&site), Some(Ty::Function(_)))
                {
                    results.insert(origin);
                }
            }
            return results;
        }
        let (kind, node) = if let Some(dispatch) = facts.dispatch.get(&site) {
            let receiver = dispatch.receiver.substitute(&self.params, &self.args);
            let (owner, types) = match receiver {
                Ty::Named(name) => (name, vec![]),
                Ty::Generic(name, args) => (name, args),
                _ => {
                    self.state.blocked = true;
                    return Values::new();
                }
            };
            let key = format!("{owner}.{}", dispatch.method);
            // A matching spelling without an explicit implementation cannot
            // turn an unresolved requirement into a call.
            let explicit = self.g.view.records.get(owner.as_str()).is_some_and(|r| {
                let implemented = |name: &str| r.implements.iter().any(|i| i.name.text == name);
                let member = match &head.kind {
                    ExprKind::Member(_, n) | ExprKind::OptionalMember(_, n) => n.span,
                    _ => return false,
                };
                // The checked substitutions establish the payload types.
                // Preserve all equivalent origins when verifying the receiver.
                implemented(&dispatch.interface)
                    && facts.contracts.get(&member).is_some_and(|origins| {
                        origins.iter().all(|origin| {
                            self.g.view.program.interfaces.iter().any(|i| {
                                i.methods.iter().any(|m| m.name.span == *origin)
                                    && implemented(&i.name.text)
                            })
                        })
                    })
            }) && self.g.defs.get(&key).is_some_and(|d| d.function.public);
            (
                "dispatch",
                if explicit {
                    self.g.register(&key, types, None)
                } else {
                    None
                },
            )
        } else if let Some(&key) = self.g.direct.get(&site) {
            ("direct", self.specialize(key, site))
        } else {
            // Builtins and constructors have no separately callable body.
            if matches!(&head.kind, ExprKind::Name(n) if n.text == "print")
                && facts
                    .io
                    .contains_key(&self.g.nodes[self.g.contexts[self.id].node].declaration)
            {
                self.state.stdout = true;
            }
            return Values::new();
        };
        match node {
            Some(node) => self.invoke(
                site,
                kind,
                Context {
                    node,
                    env: Env::new(),
                },
                &args,
            ),
            None => {
                self.state.blocked = true;
                Values::new()
            }
        }
    }

    fn branches<T>(
        &mut self,
        subject: &Expr,
        arms: &[Arm<T>],
        mut eval: impl FnMut(&mut Self, &T) -> Values,
    ) -> Values {
        let value = self.expr(subject);
        let before = self.env.clone();
        let mut joined = Env::new();
        let mut out = Values::new();
        for arm in arms {
            self.env.clone_from(&before);
            if !value.is_empty()
                && arm.pattern.text == "Ok"
                && let Some(name) = &arm.binding
            {
                self.env.insert(name.span, value.clone());
            }
            out.extend(eval(self, &arm.body));
            join(&mut joined, &self.env);
        }
        self.env = joined;
        out
    }

    fn block(&mut self, body: &Block) {
        use StmtKind::*;
        for stmt in body {
            match &stmt.kind {
                Bind { name, init, .. } => {
                    let value = self.expr(init);
                    if !value.is_empty() {
                        self.env.insert(name.span, value);
                    }
                }
                Assign { target, value, .. } => {
                    self.expr(target);
                    let next = self.expr(value);
                    if let ExprKind::Name(n) = &target.kind
                        && let Some(k) = self.g.view.resolved(n.span)
                        && (!next.is_empty() || self.env.contains_key(&k))
                    {
                        self.env.insert(k, next);
                    }
                }
                Expr(e) | Throw(e) | Destructure { value: e, .. } => {
                    self.expr(e);
                }
                Return(Some(e)) => {
                    let value = self.expr(e);
                    self.state.returned.extend(value);
                }
                Yield(e) => {
                    let value = self.expr(e);
                    self.yielded.extend(value);
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(condition);
                    let before = self.env.clone();
                    self.block(then_block);
                    let first = std::mem::replace(&mut self.env, before);
                    self.block(else_block);
                    join(&mut self.env, &first);
                }
                Match(subject, arms) => {
                    self.branches(subject, arms, |this, body| {
                        this.block(body);
                        Values::new()
                    });
                }
                Block(body) => self.block(body),
                While { condition, body }
                | Foreach {
                    source: condition,
                    body,
                    ..
                } => {
                    let outer = std::mem::take(&mut self.loop_exits);
                    loop {
                        let prior = self.env.clone();
                        let prior_writes = self.state.writes.clone();
                        self.expr(condition);
                        self.block(body);
                        join(&mut self.env, &prior);
                        join(&mut self.env, &self.loop_exits);
                        if prior == self.env && prior_writes == self.state.writes {
                            break;
                        }
                    }
                    self.loop_exits = outer;
                }
                Break | Continue => join(&mut self.loop_exits, &self.env),
                Return(None) | Error => {}
            }
        }
    }

    fn expr(&mut self, e: &Expr) -> Values {
        // A failed signature conversion cannot create a callable binding.
        // Preserve independently evaluated operations (including factories)
        // and any earlier successful address-taking expressions.
        let facts = self.g.view.facts;
        if let Some(Ty::Function(expected)) = facts.expected.get(&e.span) {
            let compatible = matches!(facts.types.get(&e.span), Some(Ty::Function(actual)) if expected.accepts(actual));
            if let ExprKind::Lambda(lambda) = &e.kind {
                // A lambda has its own source body even if the contextual
                // signature filled in by recovery differs from its syntax.
                let address = self.take(e.span, true);
                if compatible
                    && lambda
                        .params
                        .iter()
                        .map(|p| p.mode)
                        .eq(expected.params.iter().map(|(mode, _)| *mode))
                {
                    return address;
                }
                return Values::from([Origin::Rejected]);
            }
            if !compatible {
                if !facts.function_values.contains_key(&e.span) {
                    self.raw_expr(e);
                }
                return Values::from([Origin::Rejected]);
            }
        }
        self.raw_expr(e)
    }

    fn raw_expr(&mut self, e: &Expr) -> Values {
        use ExprKind::*;
        let site = e.span;
        if matches!(e.kind, Lambda(_)) || self.g.view.facts.function_values.contains_key(&site) {
            return self.take(site, matches!(e.kind, Lambda(_)));
        }
        match &e.kind {
            Call(head, args) => return self.call(site, head, args),
            Shared(_, args) | SharedGeneric(_, _, args) => {
                for arg in args {
                    self.expr(&arg.expr);
                }
                self.state.blocked |= !self.g.view.valid_invocation(site);
            }
            Name(n) => {
                if let Some(v) = self
                    .g
                    .view
                    .resolved(n.span)
                    .and_then(|at| self.env.get(&at))
                {
                    return v.clone();
                }
            }
            Block(body) => {
                let prior = std::mem::take(&mut self.yielded);
                self.block(body);
                return std::mem::replace(&mut self.yielded, prior);
            }
            Match(subject, arms) => return self.branches(subject, arms, Self::expr),
            Try(x, _) | Move(x) | Unary(_, x) => return self.expr(x),
            With(x, fields) => {
                self.expr(x);
                for (_, value) in fields {
                    self.expr(value);
                }
            }
            Slice(x, a, b) => {
                self.expr(x);
                for bound in a.iter().chain(b) {
                    self.expr(bound);
                }
            }
            Pair(a, b) | Index(a, b) | Binary(_, a, b) => {
                self.expr(a);
                self.expr(b);
            }
            List(items) | Collection(_, _, items) | Interpolate(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            Generic(x, _) | Member(x, _) | OptionalMember(x, _) | FromEnd(x) | Spread(x) => {
                self.expr(x);
            }
            Error | Lambda(_) | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null => {}
        }
        Values::new()
    }
}
