//! Per-body control flow. Slot IDs distinguish declarations even during error
//! recovery. Only the finite availability lattice participates in convergence.
use super::*;
use crate::facts::{Access, Cleanup};
use std::collections::{BTreeMap, VecDeque};

mod cleanup;
#[cfg(test)]
mod tests;

pub(super) type BlockId = usize;
pub(super) type Slot = usize;

pub(super) enum Op {
    Read(Slot, Span),
    Write(Slot),
    Move(Slot, Span),
    Call(String, Span),
    Shared(String, Span),
    Access(Access),
    Cleanup(Option<Slot>, Cleanup),
    Exit(Span),
}

#[derive(Default)]
struct BasicBlock {
    ops: Vec<usize>,
    successors: Vec<(BlockId, Option<Span>)>,
}

pub(super) struct Flow {
    locals: Vec<Name>,
    blocks: Vec<BasicBlock>,
    // Keep evaluation order independently of basic block allocation order.
    steps: Vec<(BlockId, Op)>,
    current: BlockId,
    counts: HashMap<Slot, i32>,
    failures: BTreeMap<Span, (Slot, Loss)>,
    fallthrough: bool,
    calls: Vec<Span>,
    field_order: HashMap<Span, (usize, usize)>,
    resource_types: HashMap<Ty, bool>,
    temporaries: Vec<Span>,
}

// None at block level means unreachable. Within a reachable block the absence
// of a loss means held. possible distinguishes the union {held, moved}.
type State = BTreeMap<Slot, Loss>;

#[derive(Clone, Copy)]
struct Loss {
    site: Span,
    back_edge: Option<Span>,
    possible: bool,
}

fn transfer(state: &mut State, op: &Op) {
    match *op {
        Op::Write(slot) => {
            state.remove(&slot);
        }
        Op::Move(slot, site) => {
            state.insert(
                slot,
                Loss {
                    site,
                    back_edge: None,
                    possible: false,
                },
            );
        }
        _ => {}
    }
}

fn join(input: &mut Option<State>, output: &State, edge: Option<Span>) -> bool {
    let Some(state) = input else {
        let mut initial = output.clone();
        for loss in initial.values_mut() {
            loss.back_edge = loss.back_edge.or(edge);
        }
        *input = Some(initial);
        return true;
    };
    let mut changed = false;
    for (slot, loss) in state.iter_mut() {
        if !loss.possible && output.get(slot).is_none_or(|other| other.possible) {
            loss.possible = true;
            changed = true;
        }
    }
    for (&slot, loss) in output {
        state.entry(slot).or_insert_with(|| {
            changed = true;
            Loss {
                site: loss.site,
                possible: true,
                back_edge: loss.back_edge.or(edge),
            }
        });
    }
    changed
}

impl Flow {
    pub(super) fn new() -> Self {
        Self {
            locals: vec![],
            blocks: vec![BasicBlock::default()],
            steps: vec![],
            current: 0,
            counts: HashMap::new(),
            failures: BTreeMap::new(),
            fallthrough: false,
            calls: vec![],
            field_order: HashMap::new(),
            resource_types: HashMap::new(),
            temporaries: vec![],
        }
    }

    pub(super) fn declare(&mut self, name: &Name) -> Slot {
        let slot = self.locals.len();
        self.locals.push(name.clone());
        self.record(Op::Write(slot));
        slot
    }

    pub(super) fn record(&mut self, op: Op) {
        if let Op::Move(slot, _) | Op::Write(slot) = op {
            self.counts.remove(&slot);
        }
        self.blocks[self.current].ops.push(self.steps.len());
        self.steps.push((self.current, op));
    }

    pub(super) fn set_count(&mut self, slot: Slot, constant: Option<Constant>) {
        if let Some(Constant::Count(n)) = constant {
            self.counts.insert(slot, n);
        } else {
            self.counts.remove(&slot);
        }
    }

    pub(super) fn count(&self, slot: Slot) -> Option<Constant> {
        self.counts.get(&slot).copied().map(Constant::Count)
    }

    pub(super) fn finish_call(&mut self, site: Span) {
        self.calls.push(site);
    }

    pub(super) fn stage_temporary(&mut self, site: Span) {
        self.temporaries.push(site);
    }

    // Nested calls finish only their own arguments. The enclosing arguments
    // stay live until activation, or are unwound by the failure-edge plan.
    pub(super) fn finish_temporaries(&mut self, site: Span, exit: Option<&'static str>) {
        while let Some(&definition) = self.temporaries.last() {
            if definition.start < site.start || definition.end > site.end {
                break;
            }
            self.temporaries.pop();
            if let Some(exit) = exit {
                self.record(Op::Cleanup(
                    None,
                    Cleanup {
                        site,
                        definition,
                        exit,
                        action: "drop_temporary",
                    },
                ));
            }
        }
    }

    pub(super) fn block(&mut self) -> BlockId {
        self.blocks.push(BasicBlock::default());
        self.blocks.len() - 1
    }

    pub(super) fn enter(&mut self, block: BlockId) {
        self.counts.clear();
        self.current = block;
    }

    pub(super) fn jump(&mut self, target: BlockId) {
        self.blocks[self.current].successors.push((target, None));
    }

    pub(super) fn back_edge(&mut self, target: BlockId, site: Span) {
        self.blocks[self.current]
            .successors
            .push((target, Some(site)));
    }

    pub(super) fn branch(&mut self, constant: Option<bool>, yes: BlockId, no: BlockId) {
        if constant != Some(false) {
            self.jump(yes);
        }
        if constant != Some(true) {
            self.jump(no);
        }
    }

    pub(super) fn current(&self) -> BlockId {
        self.current
    }

    // Do not follow jumps to enclosing loops while checking yield coverage.
    pub(super) fn reachable_from(&self, start: BlockId) -> std::collections::HashSet<BlockId> {
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![start];
        while let Some(id) = pending.pop() {
            if id >= start && seen.insert(id) {
                pending.extend(self.blocks[id].successors.iter().map(|(next, _)| *next));
            }
        }
        seen
    }

    pub(super) fn returned(&mut self) {
        self.current = self.block();
    }

    fn solve(&self) -> Vec<Option<State>> {
        let mut incoming = vec![None; self.blocks.len()];
        incoming[0] = Some(State::new());
        let mut work = VecDeque::from([0]);
        while let Some(id) = work.pop_front() {
            let block = &self.blocks[id];
            let mut state = incoming[id].clone().unwrap();
            for &op in &block.ops {
                transfer(&mut state, &self.steps[op].1);
            }
            for &(next, edge) in &block.successors {
                if join(&mut incoming[next], &state, edge) {
                    work.push_back(next);
                }
            }
        }
        incoming
    }

    pub(super) fn summarize(&mut self, name: &str, facts: &mut Facts) {
        let mut calls = vec![];
        let mut shared = vec![];
        facts.blocks += self.blocks.len();
        let mut states = self.solve();
        self.fallthrough = states[self.current].is_some();
        let mut initialized = vec![false; self.locals.len()];
        for (id, op) in self.steps.drain(..) {
            // GC dependencies are syntactic, even on pruned ownership edges.
            match op {
                Op::Call(callee, span) => {
                    calls.push((callee, span));
                    continue;
                }
                Op::Shared(ty, span) => {
                    shared.push((format!("shared {ty}"), span));
                    continue;
                }
                _ => {}
            }
            let Some(state) = states[id].as_mut() else {
                continue;
            };
            let access = |slot: Slot, site, action, related| {
                let local = &self.locals[slot];
                Access {
                    site,
                    definition: local.span,
                    action,
                    path: local.text.clone(),
                    related,
                }
            };
            match op {
                Op::Read(slot, site) => {
                    if let Some(loss) = state.get(&slot) {
                        self.failures.entry(site).or_insert((slot, *loss));
                        if let Some(edge) = loss.back_edge {
                            facts
                                .accesses
                                .push(access(slot, edge, "back_edge", Some(loss.site)));
                        }
                        let action = if loss.possible {
                            "possibly_moved"
                        } else {
                            "moved"
                        };
                        facts
                            .accesses
                            .push(access(slot, site, action, Some(loss.site)));
                    } else {
                        facts.accesses.push(access(slot, site, "read", None));
                    }
                }
                Op::Move(slot, site) => {
                    let edge = state.get(&slot).and_then(|loss| loss.back_edge);
                    facts.accesses.push(access(slot, site, "move", edge));
                    transfer(state, &op);
                }
                Op::Write(slot) => {
                    transfer(state, &op);
                    if !initialized[slot] {
                        initialized[slot] = true;
                        facts.accesses.push(access(
                            slot,
                            self.locals[slot].span,
                            "initialize",
                            None,
                        ));
                    }
                }
                Op::Access(item) => facts.accesses.push(item),
                Op::Exit(site) => {
                    facts.reachable_exits.insert(site);
                }
                Op::Cleanup(slot, mut cleanup) => {
                    if let Some(loss) = slot.and_then(|slot| state.get(&slot)) {
                        if !loss.possible {
                            continue;
                        }
                        cleanup.action = "drop_if_owned";
                    }
                    facts.cleanups.push(cleanup);
                }
                _ => {}
            }
        }
        // Resolution can precede a loop fixed point. A call whose argument
        // was lost on an incoming path is a candidate, not an execution edge.
        if !self.failures.is_empty() {
            for &call in &self.calls {
                let start = Span {
                    end: call.start,
                    ..call
                };
                if self
                    .failures
                    .range(start..)
                    .next()
                    .is_some_and(|(site, _)| {
                        site.file == call.file
                            && site.context == call.context
                            && site.end <= call.end
                    })
                {
                    facts.invalid_calls.insert(call);
                }
            }
            calls.retain(|(_, site)| !facts.invalid_calls.contains(site));
        }
        for (mut edges, map) in [(calls, &mut facts.calls), (shared, &mut facts.shared)] {
            if !edges.is_empty() {
                edges.sort_by_key(|(_, site)| *site);
                map.insert(name.to_owned(), edges);
            }
        }
    }

    pub(super) fn check(&self, errors: &mut Vec<Diagnostic>) -> bool {
        for (&site, &(slot, loss)) in &self.failures {
            let status = if loss.possible {
                "可能已移交"
            } else {
                "已移交"
            };
            let mut d = Diagnostic::new(
                "E0205",
                site,
                format!("{} 在到达这里的路径上{status}", self.locals[slot].text),
            )
            .related(loss.site, "moved_here");
            if let Some(edge) = loss.back_edge {
                d = d.related(edge, "loop_back_edge");
                d.message.push_str("，上一轮移交后经循环回边再次使用");
            }
            errors.push(d);
        }
        self.fallthrough
    }
}
