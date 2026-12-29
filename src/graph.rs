//! Whole-program dependencies, independent of optimization and branch folding.
use crate::{
    ast::{Program, Span, display_name},
    diag::Diagnostic,
    facts::Facts,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const STREAMS: [&str; 3] = ["stdin", "stdout", "stderr"];

/// Entry points of the requested file only. Private helpers and imported
/// declarations can contribute effects through edges, never by being roots.
pub fn entry_points(program: &Program) -> Vec<(String, Span)> {
    let mut entries = vec![];
    for f in &program.functions {
        if f.name.text == "Main" || (f.name.span.file == 0 && program.allow_library && f.public) {
            entries.push((f.name.text.clone(), f.name.span));
        }
    }
    if program.allow_library {
        for ty in program
            .types
            .iter()
            .filter(|t| t.public && t.name.span.file == 0)
        {
            for method in ty.methods.iter().filter(|m| m.public) {
                entries.push((
                    format!("{}.{}", ty.name.text, method.name.text),
                    method.name.span,
                ));
            }
        }
        entries.sort_by_key(|(_, span)| *span);
    }
    entries
}

#[derive(Clone, Debug, Default)]
pub struct Dependencies {
    pub reachable: BTreeSet<String>,
    // One edge toward a nearest allocation. Each step strictly decreases the
    // distance, even if the call graph has mutually recursive functions.
    next: BTreeMap<String, Step>,
    streams: BTreeMap<String, Vec<&'static str>>,
    effects: BTreeMap<String, BTreeSet<String>>,
    conditional: BTreeMap<String, BTreeSet<String>>,
    // A callback-parameterized path must stay in one calling context. Looking
    // up its suffix by symbol alone could jump to a different invocation.
    witnesses: BTreeMap<String, Vec<Step>>,
    blocked: BTreeMap<String, Span>,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub name: String,
    pub span: Span,
    pub allocation: bool,
    pub address: bool,
    pub indirect: bool,
    /// Origin of a function value selected by this indirect application.
    pub taken_at: Option<Span>,
    /// Enclosing shared constructors, outermost first. They have not run yet.
    pub enclosing: Vec<Span>,
}

impl Dependencies {
    pub fn analyze(facts: &Facts) -> Self {
        Self::from_roots(facts, &["Main".into()])
    }

    pub fn from_roots(facts: &Facts, roots: &[String]) -> Self {
        let mut reachable = BTreeSet::from_iter(roots.iter().cloned());
        let mut pending: Vec<_> = roots.iter().collect();
        while let Some(function) = pending.pop() {
            for (callee, _) in facts.calls.get(function).into_iter().flatten() {
                if reachable.insert(callee.clone()) {
                    pending.push(callee);
                }
            }
        }

        // A single reverse breadth-first search also summarizes unreachable
        // functions for "api", without enabling their runtime dependencies.
        let mut callers = BTreeMap::<&str, Vec<(&str, Span)>>::new();
        for (parent, calls) in &facts.calls {
            for (callee, span) in calls {
                callers.entry(callee).or_default().push((parent, *span));
            }
        }
        let mut next = BTreeMap::new();
        let mut queue = VecDeque::new();
        for (function, sites) in &facts.shared {
            // Arguments are evaluated before their enclosing constructor.
            if let Some((name, span)) = sites.iter().min_by_key(|(_, span)| span.end) {
                next.insert(
                    function.clone(),
                    Step {
                        name: name.clone(),
                        span: *span,
                        allocation: true,
                        enclosing: sites
                            .iter()
                            .map(|(_, s)| *s)
                            .filter(|s| {
                                s.file == span.file
                                    && s.context == span.context
                                    && s.start < span.start
                                    && span.end < s.end
                            })
                            .collect(),
                        address: false,
                        indirect: false,
                        taken_at: None,
                    },
                );
                queue.push_back(function.as_str());
            }
        }
        while let Some(callee) = queue.pop_front() {
            for &(parent, span) in callers.get(callee).into_iter().flatten() {
                if !next.contains_key(parent) {
                    next.insert(
                        parent.to_owned(),
                        Step {
                            name: callee.to_owned(),
                            span,
                            allocation: false,
                            enclosing: vec![],
                            address: false,
                            indirect: false,
                            taken_at: None,
                        },
                    );
                    queue.push_back(parent);
                }
            }
        }

        // Propagate each stream independently. A recursive group can reach
        // several different sources, whereas GC needs only one witness.
        let mut streams = BTreeMap::<String, Vec<_>>::new();
        for stream in STREAMS {
            let mut seen = BTreeSet::new();
            for (function, direct) in &facts.io {
                if direct.iter().any(|s| s == stream) {
                    seen.insert(function.as_str());
                    queue.push_back(function);
                }
            }
            while let Some(callee) = queue.pop_front() {
                streams.entry(callee.to_owned()).or_default().push(stream);
                for &(parent, _) in callers.get(callee).into_iter().flatten() {
                    if seen.insert(parent) {
                        queue.push_back(parent);
                    }
                }
            }
        }
        let propagate = |direct: &BTreeMap<String, Vec<String>>| {
            let mut values = BTreeMap::<String, BTreeSet<String>>::new();
            let mut work = VecDeque::new();
            for (f, items) in direct {
                for item in items {
                    work.push_back((f.as_str(), item.clone()));
                }
            }
            while let Some((f, item)) = work.pop_front() {
                if values.entry(f.to_owned()).or_default().insert(item.clone()) {
                    for &(parent, _) in callers.get(f).into_iter().flatten() {
                        work.push_back((parent, item.clone()));
                    }
                }
            }
            values
        };
        Self {
            effects: propagate(&facts.effects),
            conditional: propagate(&facts.conditional),
            reachable,
            next,
            streams,
            ..Self::default()
        }
    }

    pub fn effects(&self, name: &str) -> Vec<String> {
        self.effects
            .get(name)
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    pub fn effects_for(&self, roots: &[String]) -> Vec<String> {
        roots
            .iter()
            .flat_map(|name| self.effects(name))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn conditional(&self, name: &str) -> Vec<String> {
        self.conditional
            .get(name)
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// Replace summaries only for concrete symbols present in the selected
    /// native plan. The open declaration summaries remain available for API.
    pub fn include_instances(&mut self, plan: &crate::mono::Plan) {
        if let Some(summaries) = &plan.summaries {
            *self = summaries.clone();
        } else if !plan.instances.is_empty() {
            let native = Self::analyze(&plan.facts);
            self.reachable.clone_from(&native.reachable);
            for instance in &plan.instances {
                let name = &instance.symbol;
                self.clear(name);
                self.merge(name, &native, name);
            }
        }
    }

    pub(crate) fn clear(&mut self, name: &str) {
        self.conditional.remove(name);
        self.next.remove(name);
        self.streams.remove(name);
        self.effects.remove(name);
        self.witnesses.remove(name);
        self.blocked.remove(name);
    }

    pub(crate) fn merge(&mut self, name: &str, other: &Self, key: &str) {
        for (out, source) in [
            (&mut self.effects, &other.effects),
            (&mut self.conditional, &other.conditional),
        ] {
            if let Some(set) = source.get(key) {
                out.entry(name.into())
                    .or_default()
                    .extend(set.iter().cloned());
            }
        }
        if let Some(io) = other.streams.get(key) {
            let existing = self.streams.entry(name.into()).or_default();
            *existing = STREAMS
                .into_iter()
                .filter(|s| existing.contains(s) || io.contains(s))
                .collect();
        }
        if name == key
            && let Some(step) = other.next.get(key)
        {
            self.next.insert(name.into(), step.clone());
        }
    }

    pub(crate) fn witness(&mut self, name: &str, path: Vec<Step>) {
        if !path.is_empty()
            && self
                .witnesses
                .get(name)
                .is_none_or(|p| p.len() > path.len())
        {
            self.witnesses.insert(name.into(), path);
        }
    }

    pub(crate) fn block(&mut self, name: &str, site: Span) {
        self.blocked.entry(name.into()).or_insert(site);
        self.conditional
            .entry(name.into())
            .or_default()
            .insert("indirect".into());
    }

    pub fn unknown_indirect(&self, name: &str) -> Option<Span> {
        self.blocked.get(name).copied()
    }

    pub fn io(&self, function: &str) -> Vec<String> {
        self.streams
            .get(function)
            .into_iter()
            .flatten()
            .map(|s| (*s).into())
            .collect()
    }

    pub(crate) fn io_for(&self, roots: &[String]) -> Vec<&'static str> {
        STREAMS
            .into_iter()
            .filter(|stream| {
                roots
                    .iter()
                    .filter_map(|root| self.streams.get(root))
                    .any(|list| list.contains(stream))
            })
            .collect()
    }

    pub fn requires_gc(&self, function: &str) -> bool {
        self.next.contains_key(function) || self.witnesses.contains_key(function)
    }

    pub fn path(&self, function: &str) -> Vec<&Step> {
        if let Some(path) = self.witnesses.get(function) {
            return path.iter().collect();
        }
        let mut path = Vec::new();
        let mut step = self.next.get(function);
        while let Some(s) = step {
            path.push(s);
            step = if s.allocation {
                None
            } else {
                self.next.get(&s.name)
            };
        }
        path
    }

    pub fn strict_error(&self, entry: Span) -> Option<Diagnostic> {
        self.strict_error_for("Main", entry)
    }

    pub fn strict_error_for(&self, root: &str, entry: Span) -> Option<Diagnostic> {
        let path = self.path(root);
        if path.is_empty()
            && let Some(site) = self.unknown_indirect(root)
        {
            return Some(
                Diagnostic::new(
                    "E0501",
                    site,
                    "--no-gc 无法证明间接调用的目标不依赖追踪式 GC",
                )
                .related(entry, format!("entry:{}", display_name(root)))
                .related(site, "unknown_indirect_target"),
            );
        }
        let site = path.last()?;
        let root = display_name(root);
        let chain = std::iter::once(root.clone())
            .chain(path.iter().map(|s| display_name(&s.name)))
            .collect::<Vec<_>>()
            .join(" → ");
        let mut error = Diagnostic::new(
            "E0501",
            site.span,
            format!("--no-gc 禁止这条路径依赖追踪式 GC。{chain}"),
        )
        .related(entry, format!("entry:{root}"));
        error.gc_path = path
            .iter()
            .map(|s| (display_name(&s.name), s.span))
            .collect();
        for step in path.iter().filter(|s| !s.allocation) {
            let role = if step.address {
                "address"
            } else if step.indirect {
                "indirect_call"
            } else {
                "call"
            };
            error = error.related(step.span, format!("{role}:{}", display_name(&step.name)));
            if let Some(value) = step.taken_at {
                error = error.related(value, format!("address:{}", display_name(&step.name)));
            }
        }
        for &outer in &site.enclosing {
            error = error.related(outer, "enclosing_allocation");
        }
        Some(error.suggest(
            "enable_gc",
            "去掉 --no-gc 将链接追踪式回收器，保留对象身份与共享行为",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inner_allocation_precedes_the_enclosing_constructor() {
        let mut facts = Facts::default();
        let outer = Span::new(1, 50);
        let inner = Span::new(12, 28);
        facts.shared.insert(
            "Main".into(),
            vec![
                ("shared Outer".into(), outer),
                ("shared Inner".into(), inner),
                ("shared Next".into(), Span::new(30, 48)),
            ],
        );
        let deps = Dependencies::analyze(&facts);
        let error = deps.strict_error(Span::default()).unwrap();
        assert_eq!(error.primary, inner);
        assert_eq!(error.gc_path, [("shared Inner".into(), inner)]);
        assert_eq!(error.related[1], (outer, "enclosing_allocation".into()));
    }

    #[test]
    fn summaries_and_reachability_have_different_roots() {
        let edge = |name: &str, offset| (name.to_owned(), Span::new(offset, offset + 1));
        let mut facts = Facts::default();
        facts.calls.insert("Main".into(), vec![edge("A", 1)]);
        facts.calls.insert("A".into(), vec![edge("Main", 2)]);
        facts.calls.insert("B".into(), vec![edge("C", 3)]);
        facts.calls.insert("C".into(), vec![edge("B", 4)]);
        facts
            .shared
            .insert("C".into(), vec![edge("shared Node", 5)]);
        let deps = Dependencies::analyze(&facts);
        assert_eq!(deps.reachable.len(), 2);
        assert!(deps.requires_gc("B"));
        assert!(!deps.requires_gc("Main"));
        facts.calls.get_mut("A").unwrap().push(edge("B", 6));
        let deps = Dependencies::analyze(&facts);
        let d = deps.strict_error(Span::default()).unwrap();
        assert_eq!(d.primary.start, 5);
        assert!(d.message.contains("Main → A → B → C → shared Node"));
        assert_eq!(d.related.len(), 4);
    }

    #[test]
    fn streams_cross_recursive_modules_without_leaking_between_roots() {
        let mut facts = Facts::default();
        let edge = |name: &str| (name.into(), Span::default());
        facts.calls.insert("Log".into(), vec![edge("logs$Write")]);
        facts.calls.insert(
            "logs$Write".into(),
            vec![edge("logs$Trace"), edge("logs$Trace")],
        );
        facts
            .calls
            .insert("logs$Trace".into(), vec![edge("logs$Write")]);
        facts.io.insert("logs$Write".into(), vec!["stderr".into()]);
        facts
            .io
            .insert("logs$Trace".into(), vec!["stdout".into(), "stdout".into()]);
        facts.io.insert("Parser.Read".into(), vec!["stdin".into()]);
        facts
            .shared
            .insert("Dead".into(), vec![edge("shared Node")]);
        let roots = ["Log".into(), "Parser.Read".into()];
        let deps = Dependencies::from_roots(&facts, &roots);
        assert_eq!(deps.io_for(&roots), STREAMS);
        for f in ["Log", "logs$Trace", "logs$Write"] {
            assert_eq!(deps.io(f), ["stdout", "stderr"]);
            assert!(!deps.requires_gc(f));
        }
        assert_eq!(deps.io("Parser.Read"), ["stdin"]);
        assert!(deps.io("Dead").is_empty());
        assert!(!deps.reachable.contains("Dead"));
        assert!(deps.requires_gc("Dead"));
        let empty = Dependencies::from_roots(&facts, &[]);
        assert!(empty.reachable.is_empty());
        assert!(empty.io_for(&[]).is_empty());
    }
}
