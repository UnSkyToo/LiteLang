//! Lower checked open declarations into a finite, reachable native program.
//! Source syntax remains untouched for api and diagnostics. A generated copy
//! retains its file offsets but has a distinct facts context.
use crate::{ast::*, diag::Diagnostic, facts::Facts, project::Sources};
use std::collections::{BTreeSet, HashMap, VecDeque};

mod lower;

const MAX_INSTANCES: usize = 4096;
const MAX_TYPE_DEPTH: usize = 64;
const MAX_TYPE_NODES: usize = 16384;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

#[derive(Debug)]
pub struct Instance {
    pub declaration: String,
    pub symbol: String,
    pub arguments: Vec<Ty>,
    pub site: Span,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub program: Program,
    pub facts: Facts,
    pub reachable: BTreeSet<String>,
    pub instances: Vec<Instance>,
}

impl Plan {
    pub fn manifest(&self, sources: &Sources) -> serde_json::Value {
        use serde_json::json;
        let deps = crate::graph::Dependencies::analyze(&self.facts);
        serde_json::Value::Array(self.instances.iter().map(|i| json!({
            "symbol":i.symbol, "declaration":display_name(&i.declaration),
            "type_arguments":i.arguments.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "io":deps.io(&i.symbol),"effects":deps.effects(&i.symbol),"requires_gc":deps.requires_gc(&i.symbol),
            "site":{"file":sources.files[i.site.file].path,"start":i.site.start,"end":i.site.end}
        })).collect())
    }
}

#[derive(Clone, Copy)]
struct Definition<'a> {
    owner: Option<&'a TypeDecl>,
    function: &'a Function,
}

impl<'a> Definition<'a> {
    fn params(&self) -> &'a [Name] {
        self.owner
            .map_or(&self.function.type_params, |t| &t.type_params)
    }
}

struct Planner<'a> {
    facts: &'a Facts,
    functions: HashMap<String, Definition<'a>>,
    records: HashMap<&'a str, &'a TypeDecl>,
    enums: HashMap<&'a str, &'a EnumDecl>,
    option: EnumDecl,
    layouts: HashMap<Ty, String>,
    pending: VecDeque<(Ty, Span)>,
    names: HashMap<(String, Vec<Ty>), String>,
    methods: HashMap<String, Vec<Function>>,
    plan: Plan,
}

fn invalid(site: Span, message: impl Into<String>) -> Box<Diagnostic> {
    Box::new(Diagnostic::new("E1003", site, message))
}

fn children(ty: &Ty) -> &[Ty] {
    match ty {
        Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _) => args,
        Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
            std::slice::from_ref(t.as_ref())
        }
        _ => &[],
    }
}

fn budget(ty: &Ty, at: Span) -> Result<()> {
    let mut stack = vec![(ty, 1)];
    let mut count = 0;
    while let Some((t, depth)) = stack.pop() {
        count += 1;
        if depth > MAX_TYPE_DEPTH || count > MAX_TYPE_NODES {
            return Err(invalid(at, "具体类型嵌套过深或展开后过大"));
        }
        stack.extend(children(t).iter().map(|item| (item, depth + 1)));
    }
    Ok(())
}

impl<'a> Planner<'a> {
    // A type parameter can pass through a recursion unchanged or be replaced
    // by a constant. Only cycles containing a wrapping edge force growth.
    fn validate_cycles(&self) -> Result<()> {
        type Vertex<'a> = (&'a str, usize);
        let mut edges = HashMap::<Vertex, Vec<(Vertex, Span)>>::new();
        let mut wraps = vec![];
        for (caller, calls) in &self.facts.calls {
            let Some(def) = self.functions.get(caller) else {
                continue;
            };
            if def.params().is_empty() {
                continue;
            }
            for (callee, site) in calls {
                if let Some(types) = self.facts.type_args.get(site) {
                    for (to, ty) in types.iter().enumerate() {
                        let mut stack = vec![(ty, false)];
                        while let Some((arg, wrapped)) = stack.pop() {
                            if let Ty::Param(name) = arg
                                && let Some(from) =
                                    def.params().iter().position(|p| &p.text == name)
                            {
                                let src = (caller.as_str(), from);
                                let dst = (callee.as_str(), to);
                                edges.entry(src).or_default().push((dst, *site));
                                if wrapped {
                                    wraps.push((src, dst, *site, ty));
                                }
                            }
                            stack.extend(children(arg).iter().map(|t| (t, true)));
                        }
                    }
                }
            }
        }
        for (src, dst, site, wrapped) in wraps {
            let mut prev = HashMap::from([(dst, (dst, site))]);
            let mut queue = VecDeque::from([dst]);
            while let Some(v) = queue.pop_front() {
                if v == src {
                    let mut chain = vec![display_name(src.0)];
                    let mut at = src;
                    let mut related = vec![];
                    while at != dst {
                        let (before, span) = prev[&at];
                        chain.push(display_name(before.0));
                        related.push((span, "instantiation".into()));
                        at = before;
                    }
                    chain.push(display_name(src.0));
                    chain.reverse();
                    let mut error = invalid(
                        site,
                        format!(
                            "泛型实例无限增长，参数扩张为 {wrapped}，调用链 {}",
                            chain.join(" → ")
                        ),
                    );
                    error.related = related;
                    return Err(error);
                }
                for &(next, edge) in edges.get(&v).into_iter().flatten() {
                    if let std::collections::hash_map::Entry::Vacant(entry) = prev.entry(next) {
                        entry.insert((v, edge));
                        queue.push_back(next);
                    }
                }
            }
        }
        Ok(())
    }

    fn layout(&mut self, ty: &Ty, at: Span) -> Result<String> {
        if let Some(name) = self.layouts.get(ty) {
            return Ok(name.clone());
        }
        if self.layouts.len() >= MAX_INSTANCES {
            return Err(invalid(at, "具体类型实例超过 4096 个"));
        }
        let n = self.layouts.len();
        let key = match ty {
            Ty::Named(name) => name.clone(),
            Ty::Generic(name, _) => format!("{name}$T{n}"),
            Ty::Option(_) => format!("$Option${n}"),
            _ => return Err(invalid(at, format!("类型 {ty} 缺少布局"))),
        };
        self.layouts.insert(ty.clone(), key.clone());
        self.pending.push_back((ty.clone(), at));
        Ok(key)
    }

    // Keep built-in list types recognizable to the storage backend. Everything
    // else uses exactly the same native representation as a non-generic type.
    fn lower_ty(&mut self, ty: &Ty, site: Span) -> Result<Ty> {
        Ok(match ty {
            Ty::Generic(name, args) if ty.table().is_some() => {
                let types = args
                    .iter()
                    .map(|t| self.lower_ty(t, site))
                    .collect::<Result<Vec<_>>>()?;
                let concrete = Ty::Generic(name.clone(), types);
                if args.len() == 2 && !self.plan.facts.table_pairs.contains_key(&concrete) {
                    let pair = Ty::Generic("KeyValuePair".into(), args.clone());
                    let element = Ty::Named(self.layout(&pair, site)?);
                    self.plan
                        .facts
                        .table_pairs
                        .insert(concrete.clone(), element);
                }
                concrete
            }
            Ty::Generic(..) | Ty::Named(_) | Ty::Option(_) => Ty::Named(self.layout(ty, site)?),
            Ty::List(t) => Ty::List(Box::new(self.lower_ty(t, site)?)),
            Ty::ListBuilder(t) => Ty::ListBuilder(Box::new(self.lower_ty(t, site)?)),
            Ty::ListView(t) => Ty::ListView(Box::new(self.lower_ty(t, site)?)),
            Ty::Shared(n, opt) => Ty::Shared(self.layout(&n.record(), site)?.as_str().into(), *opt),
            Ty::Param(_) | Ty::Error => return Err(invalid(site, format!("类型 {ty} 未具体化"))),
            t => t.clone(),
        })
    }

    fn bind_type(&mut self, r: &mut TypeRef, params: &[Name], args: &[Ty]) -> Result<()> {
        let concrete = r.ty.substitute(params, args);
        budget(&concrete, r.span)?;
        r.ty = self.lower_ty(&concrete, r.span)?;
        Ok(())
    }

    fn finish_layouts(&mut self) -> Result<()> {
        while let Some((ty, site)) = self.pending.pop_front() {
            let key = self.layouts[&ty].clone();
            let (base, args): (&str, &[Ty]) = match &ty {
                Ty::Named(name) => (name, &[]),
                Ty::Generic(name, ts) => (name, ts),
                Ty::Option(inner) => ("Option", std::slice::from_ref(inner.as_ref())),
                _ => unreachable!(),
            };
            if let Some(&record) = self.records.get(base) {
                let mut decl = TypeDecl {
                    key: record.key,
                    implements: vec![],
                    constraints: vec![],
                    name: Name {
                        text: key.clone(),
                        span: record.name.span,
                    },
                    public: record.public,
                    mutable: record.mutable,
                    unique: record.unique,
                    constructor: record.constructor,
                    type_params: vec![],
                    fields: record.fields.clone(),
                    methods: self.methods.remove(&key).unwrap_or_default(),
                    span: record.span,
                };
                for field in &mut decl.fields {
                    self.bind_type(&mut field.ty, &record.type_params, args)?;
                }
                self.plan.program.types.push(decl);
            } else {
                let mut decl = if base == "Option" {
                    self.option.clone()
                } else {
                    (*self.enums.get(base).ok_or_else(|| {
                        invalid(site, format!("未找到类型 {}", display_name(base)))
                    })?)
                    .clone()
                };
                decl.name.text = key;
                let params = std::mem::take(&mut decl.type_params);
                for v in &mut decl.variants {
                    if let Some(ref mut payload) = v.payload {
                        self.bind_type(payload, &params, args)?;
                    }
                }
                self.plan.program.enums.push(decl);
            }
        }
        Ok(())
    }

    fn request(&mut self, name: &str, args: Vec<Ty>, site: Span) -> Result<String> {
        let key = (name.to_owned(), args);
        if let Some(sym) = self.names.get(&key) {
            return Ok(sym.clone());
        }
        let Some(&def) = self.functions.get(name) else {
            return Err(invalid(
                site,
                format!("未找到调用目标 {}", display_name(name)),
            ));
        };
        if def.params().len() != key.1.len() {
            return Err(invalid(
                site,
                format!(
                    "{} 实例需要 {} 个类型实参，实际 {} 个",
                    display_name(name),
                    def.params().len(),
                    key.1.len()
                ),
            ));
        }
        if self.names.len() >= MAX_INSTANCES {
            return Err(invalid(site, "可达函数实例超过 4096 个"));
        }
        for arg in &key.1 {
            budget(arg, site)?
        }
        let symbol = if let Some(owner) = def.owner {
            let ty = if key.1.is_empty() {
                Ty::Named(owner.name.text.clone())
            } else {
                Ty::Generic(owner.name.text.clone(), key.1.clone())
            };
            format!("{}.{}", self.layout(&ty, site)?, def.function.name.text)
        } else if key.1.is_empty() {
            name.to_string()
        } else {
            format!("{name}$F{}", self.names.len())
        };
        self.plan.reachable.insert(symbol.clone());
        self.plan.instances.push(Instance {
            declaration: name.to_owned(),
            symbol: symbol.clone(),
            arguments: key.1.clone(),
            site,
        });
        self.names.insert(key, symbol.clone());
        Ok(symbol)
    }
}

pub fn prepare(program: &Program, facts: &Facts) -> Result<Plan> {
    let mut functions = HashMap::new();
    for f in &program.functions {
        functions.insert(
            f.name.text.clone(),
            Definition {
                owner: None,
                function: f,
            },
        );
    }
    for t in &program.types {
        for f in &t.methods {
            functions.insert(
                format!("{}.{}", t.name.text, f.name.text),
                Definition {
                    owner: Some(t),
                    function: f,
                },
            );
        }
    }
    let mut option = crate::parser::parse(include_str!("../std/option.lite"))
        .expect("trusted Option syntax")
        .enums
        .remove(0);
    option.variants[0].payload.as_mut().unwrap().ty = Ty::Param(option.type_params[0].text.clone());
    let mut planner = Planner {
        facts,
        functions,
        option,
        records: program
            .types
            .iter()
            .map(|d| (d.name.text.as_str(), d))
            .collect(),
        enums: program
            .enums
            .iter()
            .map(|d| (d.name.text.as_str(), d))
            .collect(),
        layouts: HashMap::new(),
        pending: VecDeque::new(),
        names: HashMap::new(),
        methods: HashMap::new(),
        plan: Plan::default(),
    };
    planner.validate_cycles()?;
    if !program.allow_library {
        let entry = planner
            .functions
            .get("Main")
            .ok_or_else(|| invalid(Span::default(), "缺少 Main"))?;
        planner.request("Main", vec![], entry.function.name.span)?;
        let mut index = 0;
        while index < planner.plan.instances.len() {
            planner.generate(index)?;
            index += 1;
        }
        planner.finish_layouts()?;
    }
    Ok(planner.plan)
}
