//! A source failure prevents lowering. Follow only independently checked
//! operations from the selected entry. No generated functions, layouts or IR.
use super::*;

mod walk;

type Id = usize;
type Formal = (Span, usize);
// A failed conversion supplies no callable value. An external argument may
// designate unknown code, while an address-only body has no caller at all.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Function(Id),
    External,
    Rejected,
    NoCaller,
}
type Values = BTreeSet<Origin>;
type Env = BTreeMap<Span, Values>;
const MAX_CONTEXTS: usize = 16_384;

struct Node<'a> {
    declaration: String,
    def: Option<Definition<'a>>,
    args: Vec<Ty>,
    instance: Instance,
}

// A function value has a target and lexical captures. An invocation additionally
// binds formal parameters. Neither environment changes the semantic instance.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Context {
    node: Id,
    env: Env,
}

#[derive(Default)]
struct State {
    returned: Values,
    writes: Env,
    calls: BTreeSet<(Span, &'static str, Option<Id>)>,
    rejected: BTreeSet<Span>,
    addresses: BTreeSet<(Span, Id)>,
    blocked: bool,
    stdout: bool,
}

struct Graph<'v, 'a> {
    view: &'v View<'a>,
    defs: BTreeMap<String, Definition<'a>>,
    direct: HashMap<Span, &'a str>,
    ids: HashMap<(Span, Vec<Ty>), Id>,
    nodes: Vec<Node<'a>>,
    values: Vec<Context>,
    value_ids: BTreeMap<Context, Id>,
    contexts: Vec<Context>,
    context_ids: BTreeMap<Context, Id>,
    states: Vec<State>,
    dependents: Vec<BTreeSet<Id>>,
    pending: BTreeSet<Id>,
    // Each vertex is a formal slot of one callable, including its owner
    // prefix. Only a cycle that wraps a slot can grow without bound.
    parameters: BTreeMap<Formal, BTreeSet<(Formal, bool)>>,
    capture_budget: usize,
}

// A broken target may not have reached the seed's specialization checks.
fn bounded(t: &Ty, depth: usize, remaining: &mut usize, param: &mut impl FnMut(&str)) -> bool {
    if depth > 64 || *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    let mut ok = |child: &Ty| bounded(child, depth + 1, remaining, param);
    match t {
        Ty::Error => false,
        Ty::Param(name) => {
            param(name);
            true
        }
        Ty::Generic(_, ts) | Ty::Shared(SharedTarget { args: ts, .. }, _) => ts.iter().all(ok),
        Ty::List(x) | Ty::Option(x) | Ty::ListView(x) | Ty::ListBuilder(x) => ok(x),
        Ty::Function(sig) => {
            sig.params.iter().all(|(_, t)| ok(t)) && ok(&sig.ret) && sig.throws.iter().all(ok)
        }
        _ => true,
    }
}

pub(super) fn collect(view: &View<'_>, rows: &mut Rows) -> BTreeSet<Span> {
    let mut g = Graph {
        view,
        defs: view.definitions(),
        direct: view
            .facts
            .calls
            .values()
            .flatten()
            .map(|(name, site)| (*site, name.as_str()))
            .collect(),
        ids: HashMap::new(),
        nodes: vec![],
        values: vec![],
        value_ids: BTreeMap::new(),
        contexts: vec![],
        context_ids: BTreeMap::new(),
        states: vec![],
        dependents: vec![],
        pending: BTreeSet::new(),
        parameters: BTreeMap::new(),
        capture_budget: 262_144,
    };
    let mut roots = BTreeSet::new();
    for (key, at) in graph::entry_points(view.program) {
        let Some(&def) = g.defs.get(&key) else {
            continue;
        };
        if def.function.name.span != at {
            continue;
        }
        if key == "Main"
            && (def.function.throws.is_some()
                || view
                    .errors
                    .iter()
                    .any(|d| d.primary == at && d.code == "E0102"))
        {
            continue;
        }
        let args = def.params().map(|p| Ty::Param(p.text.clone())).collect();
        if let Some(node) = g.register(&key, args, None)
            && let Some(id) = g.enter(
                Context {
                    node,
                    env: Env::new(),
                },
                Origin::External,
            )
        {
            roots.insert(id);
        }
    }
    let selected = g.solve(roots);
    g.emit(selected, rows)
}

impl<'a> Graph<'_, 'a> {
    fn register(&mut self, key: &str, args: Vec<Ty>, lambda: Option<Span>) -> Option<Id> {
        let def = self.defs.get(key).copied();
        let site = match def {
            Some(d) if d.params().count() == args.len() => d.function.name.span,
            // A syntactic lambda without a target signature still has a
            // distinct body and a creation site, but no proven invocation.
            None => lambda?,
            _ => return None,
        };
        let identity = (site, args);
        if let Some(id) = self.ids.get(&identity) {
            return Some(*id);
        }
        let id = self.nodes.len();
        if id >= 4096
            || !identity
                .1
                .iter()
                .all(|t| bounded(t, 1, &mut 16384, &mut |_| {}))
        {
            return None;
        }
        let instance = self.view.instance(
            site,
            def.and_then(|d| d.record),
            lambda.is_some(),
            &identity.1,
        );
        self.nodes.push(Node {
            declaration: key.to_owned(),
            def,
            args: identity.1.clone(),
            instance,
        });
        self.ids.insert(identity, id);
        Some(id)
    }

    fn address(&mut self, target: Context) -> Option<Id> {
        if let Some(id) = self.value_ids.get(&target) {
            return Some(*id);
        }
        // Damaged syntax can repeatedly capture a newly assigned function
        // value on a loop back edge. Bound the retained sets as well as the
        // number of distinct invocations.
        let cost = 1 + target.env.values().map(Values::len).sum::<usize>();
        self.capture_budget = self.capture_budget.checked_sub(cost)?;
        let id = self.values.len();
        self.values.push(target.clone());
        self.value_ids.insert(target, id);
        Some(id)
    }

    fn enter(&mut self, mut input: Context, missing: Origin) -> Option<Id> {
        if let Some(def) = self.nodes[input.node].def {
            for p in &def.function.params {
                if matches!(p.ty.ty, Ty::Function(_)) {
                    input
                        .env
                        .entry(p.name.span)
                        .or_insert_with(|| Values::from([missing]));
                }
            }
        }
        if let Some(id) = self.context_ids.get(&input) {
            return Some(*id);
        }
        let id = self.contexts.len();
        if id >= MAX_CONTEXTS {
            return None;
        }
        self.contexts.push(input.clone());
        self.context_ids.insert(input, id);
        self.states.push(State::default());
        self.dependents.push(BTreeSet::new());
        self.pending.insert(id);
        Some(id)
    }

    fn solve(&mut self, mut roots: BTreeSet<Id>) -> BTreeSet<Id> {
        let mut active = BTreeSet::new();
        let mut selected = BTreeSet::new();
        let mut addresses = BTreeSet::new();
        loop {
            // A provisional caller may have no argument targets yet. Revisit
            // it when a returned callback or writable capture changes.
            while let Some(id) = self.pending.pop_first() {
                let input = self.contexts[id].clone();
                let state = walk::evaluate(self, id, input);
                let old = &self.states[id];
                if old.returned != state.returned || old.writes != state.writes {
                    self.pending.extend(&self.dependents[id]);
                }
                self.states[id] = state;
            }
            // Only final invocation edges select contexts. A temporary
            // unknown target must not leak into an address dependency.
            while let Some(id) = roots.pop_first() {
                if !selected.insert(id) {
                    continue;
                }
                active.insert(self.contexts[id].node);
                let state = &self.states[id];
                roots.extend(state.calls.iter().filter_map(|&(_, _, callee)| callee));
                addresses.extend(state.addresses.iter().map(|&(_, value)| value));
            }
            // Code-only dependencies need bodies too. An address does not
            // imply an extra unknown caller for an already used function.
            while let Some(value) = addresses.pop_first() {
                let target = self.values[value].clone();
                if !active.contains(&target.node)
                    && let Some(id) = self.enter(target, Origin::NoCaller)
                {
                    roots.insert(id);
                    break;
                }
            }
            if roots.is_empty() {
                return selected;
            }
        }
    }

    fn emit(&self, selected: BTreeSet<Id>, rows: &mut Rows) -> BTreeSet<Span> {
        let mut contexts = vec![vec![]; self.nodes.len()];
        for &i in &selected {
            contexts[self.contexts[i].node].push(i);
        }
        let mut edges = BTreeSet::new();
        let mut rejected = BTreeSet::new();
        let mut execution = Facts::default();
        let mut links = vec![];
        let facts = self.view.facts;
        for &id in &selected {
            let index = self.contexts[id].node;
            let node = &self.nodes[index];
            let name = &node.declaration;
            let state = &self.states[id];
            let key = context_key(id);
            rejected.extend(&state.rejected);
            let mut blocked = state.blocked || !state.rejected.is_empty();
            // For repeated edges to one context, use the most recent site
            // as the GC witness. All call sites remain in the edge table.
            for &(at, kind, callee) in state.calls.iter().rev() {
                let target = callee.map(|id| self.contexts[id].node);
                edges.insert((at, index, kind, target));
                if let Some(callee) = callee {
                    execution
                        .calls
                        .entry(key.clone())
                        .or_default()
                        .push((context_key(callee), at));
                } else {
                    blocked = true;
                }
            }
            for &(at, value) in &state.addresses {
                let target = self.values[value].node;
                edges.insert((at, index, "address", Some(target)));
                blocked |= contexts[target].is_empty();
                for &dest in &contexts[target] {
                    links.push((key.clone(), context_key(dest), at));
                }
            }
            if blocked {
                execution
                    .conditional
                    .insert(key.clone(), vec!["blocked".into()]);
            }
            if let Some(ops) = facts.effects.get(name) {
                execution.effects.insert(key.clone(), ops.clone());
            }
            if node.def.is_some_and(|d| d.function.external) {
                if let Some(streams) = facts.io.get(name) {
                    execution.io.insert(key.clone(), streams.clone());
                }
            } else if state.stdout {
                execution.io.insert(key.clone(), vec!["stdout".into()]);
            }
            if let Some(allocations) = facts.shared.get(name) {
                let valid = allocations
                    .iter()
                    .filter(|(_, at)| self.view.valid_invocation(*at))
                    .cloned()
                    .collect();
                execution.shared.insert(key, valid);
            }
        }
        let deps = Dependencies::from_roots(&execution, &[]);
        let linked = if links.is_empty() {
            None
        } else {
            for (caller, callee, site) in links {
                execution
                    .calls
                    .entry(caller)
                    .or_default()
                    .push((callee, site));
            }
            Some(Dependencies::from_roots(&execution, &[]))
        };
        let mut effects = BTreeMap::<Id, Effects>::new();
        for id in selected {
            effects.entry(self.contexts[id].node).or_default().include(
                &deps,
                linked.as_ref().unwrap_or(&deps),
                &context_key(id),
            );
        }
        for (node, effect) in effects {
            self.nodes[node].instance.emit(self.view, rows, effect);
        }
        for (site, source, kind, target) in edges {
            // One expression can have several possible targets. A rejected
            // alternative blocks the summary, not the remaining valid edges.
            if kind == "indirect" {
                rejected.remove(&site);
            }
            self.nodes[source].instance.edge(
                rows,
                site,
                kind,
                target.map(|i| &self.nodes[i].instance),
            );
        }
        rejected
    }
}

// Dependencies uses ordered string keys. Preserve discovery order for
// equal-distance witnesses across the full range of callback contexts.
fn context_key(id: Id) -> String {
    format!("{id:05}")
}
