use super::*;
use crate::mono::Instance;
use types::known;

fn names(types: &[Ty]) -> Vec<String> {
    types.iter().map(ToString::to_string).collect()
}

fn receiver(e: &Expr) -> Option<&Expr> {
    match &e.kind {
        ExprKind::Member(base, _) | ExprKind::OptionalMember(base, _) => Some(base),
        ExprKind::Generic(inner, _) => receiver(inner),
        _ => None,
    }
}

fn applied(bound: &InterfaceRef, params: &[Name], args: &[Ty]) -> String {
    if bound.args.is_empty() {
        return display_name(&bound.text);
    }
    Ty::Generic(
        bound.text.clone(),
        bound
            .args
            .iter()
            .map(|r| r.ty.substitute(params, args))
            .collect(),
    )
    .to_string()
}

impl View<'_> {
    pub(super) fn call(
        &self,
        key: Span,
        c: &syntax::Call<'_>,
        out: &mut Value,
        evidence: &mut Vec<Value>,
        why: bool,
    ) {
        let site = c.span;
        let def = self.definition(key);
        let function = def.and_then(|s| self.function(s));
        let result = known(self.facts.types.get(&site));
        let receiver = receiver(c.target);
        let ty = receiver.and_then(|e| known(self.facts.types.get(&e.span)));
        let builtin = self.builtin(key);
        let name = self.a.snapshot.text(key);
        let member = if let Some(b) = builtin {
            b.to_owned()
        } else if let Some(t) = ty {
            format!("{t}.{name}")
        } else {
            name.to_owned()
        };
        let invalid = self.facts.invalid_calls.contains(&site)
            || self.errors.iter().any(|d| {
                contains(site, d.primary) && (d.code.starts_with("E02") || d.code == "E0604")
            });
        let status = if invalid {
            "error"
        } else if result.is_some() {
            "known"
        } else {
            "blocked"
        };
        let mut call =
            json!({"site":self.loc(site),"member":member,"status":status,"valid":status=="known"});
        if let Some(t) = result {
            call["result_type"] = json!(t.to_string());
        }
        if let Some(t) = ty {
            call["receiver_type"] = json!(t.to_string());
            if why && let Some(n) = receiver.and_then(syntax::callee) {
                self.initializer(n, evidence);
            }
        }
        if let Some(m) = self.facts.receiver_modes.get(&site) {
            call["receiver_mode"] = json!(mode(*m));
        }
        if let Some(t) = self.facts.throws.get(&site) {
            call["throws"] = json!(t.to_string());
            call["error_handling"] = json!(c.handling);
        }
        if let Some(s) = def {
            call["declaration"] = self.loc(s);
        } else if let Some(b) = builtin {
            call["declaration"] = json!({"builtin":b});
        }
        if let Some(contracts) = self.facts.contracts.get(&key) {
            let mut sites = contracts.clone();
            sites.sort_by_key(|s| order(self.a, *s));
            sites.dedup();
            call["contracts"] = Value::Array(
                sites
                    .into_iter()
                    .map(|site| {
                        let mut source = self.loc(site);
                        if let Some(id) = self.a.index.symbol_at(site) {
                            source["qualified"] = json!(self.a.index.symbols[id].qualified);
                        }
                        if let Some(Ty::Param(receiver)) = ty
                            && let Some(bound) = self.contract_bound(c.span, receiver, site)
                        {
                            source["interface"] = json!(context::bound(bound));
                            source["constraint"] = self.loc(bound.full_span);
                        }
                        source
                    })
                    .collect(),
            );
        }
        let types = self
            .facts
            .type_args
            .get(&site)
            .map_or(&[][..], Vec::as_slice);
        let owner = self
            .facts
            .owner_arity
            .get(&site)
            .copied()
            .unwrap_or(0)
            .min(types.len());
        let (owners, params) = types.split_at(owner);
        if !owners.is_empty() {
            call["owner_type_arguments"] = json!(names(owners));
        }
        if !params.is_empty() {
            let slot = if ty.is_some() {
                "method_type_arguments"
            } else {
                "function_type_arguments"
            };
            call[slot] = json!(names(params));
        }
        if let Some(f) = function {
            call["signature"] = json!({"params":f.params.iter().map(|p|json!({"mode":mode(p.mode),
                "type":p.ty.ty.to_string()})).collect::<Vec<_>>(),"return_type":f.ret.ty.to_string(),
                "throws":f.throws.as_ref().map(|t|t.ty.to_string())});
        }
        if self.facts.indirect.contains(&site) {
            call["indirect"] = json!(true);
            if let Some(Ty::Function(sig)) = self.facts.types.get(&c.target.span) {
                call["function_type"] = json!(sig.to_string());
            }
        }
        if why {
            // The inner call can itself be a value argument. Its receiver
            // and the outer parameter belong to different declarations.
            if self.selected.value() == site
                && let Some(expected) = known(self.facts.expected.get(&site))
                && let Some((outer, index)) = self.tree.calls.values().find_map(|outer| {
                    outer
                        .args
                        .iter()
                        .position(|a| a.expr.span == site)
                        .map(|index| (outer, index))
                })
            {
                let mut step = json!({"rule":"parameter_type","type":expected.to_string(),
                    "index":index,"site":self.loc(site),"call":self.loc(outer.span)});
                if let Some(formal) = syntax::callee(outer.target)
                    .and_then(|key| self.definition(key))
                    .and_then(|def| self.function(def))
                    .and_then(|f| f.params.get(index))
                {
                    step["declaration"] = self.loc(formal.ty.span);
                    step["mode"] = json!(mode(formal.mode));
                }
                evidence.push(step);
            }
            if let Some(t) = ty
                && builtin.is_some()
            {
                let pairs = match t {
                    Ty::List(t) | Ty::ListView(t) | Ty::ListBuilder(t) | Ty::Option(t) => {
                        vec![("T", t.as_ref())]
                    }
                    _ => match t.table() {
                        Some((k, Some(v), _)) => vec![("K", k), ("V", v)],
                        Some((k, None, _)) => vec![("T", k)],
                        _ => vec![],
                    },
                };
                for (n, t) in pairs {
                    evidence.push(
                        json!({"rule":"receiver_substitution","parameter":n,"type":t.to_string()}),
                    );
                }
            }
            if let Some(f) = function {
                self.generics(f, c, owners, params, evidence);
            }
            for (index, arg) in c.args.iter().enumerate() {
                let span = arg.expr.span;
                if let Some(t) = known(self.facts.expected.get(&span)) {
                    let mut item = json!({"rule":"parameter_type","index":index,"type":t.to_string(),
                        "site":self.loc(span),"mode":mode(arg.mode)});
                    if let Some(p) = function.and_then(|f| f.params.get(index)) {
                        item["declaration"] = self.loc(p.ty.span);
                        item["mode"] = json!(mode(p.mode));
                    }
                    if let Some(actual) = known(self.facts.types.get(&span)) {
                        item["actual"] = json!(actual.to_string());
                    }
                    evidence.push(item);
                }
            }
        }
        self.instances(site, out, why);
        out["call"] = call;
    }

    fn contract_bound(&self, call: Span, receiver: &str, method: Span) -> Option<&InterfaceRef> {
        let interface = self
            .program
            .interfaces
            .iter()
            .find(|i| i.methods.iter().any(|f| f.name.span == method))?;
        let owner = self.program.types.iter().find(|t| contains(t.span, call));
        let body = self
            .program
            .functions
            .iter()
            .chain(owner.into_iter().flat_map(|t| &t.methods))
            .find(|f| contains(f.span, call))?;
        body.constraints
            .iter()
            .chain(owner.into_iter().flat_map(|t| &t.constraints))
            .filter(|c| c.parameter.text == receiver)
            .flat_map(|c| &c.bounds)
            .find(|b| b.text == interface.name.text)
    }

    fn generics(
        &self,
        f: &Function,
        c: &syntax::Call<'_>,
        owners: &[Ty],
        params: &[Ty],
        evidence: &mut Vec<Value>,
    ) {
        let owner = self
            .program
            .types
            .iter()
            .find(|t| t.methods.iter().any(|m| m.name.span == f.name.span))
            .map(|t| t.type_params.as_slice())
            .or_else(|| {
                self.program
                    .interfaces
                    .iter()
                    .find(|t| t.methods.iter().any(|m| m.name.span == f.name.span))
                    .map(|t| t.type_params.as_slice())
            })
            .unwrap_or_default();
        for (param, t) in owner.iter().zip(owners) {
            evidence.push(
                json!({"rule":"receiver_substitution","parameter":param.text,
                "declaration":self.loc(param.span),"type":t.to_string()}),
            );
        }
        let explicit = match &c.target.kind {
            ExprKind::Generic(_, refs) => refs.as_slice(),
            _ => &[],
        };
        for (i, param) in f.type_params.iter().enumerate() {
            let mut row = json!({"rule":"type_parameter","parameter":param.text,"declaration":self.loc(param.span)});
            if let Some(t) = params.get(i) {
                row["type"] = json!(t.to_string());
            }
            if let Some(r) = explicit.get(i) {
                row["rule"] = json!("explicit_type_argument");
                row["site"] = self.loc(r.span);
            } else if self.problem.is_some_and(|d| {
                d.code == "E1002" && d.related_site("type_parameter") == Some(param.span)
            }) {
                row["rule"] = json!("missing_inference");
                row["insert_at"] = json!(c.target.span.end);
            }
            evidence.push(row);
        }
        if explicit.is_empty() && !f.type_params.is_empty() {
            for (index, (p, arg)) in f.params.iter().zip(c.args).enumerate() {
                let span = arg.expr.span;
                let Some(actual) = known(self.facts.types.get(&span)) else {
                    continue;
                };
                if matches!(&arg.expr.kind,ExprKind::Name(n) if n.text=="None")
                    || matches!(&arg.expr.kind,ExprKind::List(v) if v.is_empty())
                    || matches!(arg.expr.kind, ExprKind::Lambda(_))
                {
                    continue;
                }
                let mut inputs = vec![];
                contributions(&p.ty.ty, actual, &mut inputs);
                for (n, ty) in inputs {
                    if !f.type_params.iter().any(|p| p.text == n) {
                        continue;
                    }
                    let mut row = self.loc(span);
                    row["rule"] = json!("argument_inference");
                    row["parameter"] = json!(n);
                    row["index"] = json!(index);
                    row["type"] = json!(ty.to_string());
                    evidence.push(row);
                }
            }
        }
        let formals = owner
            .iter()
            .chain(&f.type_params)
            .cloned()
            .collect::<Vec<_>>();
        let values = owners.iter().chain(params).cloned().collect::<Vec<_>>();
        for clause in &f.constraints {
            let ty = Ty::Param(clause.parameter.text.clone()).substitute(&formals, &values);
            for bound in &clause.bounds {
                let required = applied(bound, &formals, &values);
                let mut row = json!({"rule":"constraint","parameter":clause.parameter.text,"type":ty.to_string(),
                    "required":required,"site":self.loc(bound.full_span)});
                if let Ty::Generic(name, _) | Ty::Named(name) = &ty
                    && let Some(record) = self.program.types.iter().find(|t| &t.name.text == name)
                {
                    let args = match &ty {
                        Ty::Generic(_, a) => a.as_slice(),
                        _ => &[],
                    };
                    row["implements"] = json!(record.implements.iter().map(|b|json!({
                        "interface":applied(b,&record.type_params,args),"site":self.loc(b.full_span)
                    })).collect::<Vec<_>>());
                }
                evidence.push(row);
            }
        }
    }

    fn instance(&self, i: &Instance) -> Value {
        let function = self
            .program
            .functions
            .iter()
            .find(|f| f.name.text == i.declaration)
            .or_else(|| {
                let (owner, name) = i.declaration.rsplit_once('.')?;
                self.program
                    .types
                    .iter()
                    .find(|t| t.name.text == owner)?
                    .methods
                    .iter()
                    .find(|f| f.name.text == name)
            });
        let mut item = json!({"owner_type_arguments":names(i.owner_arguments()),
            "function_type_arguments":names(i.function_arguments())});
        if let Some(f) = function {
            item["declaration"] = json!(display_name(&i.declaration));
            item["definition"] = self.loc(f.name.span);
        } else if let Some((&lambda, _)) = self
            .facts
            .lambdas
            .iter()
            .find(|(_, f)| f.name.text == i.declaration)
        {
            item["declaration"] = json!("lambda");
            item["definition"] = self.loc(lambda);
        } else {
            item["declaration"] = json!(display_name(&i.declaration));
        }
        item
    }

    // Source-level instances are separate from call edges. An ordinary
    // local in a generic body can have several types even with no call here.
    pub(super) fn specializations(
        &self,
        body: Span,
        actual: &Ty,
        expected: Option<&Ty>,
        out: &mut Value,
    ) {
        let Some(f) = self.function(body) else {
            return;
        };
        let owner = self
            .program
            .types
            .iter()
            .find(|t| t.methods.iter().any(|m| m.name.span == body));
        let params = owner
            .into_iter()
            .flat_map(|t| &t.type_params)
            .chain(&f.type_params)
            .cloned()
            .collect::<Vec<_>>();
        if params.is_empty() {
            return;
        }
        let Some(plan) = self.plan() else {
            return;
        };
        let name = owner.map_or_else(
            || f.name.text.clone(),
            |t| format!("{}.{}", t.name.text, f.name.text),
        );
        let mut rows = vec![];
        for instance in plan
            .instances
            .iter()
            .filter(|i| i.declaration == name && i.arguments.len() == params.len())
        {
            let mut row = self.instance(instance);
            row["actual"] = json!(actual.substitute(&params, &instance.arguments).to_string());
            if let Some(t) = expected {
                row["expected"] = json!(t.substitute(&params, &instance.arguments).to_string());
            }
            rows.push(row);
        }
        if !rows.is_empty() {
            out["specializations"] = Value::Array(rows);
        }
    }

    fn plan(&self) -> Option<&crate::mono::Plan> {
        self.a
            .checked
            .get(self.target)
            .map(|p| &p.native)
            .or_else(|| self.a.partial.get(self.target)?.native.as_ref())
    }

    fn instances(&self, site: Span, out: &mut Value, why: bool) {
        let Some(plan) = self.plan() else {
            return;
        };
        let mut edges = vec![];
        let mut dispatches = vec![];
        let find = |symbol: &str| plan.instances.iter().find(|i| i.symbol == symbol);
        for (caller, calls) in &plan.facts.calls {
            for (callee, origin) in calls {
                if Span::at(origin.file, origin.start, origin.end) != site {
                    continue;
                }
                let Some(dst) = find(callee) else {
                    continue;
                };
                let mut item = self.instance(dst);
                if let Some(src) = find(caller) {
                    item["caller"] = self.instance(src);
                }
                if let Some(summary) = &plan.summaries {
                    item["effects"] = json!(summary.effects(callee));
                    item["io"] = json!(summary.io(callee));
                    item["requires_gc"] = json!(summary.requires_gc(callee));
                    item["conditional_effects"] = json!(summary.conditional(callee));
                }
                if !edges.contains(&item) {
                    edges.push(item);
                }
                if !why {
                    continue;
                }
                // Show only the concrete constrained calls made by this
                // particular specialization, never all matching methods.
                for (real, inner) in plan.facts.calls.get(callee).into_iter().flatten() {
                    let source = Span::at(inner.file, inner.start, inner.end);
                    if let Some(dispatch) = self.facts.dispatch.get(&source)
                        && let Some(actual) = find(real)
                    {
                        let edge = json!({"site":self.loc(source),"method":dispatch.method,
                            "caller":self.instance(dst),"implementation":self.instance(actual)});
                        if !dispatches.contains(&edge) {
                            dispatches.push(edge);
                        }
                    }
                }
            }
        }
        if !edges.is_empty() {
            out["instances"] = Value::Array(edges);
        }
        if !dispatches.is_empty() {
            out["dispatches"] = Value::Array(dispatches);
        }
    }
}

// Pair already checked operands with their open parameter slots. No solving
// or conversion here: two incompatible inputs are equally valid evidence.
fn contributions<'a>(pattern: &'a Ty, actual: &'a Ty, inputs: &mut Vec<(&'a str, &'a Ty)>) {
    match (pattern, actual) {
        (Ty::Param(n), t) => inputs.push((n, t)),
        (Ty::Option(x), Ty::Option(y))
        | (Ty::List(x), Ty::List(y))
        | (Ty::ListBuilder(x), Ty::ListBuilder(y))
        | (Ty::ListView(x), Ty::ListView(y)) => contributions(x, y, inputs),
        (Ty::Generic(n, x), Ty::Generic(m, y)) if n == m => {
            for (a, b) in x.iter().zip(y) {
                contributions(a, b, inputs);
            }
        }
        (Ty::Function(a), Ty::Function(b)) if a.params.len() == b.params.len() => {
            for ((_, x), (_, y)) in a.params.iter().zip(&b.params) {
                contributions(x, y, inputs);
            }
            contributions(&a.ret, &b.ret, inputs);
            if let (Some(x), Some(y)) = (&a.throws, &b.throws) {
                contributions(x, y, inputs);
            }
        }
        _ => (),
    }
}
