//! Canonical identities for one immutable analysis. Only the source program
//! supplies nominal definitions. In particular neither a displayed name nor a
//! symbol from a lowered copy may escape into a type or instance key.
use crate::{ast::*, facts::Facts, mono::Plan};
use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    hash::{BuildHasher, Hash},
    num::NonZeroU32,
    ops::Range,
    sync::atomic::{AtomicU32, Ordering},
};

mod body;
mod record;
#[cfg(test)]
mod tests;

pub use body::{Body, Call, Capture, Conversion, Operand, OperandId, Status};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
struct Owner(NonZeroU32);

impl Default for Owner {
    fn default() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let n = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .expect("type pool identities exhausted");
        Self(NonZeroU32::new(n).unwrap())
    }
}

macro_rules! ids {
    ($($name:ident),*) => {$(
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name(Owner, u32);
    )*};
}

ids!(TypeId, TypeArgsId, TypeSyntaxId, BodyId, InstanceId);

fn index(n: usize) -> u32 {
    n.try_into().expect("type pool row limit exceeded")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Definition {
    Builtin(&'static str),
    Record(Span),
    Enum(Span),
    Interface(Span),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeKey {
    Applied(Definition, TypeArgsId),
    Parameter {
        owner: Span,
        ordinal: usize,
        declaration: Span,
    },
    Shared {
        record: TypeId,
        nullable: bool,
    },
    Function {
        mode: FnMode,
        modes: Box<[Mode]>,
        parameters: TypeArgsId,
        result: TypeId,
        throws: Option<TypeId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Instance {
    pub declaration: Span,
    pub owner: Option<TypeId>,
    /// Only the method's own (or free function's) type arguments.
    pub arguments: TypeArgsId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallEdge {
    pub caller: InstanceId,
    pub site: Span,
    pub callee: InstanceId,
}

#[derive(Clone, Debug)]
pub struct TypeSyntax {
    pub site: Span,
    pub ty: Option<TypeId>,
}

#[derive(Debug)]
struct Table<K, S = std::collections::hash_map::RandomState> {
    keys: HashMap<K, u32, S>,
    rows: Vec<K>,
    hits: usize,
}

impl<K, S: Default> Default for Table<K, S> {
    fn default() -> Self {
        Self {
            keys: HashMap::with_hasher(S::default()),
            rows: vec![],
            hits: 0,
        }
    }
}

impl<K: Clone + Eq + Hash, S: BuildHasher> Table<K, S> {
    fn intern(&mut self, key: K) -> u32 {
        match self.keys.entry(key) {
            Entry::Occupied(old) => {
                self.hits += 1;
                *old.get()
            }
            Entry::Vacant(row) => {
                let n = index(self.rows.len());
                self.rows.push(row.key().clone());
                row.insert(n);
                n
            }
        }
    }

    fn hit_rate(&self) -> f64 {
        self.hits as f64 / (self.hits + self.rows.len()).max(1) as f64
    }
}

#[derive(Debug, Default)]
struct Target {
    declarations: HashMap<Span, TypeId>,
    bodies: Range<usize>,
    syntax: Range<usize>,
    instances: Vec<InstanceId>,
    edges: Vec<CallEdge>,
    blocks: usize,
    planned: bool,
}

#[derive(Debug, Default)]
pub struct TypePool {
    owner: Owner,
    types: Table<TypeKey>,
    // Zero denotes empty. Row n contains the prefix and last item of n+1.
    args: Table<(TypeArgsId, TypeId)>,
    instances: Table<Instance>,
    syntax: Vec<TypeSyntax>,
    bodies: Vec<Body>,
    targets: BTreeMap<String, Target>,
}

impl TypePool {
    /// Record each target once. A changed program requires a fresh analysis.
    /// Plan evidence can survive a failed no-GC proof. Only Analysis::checked
    /// authorizes building a target, even if it has a complete instance list.
    pub fn record(
        &mut self,
        target: &str,
        program: &Program,
        facts: &Facts,
        native: Option<&Plan>,
    ) {
        assert!(!self.targets.contains_key(target), "duplicate target");
        let first_body = self.bodies.len();
        let first_syntax = self.syntax.len();
        let mut rows = Target {
            blocks: facts.blocks,
            ..Target::default()
        };
        record::collect(self, program, facts, native, &mut rows);
        rows.bodies = first_body..self.bodies.len();
        rows.syntax = first_syntax..self.syntax.len();
        self.targets.insert(target.into(), rows);
    }

    fn intern(&mut self, key: TypeKey) -> TypeId {
        TypeId(self.owner, self.types.intern(key))
    }

    fn empty(&self) -> TypeArgsId {
        TypeArgsId(self.owner, 0)
    }

    fn append(&mut self, prefix: TypeArgsId, item: TypeId) -> Option<TypeArgsId> {
        if prefix.0 != self.owner || prefix.1 as usize > self.args.rows.len() {
            return None;
        }
        self.resolve(item)?;
        Some(TypeArgsId(
            self.owner,
            self.args.intern((prefix, item)).checked_add(1)?,
        ))
    }

    pub fn resolve(&self, id: TypeId) -> Option<&TypeKey> {
        (id.0 == self.owner).then_some(())?;
        self.types.rows.get(id.1 as usize)
    }

    /// Open identity at a type or type-parameter declaration, even if unused.
    pub fn declaration(&self, target: &str, name: Span) -> Option<TypeId> {
        self.targets.get(target)?.declarations.get(&name).copied()
    }

    pub fn arguments(&self, mut id: TypeArgsId) -> Option<Vec<TypeId>> {
        (id.0 == self.owner).then_some(())?;
        let mut items = vec![];
        while id.1 != 0 {
            let &(prefix, last) = self.args.rows.get(id.1 as usize - 1)?;
            items.push(last);
            id = prefix;
        }
        items.reverse();
        Some(items)
    }

    pub fn bodies(&self, target: &str) -> impl Iterator<Item = (BodyId, &Body)> {
        self.targets
            .get(target)
            .into_iter()
            .flat_map(|t| t.bodies.clone())
            .map(|i| (BodyId(self.owner, index(i)), &self.bodies[i]))
    }

    pub fn body(&self, target: &str, id: BodyId) -> Option<&Body> {
        let range = &self.targets.get(target)?.bodies;
        (id.0 == self.owner && range.contains(&(id.1 as usize)))
            .then(|| &self.bodies[id.1 as usize])
    }

    pub fn syntax_nodes(&self, target: &str) -> impl Iterator<Item = (TypeSyntaxId, &TypeSyntax)> {
        self.targets
            .get(target)
            .into_iter()
            .flat_map(|t| t.syntax.clone())
            .map(|i| (TypeSyntaxId(self.owner, index(i)), &self.syntax[i]))
    }

    pub fn syntax(&self, target: &str, id: TypeSyntaxId) -> Option<&TypeSyntax> {
        let range = &self.targets.get(target)?.syntax;
        (id.0 == self.owner && range.contains(&(id.1 as usize)))
            .then(|| &self.syntax[id.1 as usize])
    }

    /// None distinguishes an unavailable plan from a library with zero instances.
    pub fn instances(&self, target: &str) -> Option<&[InstanceId]> {
        let t = self.targets.get(target)?;
        t.planned.then_some(&t.instances)
    }

    pub fn instance(&self, target: &str, id: InstanceId) -> Option<&Instance> {
        self.instances(target)?.contains(&id).then_some(())?;
        self.instances.rows.get(id.1 as usize)
    }

    pub fn edges(&self, target: &str) -> Option<&[CallEdge]> {
        let t = self.targets.get(target)?;
        t.planned.then_some(&t.edges)
    }

    /// Counts are for this snapshot. Body and syntax rows count once per
    /// target. Syntax counts source TypeRefs and interface references, with
    /// nested parts of a TypeRef in its semantic key (the AST stores only its
    /// outer span). Argument statistics count non-empty prefixes, including the
    /// prefixes of longer sequences. Empty sequences require no lookup.
    pub fn statistics(&self) -> serde_json::Value {
        let operands = self
            .bodies
            .iter()
            .flat_map(|b| b.operands())
            .map(|(_, v)| v);
        let targets = self.targets.values();
        serde_json::json!({
            "types": self.types.rows.len(),
            "type_hits": self.types.hits,
            "type_hit_rate": self.types.hit_rate(),
            "type_args": self.args.rows.len(),
            "type_args_hits": self.args.hits,
            "type_args_hit_rate": self.args.hit_rate(),
            "bodies": self.bodies.len(),
            "syntax": self.syntax.len(),
            "known_syntax": self.syntax.iter().filter(|s| s.ty.is_some()).count(),
            "operands": operands.clone().count(),
            "typed_operands": operands.clone().filter(|v| v.actual.is_some()).count(),
            "expected_operands": operands.filter(|v| v.expected.is_some()).count(),
            "blocks": targets.clone().map(|t| t.blocks).sum::<usize>(),
            "instances": self.instances.rows.len(),
            "instance_hits": self.instances.hits,
            "instance_hit_rate": self.instances.hit_rate(),
            "target_instances": targets.clone().map(|t| t.instances.len()).sum::<usize>(),
            "call_edges": targets.clone().map(|t| t.edges.len()).sum::<usize>(),
            "targets": self.targets.len(),
            "planned_targets": targets.filter(|t| t.planned).count(),
        })
    }
}
