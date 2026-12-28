//! Resolve function values in the checked program, independently of lowering
//! the indirect call ABI. A summary is parameterized by the actual callback
//! sets. This keeps Invoke(Pure) separate from Invoke(Log) while emitting one
//! body for Invoke. Recursive calls reuse the same summary.
use super::*;
use crate::graph::{Dependencies, Step};
use std::collections::BTreeMap;

mod walk;

type Edges = BTreeMap<String, Vec<(String, Span)>>;
type Targets = BTreeSet<Target>;
type Bindings = BTreeMap<String, Targets>;
const MAX_INVOCATIONS: usize = 16_384;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
enum Target {
    Known(String, Bindings, Option<Span>),
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Invocation {
    symbol: String,
    bindings: Bindings,
}

#[derive(Default)]
struct Summary {
    returned: Targets,
    // A writable borrowed environment may replace a captured plain function.
    // Keys are capture sites, never names shared by unrelated activations.
    writes: BTreeMap<Span, Targets>,
    callers: BTreeSet<usize>,
    calls: BTreeSet<(Span, usize)>,
    origins: BTreeMap<(Span, usize), Span>,
    unknown: BTreeSet<Span>,
    conditional: BTreeSet<String>,
    addresses: BTreeSet<(Span, String)>,
}

struct Solver<'a> {
    facts: &'a Facts,
    functions: BTreeMap<String, &'a Function>,
    direct: HashMap<&'a str, HashMap<Span, &'a str>>,
    writable: HashMap<&'a str, BindingsBySite<'a>>,
    indices: HashMap<Invocation, usize>,
    inputs: Vec<Invocation>,
    states: Vec<Summary>,
    work: BTreeSet<usize>,
}

type BindingsBySite<'a> = BTreeMap<Span, &'a str>;

fn source(site: Span) -> Span {
    Span::at(site.file, site.start, site.end)
}

impl<'a> Solver<'a> {
    fn new(program: &'a Program, facts: &'a Facts) -> Self {
        let mut functions = BTreeMap::new();
        for f in program.functions.iter().chain(facts.lambdas.values()) {
            functions.insert(f.name.text.clone(), f);
        }
        for t in &program.types {
            for f in &t.methods {
                functions.insert(format!("{}.{}", t.name.text, f.name.text), f);
            }
        }
        let direct = facts
            .calls
            .iter()
            .map(|(name, calls)| {
                (
                    name.as_str(),
                    calls
                        .iter()
                        .map(|(callee, site)| (source(*site), callee.as_str()))
                        .collect(),
                )
            })
            .collect();
        let mut writable = HashMap::<&str, BindingsBySite>::new();
        for (site, captures) in &facts.captures {
            for capture in captures {
                if capture.mode == Mode::Mut && matches!(capture.ty, Ty::Function(_)) {
                    writable
                        .entry(&facts.function_values[site])
                        .or_default()
                        .insert(capture.name.span, &capture.name.text);
                }
            }
        }
        Self {
            facts,
            functions,
            direct,
            writable,
            indices: HashMap::new(),
            inputs: vec![],
            states: vec![],
            work: BTreeSet::new(),
        }
    }

    fn request(&mut self, input: Invocation) -> usize {
        if let Some(&id) = self.indices.get(&input) {
            return id;
        }
        let id = self.states.len();
        self.indices.insert(input.clone(), id);
        self.inputs.push(input);
        self.states.push(Summary::default());
        self.work.insert(id);
        id
    }

    fn open(&mut self, symbol: &str) -> usize {
        let bindings = self.functions[symbol]
            .params
            .iter()
            .filter(|p| matches!(p.ty.ty, Ty::Function(_)))
            .map(|p| (p.name.text.clone(), Targets::from([Target::Unknown])))
            .collect();
        self.request(Invocation {
            symbol: symbol.into(),
            bindings,
        })
    }

    fn solve(&mut self) {
        while let Some(id) = self.work.pop_first() {
            let Invocation { symbol, bindings } = self.inputs[id].clone();
            let f = self.functions[&symbol];
            let mut eval = walk::Eval::new(self, id, symbol, bindings);
            eval.block(&f.body);
            // Returns and writes can change a caller's data flow. External
            // effects propagate separately on the final invocation edges.
            let mut result = eval.summary;
            let old = &mut self.states[id];
            result.callers = std::mem::take(&mut old.callers);
            if old.returned != result.returned || old.writes != result.writes {
                self.work.extend(&result.callers);
            }
            *old = result;
        }
    }

    fn solve_all(&mut self) -> BTreeSet<usize> {
        let names: Vec<_> = self.functions.keys().cloned().collect();
        let entries = names.iter().map(|name| self.open(name)).collect();
        self.solve();
        entries
    }

    fn reachable(&self, roots: &[usize]) -> BTreeSet<usize> {
        let mut pending = roots.to_vec();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                pending.extend(self.states[id].calls.iter().map(|(_, target)| *target));
            }
        }
        seen
    }

    fn edges(&self, reached: &BTreeSet<usize>) -> Edges {
        let mut edges = Edges::new();
        for &id in reached {
            let caller = &self.inputs[id].symbol;
            for &(site, target) in &self.states[id].calls {
                edges
                    .entry(caller.clone())
                    .or_default()
                    .push((self.inputs[target].symbol.clone(), source(site)));
            }
        }
        for calls in edges.values_mut() {
            calls.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
            calls.dedup();
        }
        edges
    }

    fn blocked(&self) -> Vec<Option<Span>> {
        let mut callers = vec![vec![]; self.states.len()];
        let mut sites = vec![None; self.states.len()];
        let mut pending = VecDeque::new();
        for (id, state) in self.states.iter().enumerate() {
            for &(_, target) in &state.calls {
                callers[target].push(id);
            }
            if let Some(site) = state.unknown.first() {
                sites[id] = Some(source(*site));
                pending.push_back(id);
            }
        }
        while let Some(id) = pending.pop_front() {
            for &caller in &callers[id] {
                if sites[caller].is_none() {
                    sites[caller] = sites[id];
                    pending.push_back(caller);
                }
            }
        }
        sites
    }

    // Use context names only inside this temporary graph. The resulting
    // witness and instance edges refer to real symbols and source positions.
    fn summarize(&self, result: &mut Dependencies, selected: &BTreeSet<usize>) {
        let mut graph = Facts::default();
        let mut address = Facts::default();
        let mut aliases = HashMap::new();
        let mut indirect = BTreeMap::new();
        let mut taken = BTreeSet::new();
        for (id, input) in self.inputs.iter().enumerate() {
            let key = id.to_string();
            let symbol = &input.symbol;
            aliases.insert(key.clone(), symbol);
            let state = &self.states[id];
            for (values, out) in [
                (&self.facts.io, &mut graph.io),
                (&self.facts.effects, &mut graph.effects),
            ] {
                if let Some(items) = values.get(symbol) {
                    out.insert(key.clone(), items.clone());
                }
            }
            if let Some(sites) = self.facts.shared.get(symbol) {
                graph.shared.insert(key.clone(), sites.clone());
            }
            if !state.conditional.is_empty() {
                graph
                    .conditional
                    .insert(key.clone(), state.conditional.iter().cloned().collect());
            }
            for &(site, target) in &state.calls {
                if let Some(origin) = state.origins.get(&(site, target)) {
                    indirect.insert(
                        (key.clone(), source(site), target.to_string()),
                        source(*origin),
                    );
                }
                graph
                    .calls
                    .entry(key.clone())
                    .or_default()
                    .push((target.to_string(), source(site)));
            }
            for (site, target) in &state.addresses {
                taken.insert((key.clone(), source(*site), target.clone()));
                address
                    .calls
                    .entry(key.clone())
                    .or_default()
                    .push((target.clone(), source(*site)));
            }
        }
        let actual = Dependencies::from_roots(&graph, &[]);
        let blocked = self.blocked();
        // Code retained by taking an address also retains the direct calls
        // and addresses in its body. These edges are for linkage only.
        address.shared = self.facts.shared.clone();
        address.shared.append(&mut graph.shared);
        address.calls.extend(self.facts.calls.clone());
        for (key, calls) in graph.calls {
            address.calls.entry(key).or_default().extend(calls);
        }
        for (id, state) in self.states.iter().enumerate() {
            let symbol = &self.inputs[id].symbol;
            for (site, target) in &state.addresses {
                taken.insert((symbol.clone(), source(*site), target.clone()));
                address
                    .calls
                    .entry(symbol.clone())
                    .or_default()
                    .push((target.clone(), source(*site)));
            }
        }
        let links = Dependencies::from_roots(&address, &[]);
        for &id in selected {
            result.clear(&self.inputs[id].symbol);
        }
        for &id in selected {
            let name = &self.inputs[id].symbol;
            let key = id.to_string();
            result.merge(name, &actual, &key);
            if let Some(site) = blocked[id] {
                result.block(name, site);
            }
            let deps = if actual.requires_gc(&key) {
                &actual
            } else {
                &links
            };
            let mut caller = key.clone();
            let mut path = vec![];
            for step in deps.path(&key) {
                let mut resolved: Step = (*step).clone();
                resolved.taken_at = indirect
                    .get(&(caller.clone(), step.span, step.name.clone()))
                    .copied();
                resolved.indirect = resolved.taken_at.is_some();
                resolved.address = taken.contains(&(caller.clone(), step.span, step.name.clone()));
                if let Some(symbol) = aliases.get(&step.name) {
                    resolved.name = (*symbol).clone();
                }
                caller.clone_from(&step.name);
                path.push(resolved);
            }
            result.witness(name, path);
        }
    }
}

pub(super) fn resolve(program: &Program, facts: &Facts, plan: &mut Plan) {
    if facts.indirect.is_empty()
        && facts.function_values.is_empty()
        && !(program.allow_library && !facts.dispatch.is_empty())
    {
        return;
    }
    let roots: Vec<_> = crate::graph::entry_points(program)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let mut deps = Dependencies::default();
    // Open summaries are needed even for declarations outside this executable.
    let mut open = Solver::new(program, facts);
    let entries = open.solve_all();
    open.summarize(&mut deps, &entries);
    let (native_roots, open_roots): (Vec<_>, Vec<_>) =
        roots.into_iter().partition(|n| plan.reachable.contains(n));
    let ids = open_roots.iter().map(|n| open.open(n)).collect::<Vec<_>>();
    deps.reachable.extend(
        open.reachable(&ids)
            .iter()
            .map(|&i| open.inputs[i].symbol.clone()),
    );
    drop(open);
    if !native_roots.is_empty() {
        let mut native = Solver::new(&plan.program, &plan.facts);
        // Include code-only bodies for their own summaries and link dependencies.
        let entries = native.solve_all();
        let ids = native_roots
            .iter()
            .map(|n| native.open(n))
            .collect::<Vec<_>>();
        let reached = native.reachable(&ids);
        let executed: BTreeSet<_> = reached
            .iter()
            .map(|&i| native.inputs[i].symbol.as_str())
            .collect();
        let selected = entries
            .into_iter()
            .filter(|&i| !executed.contains(native.inputs[i].symbol.as_str()))
            .chain(reached.iter().copied())
            .collect();
        native.summarize(&mut deps, &selected);
        deps.reachable
            .extend(executed.into_iter().map(str::to_owned));
        plan.facts.calls = native.edges(&reached);
    }
    plan.summaries = Some(deps);
}
