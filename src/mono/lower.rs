use super::*;

struct Body<'m, 'a> {
    symbol: String,
    planner: &'m mut Planner<'a>,
    params: &'a [Name],
    args: Vec<Ty>,
    context: u32,
    calls: HashMap<Span, String>,
}

impl Planner<'_> {
    pub(super) fn generate(&mut self, index: usize) -> Result<()> {
        let instance = &self.plan.instances[index];
        let decl = instance.declaration.clone();
        let args = instance.arguments.clone();
        let symbol = instance.symbol.clone();
        let def = self.functions[&decl];
        let params = def.params();
        let mut f = def.function.clone();
        f.type_params.clear();
        self.bind_type(&mut f.ret, params, &args)?;
        for p in &mut f.params {
            self.bind_type(&mut p.ty, params, &args)?;
        }
        if let Some(ty) = &mut f.throws {
            self.bind_type(ty, params, &args)?;
        }
        if let Some(sites) = self.facts.shared.get(&decl) {
            self.plan.facts.shared.insert(symbol.clone(), sites.clone());
        }
        if let Some(streams) = self.facts.io.get(&decl) {
            self.plan.facts.io.insert(symbol.clone(), streams.clone());
        }
        if let Some(effects) = self.facts.effects.get(&decl) {
            self.plan
                .facts
                .effects
                .insert(symbol.clone(), effects.clone());
        }
        let calls = self
            .facts
            .calls
            .get(&decl)
            .into_iter()
            .flatten()
            .map(|(name, span)| (*span, name.clone()))
            .collect();
        let mut body = Body {
            symbol: symbol.clone(),
            planner: self,
            params,
            args,
            context: index as u32 + 1,
            calls,
        };
        body.block(&mut f.body)?;
        if def.owner.is_some() {
            let (owner, _) = symbol.rsplit_once('.').unwrap();
            self.methods.entry(owner.to_owned()).or_default().push(f);
        } else {
            f.name.text = symbol;
            self.plan.program.functions.push(f);
        }
        Ok(())
    }
}

impl Body<'_, '_> {
    fn subst(&self, t: &Ty) -> Ty {
        t.substitute(self.params, &self.args)
    }

    fn concrete(&mut self, t: &Ty, site: Span) -> Result<Ty> {
        let raw = self.subst(t);
        budget(&raw, site)?;
        self.planner.lower_ty(&raw, site)
    }

    fn block(&mut self, block: &mut Block) -> Result<()> {
        use StmtKind::*;
        for s in block {
            match &mut s.kind {
                Destructure { ty, value, .. } => {
                    ty.ty = self.concrete(&ty.ty, ty.span)?;
                    self.expr(value)?;
                }
                Foreach { source, body, .. } => {
                    self.expr(source)?;
                    self.block(body)?;
                }
                Block(b) => self.block(b)?,
                Yield(e) | Throw(e) | Return(Some(e)) | Expr(e) | Bind { init: e, .. } => {
                    self.expr(e)?
                }
                Assign { target, value, .. } => {
                    self.expr(target)?;
                    self.expr(value)?;
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(condition)?;
                    self.block(then_block)?;
                    self.block(else_block)?;
                }
                While { condition, body } => {
                    self.expr(condition)?;
                    self.block(body)?;
                }
                Match(e, arms) => {
                    self.expr(e)?;
                    for arm in arms {
                        self.block(&mut arm.body)?;
                    }
                }
                Error | Return(None) | Continue | Break => {}
            }
        }
        Ok(())
    }

    fn expr(&mut self, e: &mut Expr) -> Result<()> {
        let origin = e.span;
        e.span.context = self.context;
        let facts = self.planner.facts;
        let ty = if let Some(open) = facts.types.get(&origin) {
            let value = self.concrete(open, origin)?;
            self.planner.plan.facts.types.insert(e.span, value.clone());
            value
        } else {
            Ty::Error
        };
        if let Some(err) = facts.throws.get(&origin) {
            let error = self.concrete(err, origin)?;
            self.planner.plan.facts.throws.insert(e.span, error);
        }
        match &mut e.kind {
            ExprKind::Call(callee, args) => {
                self.callee(callee, origin, &ty)?;
                self.arguments(args)?;
            }
            ExprKind::Shared(_, args) => self.arguments(args)?,
            ExprKind::SharedGeneric(n, ts, args) => {
                let concrete = Ty::Generic(
                    n.text.clone(),
                    ts.iter().map(|t| self.subst(&t.ty)).collect(),
                );
                n.text = self.planner.layout(&concrete, origin)?;
                self.arguments(args)?;
                e.kind = ExprKind::Shared(n.clone(), std::mem::take(args));
            }
            ExprKind::Try(call, _) => self.expr(call)?,
            ExprKind::Member(base, _)
                if !facts.types.contains_key(&base.span) && self.is_enum(&ty) =>
            {
                **base = static_type(&ty, base.span)?;
            }
            ExprKind::Member(base, _) | ExprKind::OptionalMember(base, _) => self.expr(base)?,
            ExprKind::Name(n)
                if n.text == "None" && matches!(&ty,Ty::Named(t) if t.starts_with("$Option$")) =>
            {
                e.kind = ExprKind::Member(Box::new(static_type(&ty, origin)?), n.clone());
            }
            ExprKind::Generic(_, args) => self.type_arguments(args)?,
            ExprKind::Collection(_, refs, items) => {
                self.type_arguments(refs)?;
                for item in items {
                    self.expr(item)?;
                }
            }
            ExprKind::List(items) | ExprKind::Interpolate(items) => {
                for item in items {
                    self.expr(item)?;
                }
            }
            ExprKind::Pair(x, y) | ExprKind::Binary(_, x, y) | ExprKind::Index(x, y) => {
                self.expr(x)?;
                self.expr(y)?;
            }
            ExprKind::Spread(x)
            | ExprKind::Unary(_, x)
            | ExprKind::FromEnd(x)
            | ExprKind::Move(x) => self.expr(x)?,
            ExprKind::Slice(base, start, end) => {
                self.expr(base)?;
                if let Some(x) = start {
                    self.expr(x)?;
                }
                if let Some(y) = end {
                    self.expr(y)?;
                }
            }
            ExprKind::Block(body) => self.block(body)?,
            ExprKind::Match(subject, arms) => {
                self.expr(subject)?;
                for arm in arms {
                    self.expr(&mut arm.body)?;
                }
            }
            ExprKind::With(base, fields) => {
                self.expr(base)?;
                for (_, value) in fields {
                    self.expr(value)?;
                }
            }
            ExprKind::Int(_)
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Char(_)
            | ExprKind::Byte(_)
            | ExprKind::Name(_)
            | ExprKind::Null
            | ExprKind::Error => {}
        }
        Ok(())
    }

    fn type_arguments(&mut self, args: &mut [TypeRef]) -> Result<()> {
        for t in args {
            t.ty = self.concrete(&t.ty, t.span)?;
        }
        Ok(())
    }

    fn arguments(&mut self, args: &mut [Arg]) -> Result<()> {
        for a in args {
            self.expr(&mut a.expr)?;
        }
        Ok(())
    }

    fn is_enum(&self, ty: &Ty) -> bool {
        if let Ty::Named(n) = ty {
            return n.starts_with("$Option$")
                || self.planner.enums.contains_key(n.as_str())
                || n.rsplit_once("$T")
                    .is_some_and(|(base, _)| self.planner.enums.contains_key(base));
        }
        false
    }

    fn callee(&mut self, callee: &mut Expr, origin: Span, ty: &Ty) -> Result<()> {
        // Only this concrete receiver contributes an edge. Other implementations
        // of the same interface must not bring in unrelated I/O or GC.
        if let Some(dispatch) = self.planner.facts.dispatch.get(&origin) {
            let target = self.subst(&dispatch.receiver);
            let (owner, args) = match target {
                Ty::Named(n) => (n, vec![]),
                Ty::Generic(n, args) => (n, args),
                _ => {
                    return Err(invalid(
                        origin,
                        format!("无法静态分派 {}.{}", target, dispatch.method),
                    ));
                }
            };
            let key = format!("{owner}.{}", dispatch.method);
            let symbol = self.planner.request(&key, args, origin)?;
            self.planner
                .plan
                .facts
                .calls
                .entry(self.symbol.clone())
                .or_default()
                .push((symbol, origin));
            if let ExprKind::Member(receiver, _) | ExprKind::OptionalMember(receiver, _) =
                &mut callee.kind
            {
                self.expr(receiver)?;
            }
            return Ok(());
        }
        if let Some(target) = self.calls.get(&origin) {
            let mut arguments = self
                .planner
                .facts
                .type_args
                .get(&origin)
                .map(|ts| ts.iter().map(|t| self.subst(t)).collect::<Vec<_>>())
                .unwrap_or_default();
            if arguments.is_empty()
                && let ExprKind::Member(receiver, _) | ExprKind::OptionalMember(receiver, _) =
                    &callee.kind
                && let Some(t) = self.planner.facts.types.get(&receiver.span)
            {
                let mut base = self.subst(t);
                if let Ty::Option(t) = base {
                    base = *t;
                }
                if let Ty::Generic(_, ts) = base {
                    arguments = ts;
                }
            }
            let symbol = self.planner.request(target, arguments, origin)?;
            self.planner
                .plan
                .facts
                .calls
                .entry(self.symbol.clone())
                .or_default()
                .push((symbol.clone(), origin));
            match &mut callee.kind {
                ExprKind::Member(receiver, _) | ExprKind::OptionalMember(receiver, _) => {
                    self.expr(receiver)?
                }
                _ => {
                    callee.kind = ExprKind::Name(Name {
                        text: symbol,
                        span: callee.span,
                    })
                }
            }
            return Ok(());
        }
        match &mut callee.kind {
            ExprKind::Name(n) if n.text == "Some" && self.is_enum(ty) => {
                callee.kind = ExprKind::Member(Box::new(static_type(ty, callee.span)?), n.clone());
            }
            ExprKind::Generic(_, args)
                if ty.table().is_some() || matches!(ty, Ty::List(_) | Ty::ListBuilder(_)) =>
            {
                self.type_arguments(args)?
            }
            ExprKind::Generic(..) => {
                *callee = static_type(ty, callee.span)?;
            }
            ExprKind::Member(base, _) | ExprKind::OptionalMember(base, _) => {
                if let ExprKind::Generic(_, ts) = &mut base.kind
                    && !self.is_enum(ty)
                {
                    self.type_arguments(ts)?;
                } else if self.planner.facts.types.contains_key(&base.span) {
                    self.expr(base)?;
                } else if self.is_enum(ty) {
                    **base = static_type(ty, base.span)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn static_type(ty: &Ty, mut span: Span) -> Result<Expr> {
    let Ty::Named(key) = ty else {
        return Err(invalid(span, format!("无法具体化类型 {ty}")));
    };
    span.context = u32::MAX;
    Ok(Expr {
        span,
        kind: ExprKind::Name(Name {
            text: key.clone(),
            span,
        }),
    })
}
