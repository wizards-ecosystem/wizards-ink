//! Every value an image compares, orders, hashes or shows has the trait for it: traits are
//! structural and static, so an engine meets no value it cannot compare.

use std::collections::{BTreeMap, BTreeSet};

use crate::code::{Binding, Op, Reg, Shape, Type, TypeId, Types};
use crate::ids::Close;
use crate::image::MAX_GENERICS;
use crate::run_world::RunWorld;
use crate::types::{Context, Generic, catalogue};

use super::{BodyId, CodeLocation, InvalidBytecode, Program};

const LACKS: &str = "a value that is compared, ordered, hashed or shown has the trait for it";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(super) enum Trait {
    Eq,
    Ord,
    Hash,
    Show,
}

impl Trait {
    fn of(bound: &str) -> Option<Self> {
        match bound {
            "Eq" => Some(Self::Eq),
            "Ord" => Some(Self::Ord),
            "Hash" => Some(Self::Hash),
            _ => None,
        }
    }
}

/// A set of type parameters, of which a declaration has at most [`MAX_GENERICS`].
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Params([u64; 4]);

const _: () = assert!(MAX_GENERICS == 4 * u64::BITS);

impl Params {
    fn insert(&mut self, index: u32) {
        self.0[(index / 64) as usize] |= 1 << (index % 64);
    }

    fn contains(self, index: u32) -> bool {
        self.0
            .get((index / 64) as usize)
            .is_some_and(|word| word & (1 << (index % 64)) != 0)
    }

    fn with(self, other: Self) -> Self {
        Self(std::array::from_fn(|at| self.0[at] | other.0[at]))
    }

    fn without(self, other: Self) -> Self {
        Self(std::array::from_fn(|at| self.0[at] & !other.0[at]))
    }
}

/// The type parameters a type's trait depends on, or `None` when no instance has it.
type Formula = Option<Params>;

/// The traits an instruction asks of what it reads: a number compares by its own instruction, even
/// where its type has no order.
pub(super) fn asked(types: &Types, op: Op, state: &[Type], asked: &mut Vec<(TypeId, Trait)>) {
    let mut ask = |reg: Reg, wanted| {
        let ty = state.get(reg as usize).copied().and_then(Type::id);
        asked.extend(
            ty.filter(|&ty| types.rep(ty).scalar().is_none())
                .map(|ty| (ty, wanted)),
        );
    };
    match op {
        Op::Eq(_, left, right) | Op::Ne(_, left, right) => {
            ask(left, Trait::Eq);
            ask(right, Trait::Eq);
        }
        Op::Lt(_, left, right)
        | Op::Le(_, left, right)
        | Op::Gt(_, left, right)
        | Op::Ge(_, left, right) => {
            ask(left, Trait::Ord);
            ask(right, Trait::Ord);
        }
        Op::Format(_, source, _) => ask(source, Trait::Show),
        Op::Concat(_, start, count) => {
            (start..start + count).for_each(|reg| ask(reg, Trait::Show));
        }
        _ => {}
    }
}

/// The types, then the structs and the enums, each with what reads its formula, and as which of its
/// type arguments where only some may count.
struct Graph<'program> {
    types: &'program Types,
    world: &'program RunWorld,
    readers: Vec<Vec<(usize, Option<u32>)>>,
}

impl<'program> Graph<'program> {
    fn of(types: &'program Types, world: &'program RunWorld) -> Self {
        let mut graph = Self {
            types,
            world,
            readers: vec![Vec::new(); types.len() + world.structs.len() + world.enums.len()],
        };
        for (at, shape) in types.shapes().iter().enumerate() {
            if let (Shape::Struct(_, args) | Shape::Enum(_, args), Some(declaration)) =
                (shape, graph.declaration(shape))
            {
                graph.readers[declaration].push((at, None));
                for (index, arg) in (0..).zip(args) {
                    graph.readers[arg.0 as usize].push((at, Some(index)));
                }
            } else if !shown_whole(shape) {
                for part in shape.components() {
                    graph.readers[part.0 as usize].push((at, None));
                }
            }
        }
        for at in types.len()..graph.readers.len() {
            for field in graph.fields(at) {
                graph.readers[field.0 as usize].push((at, None));
            }
        }
        graph
    }

    fn declaration(&self, shape: &Shape) -> Option<usize> {
        match shape {
            Shape::Struct(id, _) if catalogue::opaque(*id) => None,
            Shape::Struct(id, _) => Some(self.types.len() + id.0 as usize),
            Shape::Enum(id, _) => Some(self.types.len() + self.world.structs.len() + id.0 as usize),
            _ => None,
        }
    }

    fn fields(&self, declaration: usize) -> Vec<TypeId> {
        let id = declaration - self.types.len();
        match id.checked_sub(self.world.structs.len()) {
            None => self.world.structs[id].field_types.clone(),
            Some(id) => self.world.enums[id]
                .payloads
                .iter()
                .flatten()
                .copied()
                .collect(),
        }
    }

    /// Each formula for one trait, the greatest that the types' parts allow. A change reaches its
    /// readers alone and is merged into theirs, so a declaration's fields are never walked again.
    fn formulas(&self, wanted: Trait) -> Vec<Formula> {
        let mut formulas: Vec<Formula> = self
            .types
            .shapes()
            .iter()
            .map(|shape| match *shape {
                Shape::Param(index) => {
                    let mut needed = Params::default();
                    needed.insert(index);
                    Some(needed)
                }
                _ => has(shape, wanted).then(Params::default),
            })
            .collect();
        formulas.resize(self.readers.len(), Some(Params::default()));
        let mut pending: Vec<usize> = (0..formulas.len())
            .filter(|&at| formulas[at] != Some(Params::default()))
            .collect();
        while let Some(at) = pending.pop() {
            for &(reader, argument) in &self.readers[at] {
                let Some(known) = formulas[reader] else {
                    continue;
                };
                let joined = self
                    .part(at, (reader, argument), &formulas)
                    .map(|part| known.with(part));
                if joined != formulas[reader] {
                    formulas[reader] = joined;
                    pending.push(reader);
                }
            }
        }
        formulas
    }

    /// What `at`'s formula adds to a reader's.
    fn part(
        &self,
        at: usize,
        (reader, argument): (usize, Option<u32>),
        formulas: &[Formula],
    ) -> Formula {
        let Some(shape @ (Shape::Struct(_, args) | Shape::Enum(_, args))) =
            self.types.shapes().get(reader)
        else {
            return formulas[at];
        };
        let needed = formulas[self.declaration(shape)?]?;
        match argument {
            Some(index) if needed.contains(index) => formulas[at],
            Some(_) => Some(Params::default()),
            None => (0..)
                .zip(args)
                .filter(|&(index, _)| needed.contains(index))
                .try_fold(Params::default(), |known, (_, arg)| {
                    Some(known.with(formulas[arg.0 as usize]?))
                }),
        }
    }
}

/// Whether a value of the shape, no declaration known, is shown without its parts.
fn shown_whole(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Struct(..)
            | Shape::Callable(..)
            | Shape::Closure(..)
            | Shape::Task(_)
            | Shape::Chan(_)
    )
}

/// Whether a shape itself, its parts aside, allows the trait. Both engines show every value but a
/// dictionary.
fn has(shape: &Shape, wanted: Trait) -> bool {
    match shape {
        Shape::Dict(..) => false,
        _ if wanted == Trait::Show => true,
        Shape::Task(_)
        | Shape::Chan(_)
        | Shape::Callable(..)
        | Shape::Closure(..)
        | Shape::Raw(_) => false,
        Shape::Struct(id, _) => !catalogue::opaque(*id),
        Shape::Float => wanted != Trait::Hash,
        Shape::Map(..) | Shape::Set(_) => wanted != Trait::Ord,
        Shape::Heap(_) => wanted == Trait::Eq,
        _ => true,
    }
}

/// A body or, after them all, a conformance: the traits it asks of its type parameters, those its
/// namers have yet to answer, and each node that names it with those parameters bound.
#[derive(Default)]
struct Node {
    asked: [Params; 4],
    unanswered: [Params; 4],
    named: Vec<(usize, CodeLocation, Binding)>,
}

struct Solver<'program> {
    graph: Graph<'program>,
    formulas: BTreeMap<Trait, Vec<Formula>>,
    nodes: Vec<Node>,
    pending: BTreeSet<usize>,
}

impl Solver<'_> {
    fn ask(
        &mut self,
        node: usize,
        (ty, wanted): (TypeId, Trait),
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        let formulas = self
            .formulas
            .entry(wanted)
            .or_insert_with(|| self.graph.formulas(wanted));
        let needed = site.present(formulas[ty.0 as usize], LACKS)?;
        let known = &mut self.nodes[node];
        let at = wanted as usize;
        let new = needed.without(known.asked[at]);
        if new != Params::default() {
            known.asked[at] = known.asked[at].with(new);
            known.unanswered[at] = known.unanswered[at].with(new);
            self.pending.insert(node);
        }
        Ok(())
    }
}

/// What the type walk found of a program's bodies.
#[derive(Default)]
pub(super) struct Found {
    pub(super) asked: Vec<(BodyId, usize, TypeId, Trait)>,
    pub(super) uses: Vec<(BodyId, usize, Generic, Binding)>,
    /// How many types `uses` binds.
    pub(super) bound: usize,
    /// Each conformance's bodies, their type parameters bound over the conformance's.
    pub(super) arms: Vec<(usize, BodyId, Binding)>,
}

pub(super) fn verify(
    program: &Program,
    context: &Context<'_>,
    found: Found,
) -> Result<(), InvalidBytecode> {
    let bodies = program.bodies.len();
    let at = |body: BodyId, pc| CodeLocation::in_body(body.0 as usize).at(pc);
    let mut asked: Vec<(usize, (TypeId, Trait), CodeLocation)> = found
        .asked
        .into_iter()
        .map(|(body, pc, ty, wanted)| (body.0 as usize, (ty, wanted), at(body, pc)))
        .collect();
    let mut nodes: Vec<Node> = Vec::new();
    nodes.resize_with(bodies + program.conformances.len(), Node::default);
    for (conformance, body, binding) in found.arms {
        let maker = (bodies + conformance, CodeLocation::default(), binding);
        nodes[body.0 as usize].named.push(maker);
    }
    for (body, pc, generic, binding) in found.uses {
        let (namer, site) = (body.0 as usize, at(body, pc));
        let (target, binding) = match generic {
            Generic::Body(target) => (target.0 as usize, binding),
            Generic::Conformance(target) => (bodies + target as usize, binding),
            Generic::Struct(id) => {
                let info = program.world.struct_info(id);
                let Some(Close::Fn(close)) = info.close else {
                    continue;
                };
                let target = program.fns[close.0 as usize];
                let mut types = context.types.borrow_mut();
                let (Some(args), Some(resource)) = (
                    binding.args(info.generics),
                    program.body(target).entry.first().and_then(|ty| ty.id()),
                ) else {
                    continue;
                };
                let instance = types.intern(Shape::Struct(id, args));
                let mut closer = Binding::default();
                types.bind(resource, instance, &mut closer);
                (target.0 as usize, closer)
            }
            Generic::Builtin(id) => {
                let signature = context.builtin(id);
                for (index, bound) in signature.into_iter().flat_map(|row| row.bounds) {
                    if let (Some(wanted), Some(ty)) = (Trait::of(bound), binding.get(index)) {
                        asked.push((namer, (ty, wanted), site));
                    }
                }
                continue;
            }
        };
        nodes[target].named.push((namer, site, binding));
    }
    let types = context.types.borrow();
    let mut solver = Solver {
        graph: Graph::of(&types, &program.world),
        formulas: BTreeMap::new(),
        nodes,
        pending: BTreeSet::new(),
    };
    for (node, wanted, site) in asked {
        solver.ask(node, wanted, site)?;
    }
    while let Some(node) = solver.pending.pop_first() {
        let unanswered = std::mem::take(&mut solver.nodes[node].unanswered);
        let named = std::mem::take(&mut solver.nodes[node].named);
        for (namer, site, binding) in &named {
            for (index, ty) in binding.iter() {
                for wanted in [Trait::Eq, Trait::Ord, Trait::Hash, Trait::Show] {
                    if unanswered[wanted as usize].contains(index) {
                        solver.ask(*namer, (ty, wanted), *site)?;
                    }
                }
            }
        }
        solver.nodes[node].named = named;
    }
    Ok(())
}
