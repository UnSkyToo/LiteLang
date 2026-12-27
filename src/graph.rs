//! Whole-program dependencies, independent of optimization and branch folding.
use crate::{ast::Span, diag::Diagnostic, facts::Facts};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug)]
pub struct Dependencies {
    pub reachable: BTreeSet<String>,
    // One edge toward a nearest allocation. Each step strictly decreases the
    // distance, even if the call graph has mutually recursive functions.
    next: BTreeMap<String, Step>,
}

#[derive(Debug)]
pub struct Step {
    pub name: String,
    pub span: Span,
    pub allocation: bool,
}

impl Dependencies {
    pub fn analyze(facts: &Facts) -> Self {
        let mut reachable = BTreeSet::from([String::from("Main")]);
        let mut pending = vec!["Main"];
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
            if let Some((name, span)) = sites.iter().min_by_key(|(_, span)| span.start) {
                next.insert(
                    function.clone(),
                    Step {
                        name: name.clone(),
                        span: *span,
                        allocation: true,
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
                        },
                    );
                    queue.push_back(parent);
                }
            }
        }
        Self { reachable, next }
    }

    pub fn requires_gc(&self, function: &str) -> bool {
        self.next.contains_key(function)
    }

    pub fn path(&self, function: &str) -> Vec<&Step> {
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
        let path = self.path("Main");
        let site = path.last()?;
        let chain = std::iter::once("Main")
            .chain(path.iter().map(|s| s.name.as_str()))
            .collect::<Vec<_>>()
            .join(" → ");
        let mut error = Diagnostic::new(
            "E0501",
            site.span,
            format!("--no-gc 禁止这条路径依赖追踪式 GC。{chain}"),
        )
        .related(entry, "entry:Main");
        error.gc_path = path.iter().map(|s| (s.name.clone(), s.span)).collect();
        for step in path.iter().filter(|s| !s.allocation) {
            error = error.related(step.span, format!("call:{}", step.name));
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
}
