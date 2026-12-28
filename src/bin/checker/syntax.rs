use super::*;

// Roles and source evaluation order belong to syntax. Do not run inference a
// second time or visit the synthetic function copy of a lambda.
#[derive(Default)]
pub(super) struct Syntax<'a> {
    expressions: Vec<(&'a Expr, &'static str)>,
    mutable: HashMap<Span, Mode>,
    pub(super) member_calls: HashMap<Span, Span>,
    pub(super) receivers: HashMap<Span, Span>,
}
impl<'a> Syntax<'a> {
    pub(super) fn collect(p: &'a Program, facts: &Facts) -> Self {
        let mut syntax = Self::default();
        for f in p
            .functions
            .iter()
            .chain(p.types.iter().flat_map(|t| &t.methods))
        {
            syntax.block(&f.body, facts);
        }
        syntax
    }
    fn block(&mut self, block: &'a Block, facts: &Facts) {
        use StmtKind::*;
        for stmt in block {
            match &stmt.kind {
                Bind {
                    name,
                    mutable,
                    init,
                    ..
                } => {
                    if *mutable {
                        self.mutable.insert(name.span, Mode::Mut);
                    }
                    self.expr(init, "initializer", facts);
                }
                Destructure { value, .. } => self.expr(value, "initializer", facts),
                Foreach { source, body, .. } => {
                    self.expr(source, "value", facts);
                    self.block(body, facts);
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(condition, "condition", facts);
                    self.block(then_block, facts);
                    self.block(else_block, facts);
                }
                While { condition, body } => {
                    self.expr(condition, "condition", facts);
                    self.block(body, facts);
                }
                Match(subject, arms) => {
                    self.expr(subject, "value", facts);
                    for arm in arms {
                        self.block(&arm.body, facts);
                    }
                }
                Assign { target, value, .. } => {
                    self.expr(target, "value", facts);
                    self.expr(value, "assignment", facts);
                }
                Return(Some(e)) => self.expr(e, "return", facts),
                Throw(e) | Yield(e) | Expr(e) => self.expr(e, "value", facts),
                Block(b) => self.block(b, facts),
                Break | Continue | Error | Return(None) => {}
            }
        }
    }
    fn expr(&mut self, e: &'a Expr, role: &'static str, facts: &Facts) {
        use ExprKind::*;
        self.expressions.push((e, role));
        match &e.kind {
            Lambda(l) => {
                for param in &l.params {
                    self.mutable.insert(param.name.span, param.mode);
                }
                match &l.body {
                    LambdaBody::Expr(x) => self.expr(x, "return", facts),
                    LambdaBody::Block(b, _) => self.block(b, facts),
                }
            }
            Call(callee, args) => {
                let target = match &callee.kind {
                    Generic(base, _) => base.as_ref(),
                    _ => callee,
                };
                match &target.kind {
                    Member(base, n) | OptionalMember(base, n) => {
                        self.member_calls.insert(n.span, e.span);
                        self.receiver(base, n, facts);
                    }
                    _ if facts.types.contains_key(&callee.span)
                        || !matches!(target.kind, Name(_)) =>
                    {
                        self.expr(callee, "receiver", facts)
                    }
                    _ => {}
                }
                self.args(args, facts);
            }
            Shared(_, args) | SharedGeneric(_, _, args) => self.args(args, facts),
            Member(base, n) | OptionalMember(base, n) => self.receiver(base, n, facts),
            Generic(..) => {}
            Collection(_, _, items) | List(items) => {
                for item in items {
                    self.expr(item, "argument", facts);
                }
            }
            Interpolate(items) => {
                for item in items {
                    self.expr(item, "value", facts);
                }
            }
            Block(b) => self.block(b, facts),
            Match(subject, arms) => {
                self.expr(subject, "value", facts);
                for arm in arms {
                    self.expr(&arm.body, "value", facts);
                }
            }
            With(base, fields) => {
                self.expr(base, "receiver", facts);
                for (_, value) in fields {
                    self.expr(value, "assignment", facts);
                }
            }
            Pair(a, b) => {
                self.expr(a, "argument", facts);
                self.expr(b, "argument", facts);
            }
            Binary(_, a, b) => {
                self.expr(a, "value", facts);
                self.expr(b, "value", facts);
            }
            Index(a, b) => {
                self.expr(a, "receiver", facts);
                self.expr(b, "argument", facts);
            }
            Slice(base, start, end) => {
                self.expr(base, "receiver", facts);
                for bound in start.iter().chain(end) {
                    self.expr(bound, "argument", facts);
                }
            }
            Move(a) | Unary(_, a) | Try(a, _) | FromEnd(a) | Spread(a) => {
                self.expr(a, "value", facts)
            }
            Error | Int(_) | Bool(_) | Byte(_) | Char(_) | String(_) | Null | Name(_) => {}
        }
    }
    fn receiver(&mut self, base: &'a Expr, member: &Name, facts: &Facts) {
        self.receivers.insert(member.span, base.span);
        if facts.types.contains_key(&base.span)
            || !matches!(base.kind, ExprKind::Name(_) | ExprKind::Generic(..))
        {
            self.expr(base, "receiver", facts);
        }
    }
    fn args(&mut self, args: &'a [Arg], facts: &Facts) {
        for arg in args {
            self.expr(&arg.expr, "argument", facts);
        }
    }
}

fn generics(row: &mut Value, params: &[Name], borrowed: &[Name]) {
    row["type_parameters"] = Value::Array(
        params
            .iter()
            .map(|p| {
                json!({
                    "name":p.text,"borrow":borrowed.iter().any(|n|n.text==p.text)
                })
            })
            .collect(),
    );
}

impl View<'_> {
    fn nominal(&self, key: &str) -> String {
        if self.s.request.project
            && !key.contains('$')
            && (self
                .records
                .get(key)
                .is_some_and(|t| t.name.span.file != FileId::MAX)
                || self
                    .program
                    .enums
                    .iter()
                    .any(|t| t.name.text == key && t.name.span.file != FileId::MAX)
                || self.program.interfaces.iter().any(|t| t.name.text == key))
        {
            format!("{}.{}", self.s.targets[self.target], key)
        } else {
            display_name(key)
        }
    }

    pub(super) fn applied(&self, key: &str, args: &[Ty]) -> String {
        let name = self.nominal(key);
        if args.is_empty() {
            name
        } else {
            format!("{name}<{}>", self.types(args).join(", "))
        }
    }

    pub(super) fn types(&self, args: &[Ty]) -> Vec<String> {
        args.iter().map(|ty| self.ty(ty)).collect()
    }
    pub(super) fn ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Error => String::new(),
            Ty::Named(name) => self.nominal(name),
            Ty::Generic(name, args) => self.applied(name, args),
            Ty::Option(t) => format!("Option<{}>", self.ty(t)),
            Ty::List(t) => format!("List<{}>", self.ty(t)),
            Ty::ListView(t) => format!("ListView<{}>", self.ty(t)),
            Ty::ListBuilder(t) => format!("ListBuilder<{}>", self.ty(t)),
            Ty::Shared(t, opt) => format!(
                "Shared<{}>{}",
                self.applied(&t.name, &t.args),
                if *opt { "?" } else { "" }
            ),
            Ty::Function(sig) => sig.map(|t| Ty::Param(self.ty(t))).to_string(),
            _ => ty.to_string(),
        }
    }
    pub(super) fn optional(&self, ty: Option<&Ty>) -> String {
        ty.map(|t| self.ty(t)).unwrap_or_default()
    }

    fn bound(&self, b: &InterfaceRef) -> String {
        self.applied(
            &b.text,
            &b.args.iter().map(|t| t.ty.clone()).collect::<Vec<_>>(),
        )
    }
    fn constraints(&self, clauses: &[Constraint]) -> Value {
        Value::Array(
            clauses
                .iter()
                .flat_map(|c| {
                    c.bounds
                        .iter()
                        .map(|bound| json!(format!("{}:{}", c.parameter.text, self.bound(bound))))
                })
                .collect(),
        )
    }
    fn nominal_row(&self, name: &Name, params: &[Name], constraints: &[Constraint]) -> Value {
        let args = params
            .iter()
            .map(|p| Ty::Param(p.text.clone()))
            .collect::<Vec<_>>();
        let mut row = json!({"type":self.applied(&name.text,&args),"constraints":self.constraints(constraints)});
        generics(&mut row, params, &[]);
        row
    }
    pub(super) fn declarations(&self, index: &Index, rows: &mut Rows) {
        let mut fields = HashMap::new();
        for d in &self.program.types {
            let mut row = self.nominal_row(&d.name, &d.type_params, &d.constraints);
            row["implements"] = json!(
                d.implements
                    .iter()
                    .map(|b| self.bound(b))
                    .collect::<Vec<_>>()
            );
            row["mode"] = json!(permission(d.mutable));
            fields.insert(d.name.span, row);
            for f in &d.fields {
                fields.insert(
                    f.name.span,
                    json!({"type":self.ty(&f.ty.ty),"mode":permission(f.mutable)}),
                );
            }
        }
        for d in &self.program.interfaces {
            fields.insert(
                d.name.span,
                self.nominal_row(&d.name, &d.type_params, &d.constraints),
            );
        }
        for d in &self.program.enums {
            let row = self.nominal_row(&d.name, &d.type_params, &d.constraints);
            for variant in &d.variants {
                fields.insert(
                    variant.name.span,
                    json!({"type":row["type"],
                    "payload":self.optional(variant.payload.as_ref().map(|t|&t.ty))}),
                );
            }
            fields.insert(d.name.span, row);
        }
        for f in self.functions.values() {
            let params = f
                .params
                .iter()
                .map(|p| {
                    let item = json!({"type":self.ty(&p.ty.ty),"mode":mode(p.mode)});
                    fields.insert(p.name.span, item.clone());
                    item
                })
                .collect::<Vec<_>>();
            let mut row = json!({"type":self.ty(&f.ret.ty),"mode":permission(f.mutable),"parameters":params,
                "constraints":self.constraints(&f.constraints),"throws":self.optional(f.throws.as_ref().map(|t|&t.ty))});
            generics(&mut row, &f.type_params, &f.borrowed);
            fields.insert(f.name.span, row);
        }
        for d in &index.symbols {
            if !self.symbols.contains_key(&d.span) {
                continue;
            }
            let mut data = fields.remove(&d.span).unwrap_or_else(|| json!({}));
            data["name"] = json!(d.name);
            data["kind"] = json!(d.kind);
            data["public"] = json!(d.public);
            if data["type"].is_null() {
                data["type"] = if d.kind == "type_parameter" {
                    json!(d.name)
                } else {
                    json!(self.optional(self.facts.locals.get(&d.span)))
                };
            }
            if data["mode"].is_null() {
                data["mode"] = json!(mode(
                    self.syntax
                        .mutable
                        .get(&d.span)
                        .copied()
                        .unwrap_or(Mode::Read)
                ));
            }
            rows.add("Declaration", d.span, data);
        }
    }

    pub(super) fn bodies(&self, rows: &mut Rows) {
        for (_, body) in self.analysis.types.bodies(self.target) {
            let lambda = body.parent.is_some();
            let span = if lambda { body.declaration } else { body.span };
            let declaration = if lambda {
                self.reference(span, "lambda")
            } else {
                self.definition(body.declaration)
            };
            let status = if self
                .errors
                .iter()
                .any(|d| d.code != "E0501" && contains(span, d.primary))
                || self.analysis.truncated
                    && body
                        .operands()
                        .any(|(_, v)| self.facts.invalid_conversions.contains(&v.site))
            {
                "error"
            } else if lambda && !self.facts.lambdas.contains_key(&span) {
                "unchecked"
            } else if body
                .operands()
                .any(|(_, v)| v.status == Status::Blocked || v.status == Status::Error)
            {
                "blocked"
            } else {
                "known"
            };
            rows.add(
                "Body",
                span,
                json!({"declaration":declaration,"status":status}),
            );
            for c in &body.captures {
                rows.add(
                    "Capture",
                    c.site,
                    json!({"lambda":self.s.location(span),
                    "declaration":self.definition(c.definition),"mode":mode(c.mode)}),
                );
            }
        }
    }
    pub(super) fn expressions(&self, rows: &mut Rows) {
        for &(expr, role) in &self.syntax.expressions {
            let site = expr.span;
            let (status, conversion) = self
                .operands
                .get(&site)
                .copied()
                .unwrap_or((Status::Unchecked, None));
            let actual = self.optional(self.facts.types.get(&site));
            // Short-circuit control flow checks each branch separately. Its
            // outer condition still consumes a Boolean.
            let expected = if role == "condition"
                && matches!(
                    expr.kind,
                    ExprKind::Binary(BinOp::And | BinOp::Or, ..) | ExprKind::Unary(UnOp::Not, _)
                )
                && self.facts.types.contains_key(&site)
            {
                self.ty(&Ty::Bool)
            } else {
                self.optional(self.facts.expected.get(&site))
            };
            let status = match status {
                Status::Known => "known",
                Status::Error => "error",
                Status::Blocked => "blocked",
                Status::Unchecked if self.errors.iter().any(|d| contains(site, d.primary)) => {
                    "error"
                }
                Status::Unchecked => "unchecked",
            };
            if matches!(
                expr.kind,
                ExprKind::Call(..) | ExprKind::Shared(..) | ExprKind::SharedGeneric(..)
            ) {
                self.call(expr, rows);
            }
            // Pair separators, spreads and from-end markers do not always
            // carry a value of their own.
            if status == "unchecked"
                && matches!(
                    expr.kind,
                    ExprKind::Pair(..) | ExprKind::Spread(_) | ExprKind::FromEnd(_)
                )
            {
                continue;
            }
            rows.add(
                "Expression",
                site,
                json!({"type":actual,"expected":expected,"role":role,"status":status}),
            );
            if status == "known"
                && let Some(conversion) = conversion
            {
                let kind = match conversion {
                    Conversion::NumericWidening => "numeric_widening",
                    Conversion::NullableHandle => "nullable_shared",
                    Conversion::BorrowFunction => "borrow",
                };
                rows.add(
                    "Conversion",
                    site,
                    json!({"role":role,"from":actual,"to":expected,"kind":kind}),
                );
            } else if status == "known"
                && !expected.is_empty()
                && actual == expected
                && match &expr.kind {
                    ExprKind::Name(n) => n.text == "None",
                    ExprKind::List(items) => items.is_empty(),
                    ExprKind::Lambda(_) => true,
                    _ => false,
                }
            {
                // The completed type belongs to Expression. There was no
                // independent input type before the context was supplied.
                rows.add(
                    "Conversion",
                    site,
                    json!({"role":role,"from":"","to":expected,"kind":"contextual"}),
                );
            }
        }
    }
}
