//! Every value an image compares, orders, hashes or shows has the trait for it: traits are
//! structural and static, so an engine meets no value it cannot compare.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::code::{Binding, Op, Reg, Shape, Type, TypeId, Types};
use crate::ids::Close;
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

/// The type parameters a type's trait depends on, or `None` when no instance has it.
type Formula = Option<BTreeSet<u32>>;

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

/// Each declaration's formula for one trait, the greatest that its fields allow.
struct Formulas {
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

impl Formulas {
    fn of(types: &Types, world: &RunWorld, wanted: Trait) -> Self {
        let mut formulas = Self {
            structs: vec![Some(BTreeSet::new()); world.structs.len()],
            enums: vec![Some(BTreeSet::new()); world.enums.len()],
        };
        let structs = world.structs.len();
        let fields = |declaration: usize| -> Vec<TypeId> {
            match declaration.checked_sub(structs) {
                None => world.structs[declaration].field_types.clone(),
                Some(id) => world.enums[id].payloads.iter().flatten().copied().collect(),
            }
        };
        let mut readers = vec![Vec::new(); structs + world.enums.len()];
        for declaration in 0..readers.len() {
            let mut pending = fields(declaration);
            let mut seen = HashSet::new();
            while let Some(ty) = pending.pop() {
                if !seen.insert(ty) {
                    continue;
                }
                let shape = types.shape(ty);
                pending.extend(shape.components());
                match shape {
                    Shape::Struct(id, _) => readers[id.0 as usize].push(declaration),
                    Shape::Enum(id, _) => readers[structs + id.0 as usize].push(declaration),
                    _ => {}
                }
            }
        }
        let mut pending: BTreeSet<usize> = (0..readers.len()).collect();
        while let Some(declaration) = pending.pop_first() {
            let mut needed = Some(BTreeSet::new());
            for field in fields(declaration) {
                needed = needed.and_then(|needed| formulas.with(types, field, wanted, needed));
            }
            let known = match declaration.checked_sub(structs) {
                None => &mut formulas.structs[declaration],
                Some(id) => &mut formulas.enums[id],
            };
            if *known != needed {
                *known = needed;
                pending.extend(&readers[declaration]);
            }
        }
        formulas
    }

    /// `needed` and the parameters `ty` needs to have the trait.
    fn with(
        &self,
        types: &Types,
        ty: TypeId,
        wanted: Trait,
        mut needed: BTreeSet<u32>,
    ) -> Formula {
        let mut pending = vec![ty];
        let mut seen = HashSet::new();
        while let Some(ty) = pending.pop() {
            if !seen.insert(ty) {
                continue;
            }
            let shape = types.shape(ty);
            let (formula, args) = match shape {
                Shape::Param(index) => {
                    needed.insert(*index);
                    continue;
                }
                _ if !has(shape, wanted) => return None,
                Shape::Struct(id, _) if catalogue::opaque(*id) => continue,
                Shape::Struct(id, args) => (&self.structs[id.0 as usize], args),
                Shape::Enum(id, args) => (&self.enums[id.0 as usize], args),
                Shape::Callable(..) | Shape::Closure(..) | Shape::Task(_) | Shape::Chan(_) => {
                    continue;
                }
                _ => {
                    pending.extend(shape.components());
                    continue;
                }
            };
            pending.extend(
                formula
                    .as_ref()?
                    .iter()
                    .filter_map(|&index| args.get(index as usize)),
            );
        }
        Some(needed)
    }
}

/// Whether a shape itself, its parts aside, allows the trait. Both engines show every value but a
/// dictionary.
fn has(shape: &Shape, wanted: Trait) -> bool {
    match shape {
        Shape::Dict(..) => false,
        _ if wanted == Trait::Show => true,
        Shape::Task(_) | Shape::Chan(_) | Shape::Callable(..) | Shape::Closure(..) => false,
        Shape::Struct(id, _) => !catalogue::opaque(*id),
        Shape::Float => wanted != Trait::Hash,
        Shape::Raw(_) => false,
        Shape::Map(..) | Shape::Set(_) => wanted != Trait::Ord,
        Shape::Heap(_) => wanted == Trait::Eq,
        _ => true,
    }
}

/// A body or, after them all, a conformance: the traits it asks of its type parameters, and each
/// node that names it with those parameters bound.
#[derive(Default)]
struct Node {
    asked: BTreeSet<(u32, Trait)>,
    named: Vec<(usize, CodeLocation, Binding)>,
}

struct Solver<'program> {
    types: &'program Types,
    world: &'program RunWorld,
    formulas: BTreeMap<Trait, Formulas>,
    solved: HashMap<(TypeId, Trait), Formula>,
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
        let (types, world) = (self.types, self.world);
        let formulas = &mut self.formulas;
        let formula = self.solved.entry((ty, wanted)).or_insert_with(|| {
            formulas
                .entry(wanted)
                .or_insert_with(|| Formulas::of(types, world, wanted))
                .with(types, ty, wanted, BTreeSet::new())
        });
        site.require(formula.is_some(), LACKS)?;
        let known = &mut self.nodes[node].asked;
        let before = known.len();
        known.extend(formula.iter().flatten().map(|&index| (index, wanted)));
        if known.len() != before {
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
        types: &types,
        world: &program.world,
        formulas: BTreeMap::new(),
        solved: HashMap::new(),
        nodes,
        pending: BTreeSet::new(),
    };
    for (node, wanted, site) in asked {
        solver.ask(node, wanted, site)?;
    }
    while let Some(node) = solver.pending.pop_first() {
        let asked = solver.nodes[node].asked.clone();
        let named = std::mem::take(&mut solver.nodes[node].named);
        for (namer, site, binding) in &named {
            for &(index, wanted) in &asked {
                if let Some(ty) = binding.get(index) {
                    solver.ask(*namer, (ty, wanted), *site)?;
                }
            }
        }
        solver.nodes[node].named = named;
    }
    Ok(())
}
