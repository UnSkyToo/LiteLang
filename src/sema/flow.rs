//! Per-function control flow for ownership and reachability. Branches share
//! local IDs, even across back edges. Shadowed declarations get distinct IDs.
use super::*;
use std::collections::{BTreeMap, VecDeque};

pub(super) type BlockId = usize;
pub(super) type Slot = usize;

pub(super) enum Op {
    Read(Slot, Span),
    Write(Slot),
    Move(Slot, Span),
    Call(String, Span),
    Shared(String, Span),
}

#[derive(Default)]
struct BasicBlock {
    ops: Vec<Op>,
    successors: Vec<BlockId>,
}

pub(super) struct Flow {
    locals: Vec<String>,
    blocks: Vec<BasicBlock>,
    current: BlockId,
    // Only retain mutable lengths in straight-line code. A rebind, move,
    // unknown write loan or block boundary invalidates the old count.
    counts: HashMap<Slot, i32>,
}

impl Flow {
    pub(super) fn new() -> Self {
        Self {
            locals: vec![],
            blocks: vec![BasicBlock::default()],
            current: 0,
            counts: HashMap::new(),
        }
    }

    pub(super) fn declare(&mut self, name: &Name) -> Slot {
        let slot = self.locals.len();
        self.locals.push(name.text.clone());
        self.record(Op::Write(slot));
        slot
    }

    pub(super) fn record(&mut self, op: Op) {
        if let Op::Move(slot, _) | Op::Write(slot) = op {
            self.counts.remove(&slot);
        }
        self.blocks[self.current].ops.push(op);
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

    pub(super) fn block(&mut self) -> BlockId {
        self.blocks.push(BasicBlock::default());
        self.blocks.len() - 1
    }

    pub(super) fn enter(&mut self, block: BlockId) {
        self.counts.clear();
        self.current = block;
    }

    pub(super) fn jump(&mut self, target: BlockId) {
        self.blocks[self.current].successors.push(target);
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

    // Check a block expression relative to its own entry, even when the
    // surrounding source is dead. Its blocks are allocated after its entry.
    // Do not follow break/continue edges to pre-existing outer loop targets:
    // a later iteration cannot supply a missing yield for this one.
    pub(super) fn reachable_from(&self, start: BlockId) -> std::collections::HashSet<BlockId> {
        let mut seen = std::collections::HashSet::new();
        let mut pending = vec![start];
        while let Some(id) = pending.pop() {
            if id >= start && seen.insert(id) {
                pending.extend(&self.blocks[id].successors);
            }
        }
        seen
    }

    pub(super) fn returned(&mut self) {
        // Continue checking dead source without connecting it to this return.
        self.current = self.block();
    }

    // GC dependencies are deliberately syntactic within a function. Constant
    // branches may be ignored for ownership, but never for --no-gc.
    pub(super) fn summarize(&self, name: &str, facts: &mut Facts) {
        let mut calls = vec![];
        let mut shared = vec![];
        for op in self.blocks.iter().flat_map(|block| &block.ops) {
            match op {
                Op::Call(callee, span) => calls.push((callee.clone(), *span)),
                Op::Shared(ty, span) => shared.push((format!("shared {ty}"), *span)),
                _ => {}
            }
        }
        for (mut edges, map) in [(calls, &mut facts.calls), (shared, &mut facts.shared)] {
            if !edges.is_empty() {
                edges.sort_by_key(|(_, site)| *site);
                map.insert(name.to_owned(), edges);
            }
        }
    }

    /// A reachable block has a set of possibly moved slots, each with a
    /// witness. Join by union. A write kills a prior move on that path.
    /// Returns whether normal fallthrough is reachable.
    pub(super) fn check(&self, errors: &mut Vec<Diagnostic>) -> bool {
        type State = BTreeMap<Slot, Span>;
        let mut incoming = vec![None; self.blocks.len()];
        incoming[0] = Some(State::new());
        let mut work = VecDeque::from([0]);
        let mut bad_reads = BTreeMap::new();
        while let Some(id) = work.pop_front() {
            let block = &self.blocks[id];
            let mut state = incoming[id].clone().unwrap();
            for op in &block.ops {
                match *op {
                    Op::Read(slot, span) => {
                        if let Some(&site) = state.get(&slot) {
                            bad_reads.entry(span).or_insert((slot, site));
                        }
                    }
                    Op::Write(slot) => {
                        state.remove(&slot);
                    }
                    Op::Move(slot, span) => {
                        state.entry(slot).or_insert(span);
                    }
                    Op::Call(..) | Op::Shared(..) => {}
                }
            }
            for &next in &block.successors {
                let first = incoming[next].is_none();
                let entry = incoming[next].get_or_insert_with(State::new);
                let old_len = entry.len();
                for (&slot, &span) in &state {
                    entry.entry(slot).or_insert(span);
                }
                if first || entry.len() != old_len {
                    work.push_back(next);
                }
            }
        }
        for (span, (slot, site)) in bad_reads {
            errors.push(
                Diagnostic::new(
                    "E0205",
                    span,
                    format!("{} 在到达这里的路径上已移交", self.locals[slot]),
                )
                .related(site, "moved_here"),
            );
        }
        incoming[self.current].is_some()
    }
}
