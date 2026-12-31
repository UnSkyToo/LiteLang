//! Lower checked open declarations into a finite, reachable native program.
//! Source syntax remains untouched for api and diagnostics. A generated copy
//! retains its file offsets but has a distinct facts context.
use crate::{ast::*, diag::Diagnostic, facts::Facts, project::Sources};
use std::collections::{BTreeSet, HashMap, VecDeque};

mod callbacks;
mod lower;

#[cfg(test)]
mod tests;

const MAX_INSTANCES: usize = 4096;
const MAX_TYPE_DEPTH: usize = 64;
const MAX_TYPE_NODES: usize = 16384;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

/// Index in one plan. The declaration and semantic arguments, never this
/// number or a generated symbol, identify an instance across analyses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InstanceId(pub usize);

#[derive(Debug)]
pub struct Instance {
    pub id: InstanceId,
    pub declaration: String,
    pub symbol: String,
    pub owner_arity: usize,
    pub arguments: Vec<Ty>,
    pub site: Span,
}

impl Instance {
    pub fn owner_arguments(&self) -> &[Ty] {
        &self.arguments[..self.owner_arity]
    }

    pub fn function_arguments(&self) -> &[Ty] {
        &self.arguments[self.owner_arity..]
    }
}

#[derive(Debug, Default)]
pub struct Plan {
    pub program: Program,
    pub facts: Facts,
    /// Symbols needed by the backend, including bodies used only as values.
    pub reachable: BTreeSet<String>,
    pub instances: Vec<Instance>,
    /// The execution graph does not include address-taking edges.
    pub addresses: std::collections::BTreeMap<String, Vec<(String, Span)>>,
    pub(crate) summaries: Option<crate::graph::Dependencies>,
}

impl Plan {
    pub fn link_io(&self) -> bool {
        self.facts.io.values().any(|streams| !streams.is_empty())
    }

    pub fn manifest(&self, sources: &Sources) -> serde_json::Value {
        use serde_json::json;
        let fallback;
        let deps = match &self.summaries {
            Some(deps) => deps,
            None => {
                fallback = crate::graph::Dependencies::analyze(&self.facts);
                &fallback
            }
        };
        serde_json::Value::Array(self.instances.iter().map(|i| json!({
            "symbol":i.symbol, "declaration":display_name(&i.declaration),
            "type_arguments":i.arguments.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "owner_type_arguments":i.owner_arguments().iter().map(ToString::to_string).collect::<Vec<_>>(),
            "function_type_arguments":i.function_arguments().iter().map(ToString::to_string).collect::<Vec<_>>(),
            "called":deps.reachable.contains(&i.symbol),
            "conditional_effects":deps.conditional(&i.symbol),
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

impl Definition<'_> {
    fn owner_params(&self) -> &[Name] {
        self.owner.map_or(&[], |t| &t.type_params)
    }

    fn params(&self) -> impl Iterator<Item = &Name> {
        self.owner_params().iter().chain(&self.function.type_params)
    }
}

#[derive(PartialEq, Eq, Hash)]
struct InstanceKey {
    declaration: String,
    owner_arity: usize,
    arguments: Vec<Ty>,
}

struct Planner<'a> {
    facts: &'a Facts,
    functions: HashMap<String, Definition<'a>>,
    records: HashMap<&'a str, &'a TypeDecl>,
    enums: HashMap<&'a str, &'a EnumDecl>,
    option: EnumDecl,
    layouts: HashMap<Ty, String>,
    pending: VecDeque<(Ty, Span)>,
    names: HashMap<InstanceKey, InstanceId>,
    methods: HashMap<String, Vec<Function>>,
    plan: Plan,
}

fn invalid(site: Span, message: impl Into<String>) -> Box<Diagnostic> {
    Box::new(Diagnostic::new("E1003", site, message))
}

fn children(ty: &Ty) -> impl Iterator<Item = &Ty> {
    let fields: &[Ty] = match ty {
        Ty::Generic(_, args) | Ty::Shared(SharedTarget { args, .. }, _) => args,
        Ty::Option(t) | Ty::List(t) | Ty::ListBuilder(t) | Ty::ListView(t) => {
            std::slice::from_ref(t.as_ref())
        }
        _ => &[],
    };
    let signature = match ty {
        Ty::Function(sig) => Some(sig),
        _ => None,
    };
    fields.iter().chain(signature.into_iter().flat_map(|sig| {
        sig.params
            .iter()
            .map(|(_, t)| t)
            .chain(std::iter::once(&sig.ret))
            .chain(&sig.throws)
    }))
}

fn budget(ty: &Ty, at: Span) -> Result<()> {
    let mut stack = vec![(ty, 1)];
    let mut count = 0;
    while let Some((t, depth)) = stack.pop() {
        count += 1;
        if depth > MAX_TYPE_DEPTH || count > MAX_TYPE_NODES {
            return Err(invalid(at, "具体类型嵌套过深或展开后过大"));
        }
        stack.extend(children(t).map(|item| (item, depth + 1)));
    }
    Ok(())
}

impl<'a> Planner<'a> {
    // A reference such as Grow<List<T>> also instantiates its target when it
    // occurs in a value position, even if nobody ends up calling that value.
    // Use the innermost containing body, excluding the lambda declared at
    // the reference itself.
    fn address_edges(&self) -> std::collections::BTreeMap<&String, Vec<(String, Span)>> {
        let mut edges = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (&site, target) in &self.facts.function_values {
            if !self.facts.type_args.contains_key(&site) {
                continue;
            }
            let owner = self
                .functions
                .iter()
                .filter(|(_, d)| {
                    let span = d.function.span;
                    span.file == site.file
                        && span.start <= site.start
                        && site.end <= span.end
                        && span != site
                })
                .min_by_key(|(_, d)| d.function.span.end - d.function.span.start);
            if let Some((name, _)) = owner {
                edges.entry(name).or_default().push((target.clone(), site));
            }
        }
        for calls in edges.values_mut() {
            calls.sort_by_key(|(_, span)| *span);
        }
        edges
    }

    // A type parameter can pass through a recursion unchanged or be replaced
    // by a constant. Only cycles containing a wrapping edge force growth.
    fn validate_cycles(&self) -> Result<()> {
        type Vertex<'a> = (&'a str, usize);
        let mut edges = HashMap::<Vertex, Vec<(Vertex, Span)>>::new();
        let mut wraps = vec![];
        let addresses = self.address_edges();
        for (caller, calls) in self
            .facts
            .calls
            .iter()
            .chain(addresses.iter().map(|(&k, v)| (k, v)))
        {
            let Some(def) = self.functions.get(caller) else {
                continue;
            };
            if def.params().next().is_none() {
                continue;
            }
            for (callee, site) in calls {
                if let Some(types) = self.facts.type_args.get(site) {
                    for (to, ty) in types.iter().enumerate() {
                        let mut stack = vec![(ty, false)];
                        while let Some((arg, wrapped)) = stack.pop() {
                            if let Ty::Param(name) = arg
                                && let Some(from) = def.params().position(|p| &p.text == name)
                            {
                                let src = (caller.as_str(), from);
                                let dst = (callee.as_str(), to);
                                edges.entry(src).or_default().push((dst, *site));
                                if wrapped {
                                    wraps.push((src, dst, *site, ty));
                                }
                            }
                            stack.extend(children(arg).map(|t| (t, true)));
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
            Ty::Function(sig) => Ty::Function(Box::new(FnType {
                mode: sig.mode,
                params: sig
                    .params
                    .iter()
                    .map(|(mode, t)| Ok((*mode, self.lower_ty(t, site)?)))
                    .collect::<Result<_>>()?,
                ret: self.lower_ty(&sig.ret, site)?,
                throws: sig
                    .throws
                    .as_ref()
                    .map(|t| self.lower_ty(t, site))
                    .transpose()?,
            })),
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
        let Some(&def) = self.functions.get(name) else {
            return Err(invalid(
                site,
                format!("未找到调用目标 {}", display_name(name)),
            ));
        };
        let owner_arity = def.owner_params().len();
        let arity = owner_arity + def.function.type_params.len();
        if arity != args.len() {
            return Err(invalid(
                site,
                format!(
                    "{} 实例需要 {} 个类型实参，实际 {} 个",
                    display_name(name),
                    arity,
                    args.len()
                ),
            ));
        }
        for arg in &args {
            budget(arg, site)?;
        }
        // The checker has already resolved aliases and canonicalized Option,
        // lists and nominal declarations. Never key on rendered type text.
        let key = InstanceKey {
            declaration: name.to_owned(),
            owner_arity,
            arguments: args,
        };
        if let Some(id) = self.names.get(&key) {
            return Ok(self.plan.instances[id.0].symbol.clone());
        }
        if self.names.len() >= MAX_INSTANCES {
            return Err(invalid(site, "可达函数实例超过 4096 个"));
        }
        let id = InstanceId(self.plan.instances.len());
        let mut symbol = if let Some(owner) = def.owner {
            let ty = if owner_arity == 0 {
                Ty::Named(owner.name.text.clone())
            } else {
                Ty::Generic(
                    owner.name.text.clone(),
                    key.arguments[..owner_arity].to_vec(),
                )
            };
            format!("{}.{}", self.layout(&ty, site)?, def.function.name.text)
        } else {
            name.to_string()
        };
        if !def.function.type_params.is_empty() {
            symbol.push_str(&format!("$F{}", id.0));
        }
        self.plan.reachable.insert(symbol.clone());
        self.plan.instances.push(Instance {
            id,
            declaration: name.to_owned(),
            symbol: symbol.clone(),
            owner_arity,
            arguments: key.arguments.clone(),
            site,
        });
        self.names.insert(key, id);
        Ok(symbol)
    }
}

/// Index open definitions only. This phase does not request an instance,
/// lower a body or assign a concrete layout.
fn declarations<'a>(program: &'a Program, facts: &'a Facts) -> Planner<'a> {
    let mut functions = HashMap::new();
    for f in program.functions.iter().chain(facts.lambdas.values()) {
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
    let mut option = crate::parser::parse(include_str!("../tests/fixtures/v07/std/option.lite"))
        .expect("trusted Option syntax")
        .enums
        .remove(0);
    option.variants[0].payload.as_mut().unwrap().ty = Ty::Param(option.type_params[0].text.clone());
    Planner {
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
    }
}

pub(crate) fn check_growth(program: &Program, facts: &Facts) -> Result<()> {
    declarations(program, facts).validate_cycles()
}

pub fn prepare(program: &Program, facts: &Facts) -> Result<Plan> {
    let mut planner = declarations(program, facts);
    planner.validate_cycles()?;
    if program.allow_library {
        // Public wrappers with a closed signature have concrete callees even
        // in file-only API mode. Keep open declarations as contracts.
        if !facts.dispatch.is_empty()
            || !facts.indirect.is_empty()
            || !facts.function_values.is_empty()
        {
            for (name, site) in crate::graph::entry_points(program) {
                if planner.functions[&name].params().next().is_none() {
                    planner.request(&name, vec![], site)?;
                }
            }
        }
    } else {
        let entry = planner
            .functions
            .get("Main")
            .ok_or_else(|| invalid(Span::default(), "缺少 Main"))?;
        planner.request("Main", vec![], entry.function.name.span)?;
    }
    let mut index = 0;
    while index < planner.plan.instances.len() {
        planner.generate(index)?;
        index += 1;
    }
    planner.finish_layouts()?;
    callbacks::resolve(program, facts, &mut planner.plan);
    Ok(planner.plan)
}
