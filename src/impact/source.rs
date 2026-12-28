//! Source-level evidence survives a failed type check.
use lite::{analysis::Analysis, ast::*, workspace::Snapshot};
use serde_json::{Value, json};

fn at(s: &Snapshot, span: Span, mut row: Value) -> Value {
    let f = &s.files[span.file];
    row["site"] = s.location(span);
    row["module"] = json!(f.module);
    row["targets"] = json!(f.targets);
    row
}

pub(super) fn members(a: &Analysis) -> Vec<Value> {
    a.snapshot
        .files
        .iter()
        .map(|f| {
            json!({
                "site":{"file":f.path},"module":f.module,"targets":f.targets,"invalid":f.invalid
            })
        })
        .collect()
}

pub(super) fn imports(a: &Analysis) -> Vec<Value> {
    a.index
        .imports
        .iter()
        .map(|i| {
            at(
                &a.snapshot,
                i.span,
                json!({
                    "path":i.path,"alias":i.alias,"state":i.state
                }),
            )
        })
        .collect()
}

pub(super) fn declarations(a: &Analysis) -> Vec<Value> {
    a.index
        .symbols
        .iter()
        .map(|d| {
            at(
                &a.snapshot,
                d.span,
                json!({
                    "name":d.name,"kind":d.kind,"qualified":d.qualified,"public":d.public
                }),
            )
        })
        .collect()
}

pub(super) fn bindings(a: &Analysis) -> Vec<Value> {
    let s = &a.snapshot;
    a.index.uses.iter().map(|u|{
        let definition=u.definition.map(|i|{
            let d=&a.index.symbols[i];
            let mut loc=s.location(d.span);
            loc["qualified"]=json!(d.qualified);
            loc["kind"]=json!(d.kind);
            loc
        });
        at(s,u.span,json!({
            "name":u.name,"role":u.role,"state":u.state,"reason":u.reason,"definition":definition,
            "builtin":u.builtin,"owner":u.owner.map(|i|s.location(a.index.symbols[i].span))
        }))
    }).collect()
}

fn names(values: &[Name]) -> Vec<&str> {
    values.iter().map(|n| n.text.as_str()).collect()
}

pub(super) fn interface_name(bound: &InterfaceRef) -> String {
    if bound.args.is_empty() {
        return bound.text.clone();
    }
    Ty::Generic(
        bound.text.clone(),
        bound.args.iter().map(|t| t.ty.clone()).collect(),
    )
    .to_string()
}

fn constraints(bounds: &[Constraint]) -> Vec<Value> {
    bounds
        .iter()
        .map(|b| json!({"parameter":b.parameter.text,"bounds":b.bounds.iter().map(interface_name).collect::<Vec<_>>()}))
        .collect()
}

pub(super) fn mode(m: Mode) -> &'static str {
    match m {
        Mode::Read => "read",
        Mode::Mut => "mut",
        Mode::Move => "move",
    }
}

fn signature(f: &Function) -> Value {
    json!({"name":f.name.text,"public":f.public,
        "type_parameters":names(&f.type_params),"borrow":names(&f.borrowed),"constraints":constraints(&f.constraints),
        "params":f.params.iter().map(|p|json!({"name":p.name.text,"type":p.ty.ty.to_string(),"mode":mode(p.mode)})).collect::<Vec<_>>(),
        "complete":f.error_params.is_empty(),"return_type":f.ret.ty.to_string(),
        "throws":f.throws.as_ref().map(|t|t.ty.to_string())
    })
}

pub(super) fn contracts(a: &Analysis) -> Vec<Value> {
    let s = &a.snapshot;
    let mut rows = vec![];
    for f in &s.files {
        let p = &f.tree;
        for t in &p.types {
            rows.push(at(s,t.name.span,json!({
                "kind":"type","name":t.name.text,"public":t.public,"mutable":t.mutable,
                "unique":t.unique,"key":t.key,"constructible":t.public && t.constructor.is_some(),
                "public_constructor":t.constructor.is_some(),"implements":t.implements.iter().map(interface_name).collect::<Vec<_>>(),
                "type_parameters":names(&t.type_params),"constraints":constraints(&t.constraints),
                "fields":t.fields.iter().map(|field|json!({
                    "name":field.name.text,"type":field.ty.ty.to_string(),"public":field.public,
                    "mutable":field.mutable
                })).collect::<Vec<_>>()
            })));
        }
        for e in &p.enums {
            rows.push(at(s,e.name.span,json!({
                "kind":"enum","name":e.name.text,"public":e.public,"key":e.key,
                "type_parameters":names(&e.type_params),"constraints":constraints(&e.constraints),
                "variants":e.variants.iter().map(|v|json!({
                    "name":v.name.text,"payload":v.payload.as_ref().map(|p|p.ty.to_string())
                })).collect::<Vec<_>>()
            })));
        }
        for interface in &p.interfaces {
            rows.push(at(s,interface.name.span,json!({"kind":"interface","name":interface.name.text,
                "type_parameters":names(&interface.type_params),"constraints":constraints(&interface.constraints),
                "public":interface.public,"members":interface.methods.iter().map(|m|&m.name.text).collect::<Vec<_>>()
            })));
        }
        for (owner, is_interface, methods) in p
            .types
            .iter()
            .map(|t| (&t.name, false, &t.methods))
            .chain(p.interfaces.iter().map(|i| (&i.name, true, &i.methods)))
        {
            for m in methods {
                let mut value = signature(m);
                value["kind"] = json!("method");
                value["owner"] = json!(owner.text);
                value["public"] = json!(m.public || is_interface);
                value["receiver"] = json!(if m.mutable { "mut" } else { "read" });
                rows.push(at(s, m.name.span, value));
            }
        }
        for function in &p.functions {
            let mut value = signature(function);
            value["kind"] = json!("function");
            rows.push(at(s, function.name.span, value));
        }
    }
    rows
}

pub(super) fn calls(a: &Analysis) -> Vec<Value> {
    let s = &a.snapshot;
    let mut rows = vec![];
    let mut visitor = Calls(
        |e: &Expr, args: &[Arg], handling: &str, mapping: Option<&str>| {
            let callee = match &e.kind {
                ExprKind::Call(c, _) => s.text(c.span),
                ExprKind::Shared(n, _) | ExprKind::SharedGeneric(n, _, _) => &n.text,
                _ => unreachable!(),
            };
            rows.push(at(
                s,
                e.span,
                json!({"callee":callee,
                    "argument_modes":args.iter().map(|arg|mode(arg.mode)).collect::<Vec<_>>(),
                    "handling":handling,"error_mapping":mapping,
                    "shared":!matches!(e.kind,ExprKind::Call(..))
                }),
            ));
        },
    );
    visitor.walk(s);
    rows
}

// A receiver can itself contain calls. Look up the exact member token of
// each call rather than scanning for a matching name in its entire subtree.
pub(super) fn members_at_calls(s: &Snapshot) -> std::collections::BTreeMap<Span, Span> {
    let mut sites = std::collections::BTreeMap::new();
    Calls(|e: &Expr, _: &[Arg], _: &str, _: Option<&str>| {
        if let ExprKind::Call(c, _) = &e.kind {
            let base = match &c.kind {
                ExprKind::Generic(x, _) => x,
                _ => c,
            };
            if let ExprKind::Member(_, n) | ExprKind::OptionalMember(_, n) = &base.kind {
                sites.insert(e.span, n.span);
            }
        }
    })
    .walk(s);
    sites
}

struct Calls<F>(F);

impl<F: FnMut(&Expr, &[Arg], &str, Option<&str>)> Calls<F> {
    fn walk(&mut self, s: &Snapshot) {
        for f in &s.files {
            for function in f
                .tree
                .functions
                .iter()
                .chain(f.tree.types.iter().flat_map(|t| &t.methods))
            {
                self.block(&function.body);
            }
        }
    }

    fn block(&mut self, block: &Block) {
        use StmtKind::*;
        for stmt in block {
            match &stmt.kind {
                Foreach { source, body, .. }
                | While {
                    condition: source,
                    body,
                } => {
                    self.expr(source);
                    self.block(body);
                }
                Destructure { value, .. }
                | Bind { init: value, .. }
                | Yield(value)
                | Throw(value)
                | Expr(value)
                | Return(Some(value)) => self.expr(value),
                Match(e, arms) => {
                    self.visit(e, "match", None);
                    for arm in arms {
                        self.block(&arm.body);
                    }
                }
                Assign { target, value, .. } => {
                    self.expr(target);
                    self.expr(value);
                }
                If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(condition);
                    self.block(then_block);
                    self.block(else_block);
                }
                Block(b) => self.block(b),
                Break | Continue | Error | Return(None) => {}
            }
        }
    }

    fn expr(&mut self, e: &Expr) {
        self.visit(e, "none", None);
    }

    fn visit(&mut self, e: &Expr, handling: &str, mapping: Option<&str>) {
        use ExprKind::*;
        match &e.kind {
            Try(x, map) => self.visit(
                x,
                if map.is_some() { "map" } else { "propagate" },
                map.as_ref().map(|n| n.text.as_str()),
            ),
            Match(x, arms) => {
                self.visit(x, "match", None);
                for arm in arms {
                    self.expr(&arm.body);
                }
            }
            Call(_, args) | Shared(_, args) | SharedGeneric(_, _, args) => {
                if let Call(c, _) = &e.kind {
                    self.expr(c);
                }
                (self.0)(e, args, handling, mapping);
                for arg in args {
                    self.expr(&arg.expr);
                }
            }
            Lambda(lambda) => match &lambda.body {
                LambdaBody::Expr(value) => self.expr(value),
                LambdaBody::Block(block, _) => self.block(block),
            },
            Block(b) => self.block(b),
            Spread(x)
            | Move(x)
            | Generic(x, _)
            | OptionalMember(x, _)
            | FromEnd(x)
            | Unary(_, x)
            | Member(x, _) => self.expr(x),
            List(xs) | Interpolate(xs) | Collection(_, _, xs) => {
                for x in xs {
                    self.expr(x);
                }
            }
            Pair(x, y) | Index(x, y) | Binary(_, x, y) => {
                self.expr(x);
                self.expr(y);
            }
            Slice(x, lo, hi) => {
                self.expr(x);
                for v in lo.iter().chain(hi) {
                    self.expr(v);
                }
            }
            With(x, fields) => {
                self.expr(x);
                for (_, v) in fields {
                    self.expr(v);
                }
            }
            Error | Byte(_) | Char(_) | Int(_) | Bool(_) | String(_) | Null | Name(_) => {}
        }
    }
}
