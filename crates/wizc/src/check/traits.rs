//! The compiler-derived structural traits.
//!
//! Wizzy's operators never run user code ([ADR-0021]), so `Show`, `Eq`, `Ord`
//! `Hash`, `Data`, and `Copy` are supplied by the compiler and derived **structurally**: a type
//! has one exactly when everything it is made of has it. There is nothing to
//! write and nothing to forget — and because derivation is structural, the
//! answer is the same on every backend.
//!
//! They exist as *names* so that generic code can ask for them: a type
//! parameter supports only what every type supports until its bound says more.

use std::collections::BTreeSet;

use crate::check::types::{ModuleId, Ty};
use crate::check::world::World;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Trait {
    /// Has a text form, so `{x}` can interpolate it.
    Show,
    /// Has structural equality, so `==` works.
    Eq,
    /// Has a total order, so `<` and `sort` work.
    Ord,
    /// Can be a map key.
    Hash,
    /// Contains no language identity, so an identity may own it.
    Data,
    /// Can be used again after a value is read from it.
    Copy,
}

pub const ALL: [Trait; 6] = [
    Trait::Show,
    Trait::Eq,
    Trait::Ord,
    Trait::Hash,
    Trait::Data,
    Trait::Copy,
];

impl Trait {
    pub fn name(self) -> &'static str {
        match self {
            Trait::Show => "Show",
            Trait::Eq => "Eq",
            Trait::Ord => "Ord",
            Trait::Hash => "Hash",
            Trait::Data => "Data",
            Trait::Copy => "Copy",
        }
    }

    pub fn parse(name: &str) -> Option<Trait> {
        ALL.into_iter().find(|t| t.name() == name)
    }

    /// Bounds a bound implies: an ordering and a hash both induce equality, so
    /// `T: Ord` never needs `+ Eq` beside it.
    pub fn implied(self) -> &'static [Trait] {
        match self {
            Trait::Ord | Trait::Hash => &[Trait::Eq],
            Trait::Data => &[Trait::Copy],
            _ => &[],
        }
    }

    /// Why a type does not have this trait, in one clause.
    pub fn requirement(self) -> &'static str {
        match self {
            Trait::Show => "have a text form",
            Trait::Eq => "be compared with `==`",
            Trait::Ord => "be ordered",
            Trait::Hash => "be a map key",
            Trait::Data => "contain only identity-free data",
            Trait::Copy => "be copied",
        }
    }
}

/// Closes a written bound set under [`Trait::implied`].
pub fn close(bounds: impl IntoIterator<Item = Trait>) -> BTreeSet<Trait> {
    let mut out = BTreeSet::new();
    let mut work: Vec<Trait> = bounds.into_iter().collect();
    while let Some(t) = work.pop() {
        if out.insert(t) {
            work.extend(t.implied().iter().copied());
        }
    }
    out
}

/// Whether `ty` has `wanted`. `param_bounds` gives the bounds of the type
/// parameters in scope, which is the only thing that is not structural.
pub fn holds_from(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    param_bounds: &[BTreeSet<Trait>],
) -> bool {
    Table::solve(world, wanted, from)
        .of(ty)
        .holds(wanted, param_bounds)
}

/// The first component of `ty` that lacks `wanted` — what a diagnostic should
/// point at when a whole struct is rejected because one field is a `Float`.
pub fn blame_from(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    param_bounds: &[BTreeSet<Trait>],
) -> Option<Ty> {
    let table = Table::solve(world, wanted, from);
    if table.of(ty).holds(wanted, param_bounds) {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut node = BlameNode::Borrowed(ty);
    loop {
        if let Some(key) = node.nominal_key()
            && !seen.insert(key)
        {
            return Some(node.into_ty());
        }
        match node.descend(world, &table, wanted, param_bounds) {
            BlameDescent::Next(next) => node = next,
            BlameDescent::Leaf(ty) => return Some(ty),
        }
    }
}

#[cfg(test)]
fn holds(world: &World, ty: &Ty, wanted: Trait, bounds: &[BTreeSet<Trait>]) -> bool {
    holds_from(world, ModuleId(u32::MAX), ty, wanted, bounds)
}

#[cfg(test)]
fn blame(world: &World, ty: &Ty, wanted: Trait, bounds: &[BTreeSet<Trait>]) -> Option<Ty> {
    blame_from(world, ModuleId(u32::MAX), ty, wanted, bounds)
}

enum BlameNode<'a> {
    Borrowed(&'a Ty),
    Owned(Ty),
}

enum BlameDescent<'a> {
    Next(BlameNode<'a>),
    Leaf(Ty),
}

impl<'a> BlameNode<'a> {
    fn ty(&self) -> &Ty {
        match self {
            BlameNode::Borrowed(ty) => ty,
            BlameNode::Owned(ty) => ty,
        }
    }

    fn nominal_key(&self) -> Option<(bool, u32)> {
        match self.ty() {
            Ty::Struct(id, _) => Some((true, id.0)),
            Ty::Enum(id, _) => Some((false, id.0)),
            _ => None,
        }
    }

    fn into_ty(self) -> Ty {
        match self {
            BlameNode::Borrowed(ty) => ty.clone(),
            BlameNode::Owned(ty) => ty,
        }
    }

    fn descend(
        self,
        world: &World,
        table: &Table,
        wanted: Trait,
        param_bounds: &[BTreeSet<Trait>],
    ) -> BlameDescent<'a> {
        let fails = |ty: &Ty| !table.of(ty).holds(wanted, param_bounds);
        match self {
            BlameNode::Borrowed(ty) => {
                let next = match ty {
                    Ty::List(inner) | Ty::Deque(inner) => Some(BlameNode::Borrowed(inner.as_ref())),
                    Ty::Heap(inner) if !matches!(wanted, Trait::Ord | Trait::Hash) => {
                        Some(BlameNode::Borrowed(inner.as_ref()))
                    }
                    Ty::Heap(inner) if fails(inner) => Some(BlameNode::Borrowed(inner.as_ref())),
                    Ty::Set(inner) if wanted != Trait::Ord => {
                        Some(BlameNode::Borrowed(inner.as_ref()))
                    }
                    Ty::Set(inner) if fails(inner) => Some(BlameNode::Borrowed(inner.as_ref())),
                    Ty::Map(key, value) if wanted != Trait::Ord => Some(if fails(key) {
                        BlameNode::Borrowed(key.as_ref())
                    } else {
                        BlameNode::Borrowed(value.as_ref())
                    }),
                    Ty::Map(key, _) if fails(key) => Some(BlameNode::Borrowed(key.as_ref())),
                    Ty::Map(_, value) if fails(value) => Some(BlameNode::Borrowed(value.as_ref())),
                    Ty::Tuple(parts) => parts
                        .iter()
                        .find(|part| fails(part))
                        .map(BlameNode::Borrowed),
                    Ty::Struct(id, args) => {
                        let info = world.struct_info(*id);
                        (!info.is_opaque || info.module == table.from)
                            .then(|| {
                                info.fields
                                    .iter()
                                    .map(|(_, field)| field.instantiate(args))
                                    .find(|field| fails(field))
                            })
                            .flatten()
                            .map(BlameNode::Owned)
                    }
                    Ty::Enum(id, args) => {
                        let info = world.enum_info(*id);
                        (!info.is_opaque || info.module == table.from)
                            .then(|| {
                                info.variants
                                    .iter()
                                    .flat_map(|(_, payload)| payload)
                                    .map(|payload| payload.instantiate(args))
                                    .find(|payload| fails(payload))
                            })
                            .flatten()
                            .map(BlameNode::Owned)
                    }
                    _ => None,
                };
                next.map_or_else(|| BlameDescent::Leaf(ty.clone()), BlameDescent::Next)
            }
            BlameNode::Owned(ty) => match ty {
                Ty::List(inner) | Ty::Deque(inner) => BlameDescent::Next(BlameNode::Owned(*inner)),
                Ty::Heap(inner) if !matches!(wanted, Trait::Ord | Trait::Hash) => {
                    BlameDescent::Next(BlameNode::Owned(*inner))
                }
                Ty::Heap(inner) if fails(&inner) => BlameDescent::Next(BlameNode::Owned(*inner)),
                Ty::Heap(inner) => BlameDescent::Leaf(Ty::Heap(inner)),
                Ty::Set(inner) if wanted != Trait::Ord => {
                    BlameDescent::Next(BlameNode::Owned(*inner))
                }
                Ty::Set(inner) if fails(&inner) => BlameDescent::Next(BlameNode::Owned(*inner)),
                Ty::Set(inner) => BlameDescent::Leaf(Ty::Set(inner)),
                Ty::Map(key, value) if wanted != Trait::Ord => {
                    if fails(&key) {
                        BlameDescent::Next(BlameNode::Owned(*key))
                    } else {
                        BlameDescent::Next(BlameNode::Owned(*value))
                    }
                }
                Ty::Map(key, _value) if fails(&key) => BlameDescent::Next(BlameNode::Owned(*key)),
                Ty::Map(_key, value) if fails(&value) => {
                    BlameDescent::Next(BlameNode::Owned(*value))
                }
                Ty::Map(key, value) => BlameDescent::Leaf(Ty::Map(key, value)),
                Ty::Tuple(mut parts) => {
                    if let Some(index) = parts.iter().position(fails) {
                        BlameDescent::Next(BlameNode::Owned(parts.remove(index)))
                    } else {
                        BlameDescent::Leaf(Ty::Tuple(parts))
                    }
                }
                Ty::Struct(id, args) => {
                    let info = world.struct_info(id);
                    if info.is_opaque && info.module != table.from {
                        return BlameDescent::Leaf(Ty::Struct(id, args));
                    }
                    let next = info
                        .fields
                        .iter()
                        .map(|(_, field)| field.instantiate(&args))
                        .find(|field| fails(field));
                    next.map_or_else(
                        || BlameDescent::Leaf(Ty::Struct(id, args)),
                        |next| BlameDescent::Next(BlameNode::Owned(next)),
                    )
                }
                Ty::Enum(id, args) => {
                    let info = world.enum_info(id);
                    if info.is_opaque && info.module != table.from {
                        return BlameDescent::Leaf(Ty::Enum(id, args));
                    }
                    let next = info
                        .variants
                        .iter()
                        .flat_map(|(_, payload)| payload)
                        .map(|payload| payload.instantiate(&args))
                        .find(|payload| fails(payload));
                    next.map_or_else(
                        || BlameDescent::Leaf(Ty::Enum(id, args)),
                        |next| BlameDescent::Next(BlameNode::Owned(next)),
                    )
                }
                ty => BlameDescent::Leaf(ty),
            },
        }
    }
}

/// A declaration either cannot derive the trait, or needs every listed
/// parameter to have it.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Formula {
    Never,
    Params(BTreeSet<u32>),
}

impl Formula {
    fn never() -> Formula {
        Formula::Never
    }

    fn always() -> Formula {
        Formula::Params(BTreeSet::new())
    }

    fn param(index: u32) -> Formula {
        Formula::Params(BTreeSet::from([index]))
    }

    fn and(self, other: Formula) -> Formula {
        match (self, other) {
            (Formula::Never, _) | (_, Formula::Never) => Formula::Never,
            (Formula::Params(mut left), Formula::Params(right)) => {
                left.extend(right);
                Formula::Params(left)
            }
        }
    }

    fn holds(&self, wanted: Trait, param_bounds: &[BTreeSet<Trait>]) -> bool {
        match self {
            Formula::Never => false,
            Formula::Params(params) => params.iter().all(|index| {
                param_bounds
                    .get(*index as usize)
                    .is_some_and(|bounds| bounds.contains(&wanted))
            }),
        }
    }
}

struct Table {
    wanted: Trait,
    from: ModuleId,
    structs: Vec<Formula>,
    enums: Vec<Formula>,
}

enum FormulaStep<'a> {
    Visit(&'a Ty),
    Merge(usize),
}

impl Table {
    /// The greatest fixed point. From `always`, each finite formula can only
    /// gain requirements or become `never`, including under polymorphic recursion.
    fn solve(world: &World, wanted: Trait, from: ModuleId) -> Table {
        let mut table = Table {
            wanted,
            from,
            structs: vec![Formula::always(); world.structs.len()],
            enums: vec![Formula::always(); world.enums.len()],
        };
        loop {
            let mut changed = false;
            for index in 0..table.structs.len() {
                let info = &world.structs[index];
                let next = if info.is_opaque && info.module != from {
                    if wanted == Trait::Copy && !info.is_resource {
                        Formula::always()
                    } else {
                        Formula::never()
                    }
                } else if info.is_resource {
                    Formula::never()
                } else {
                    info.fields
                        .iter()
                        .fold(Formula::always(), |result, (_, ty)| {
                            result.and(table.of(ty))
                        })
                };
                changed |= replace(&mut table.structs[index], next);
            }
            for index in 0..table.enums.len() {
                let info = &world.enums[index];
                let next = if info.is_opaque && info.module != from {
                    if wanted == Trait::Copy {
                        Formula::always()
                    } else {
                        Formula::never()
                    }
                } else {
                    info.variants
                        .iter()
                        .flat_map(|(_, payload)| payload)
                        .fold(Formula::always(), |result, ty| result.and(table.of(ty)))
                };
                changed |= replace(&mut table.enums[index], next);
            }
            if !changed {
                return table;
            }
        }
    }

    fn of(&self, ty: &Ty) -> Formula {
        let mut steps = vec![FormulaStep::Visit(ty)];
        let mut values = Vec::new();
        while let Some(step) = steps.pop() {
            match step {
                FormulaStep::Merge(count) => {
                    let start = values.len() - count;
                    let merged = values
                        .split_off(start)
                        .into_iter()
                        .fold(Formula::always(), Formula::and);
                    values.push(merged);
                }
                FormulaStep::Visit(ty) => match ty {
                    // A prior error, divergence, and an unresolved variable already have
                    // their own diagnostic and do not create a second bound complaint.
                    Ty::Error | Ty::Never | Ty::Var(_) | Ty::Int | Ty::Bool | Ty::Str => {
                        values.push(Formula::always())
                    }
                    // ADR-0024 keeps Float out of map keys even after ADR-0058 made every
                    // Float finite.
                    Ty::Float if self.wanted == Trait::Hash => values.push(Formula::never()),
                    Ty::Float => values.push(Formula::always()),
                    // Runtime identities support none of the structural operation traits,
                    // and are never identity-free Data.
                    Ty::Fn(..) | Ty::Task(_) | Ty::Chan(_) if self.wanted == Trait::Copy => {
                        values.push(Formula::always())
                    }
                    Ty::Fn(..) | Ty::Task(_) | Ty::Chan(_) => values.push(Formula::never()),
                    // Map and Set equality/hashing ignore insertion order; neither has a
                    // language order worth guaranteeing.
                    Ty::Map(_, _) if self.wanted == Trait::Ord => values.push(Formula::never()),
                    Ty::Map(key, value) => {
                        steps.push(FormulaStep::Merge(2));
                        steps.push(FormulaStep::Visit(value));
                        steps.push(FormulaStep::Visit(key));
                    }
                    Ty::Set(_) if self.wanted == Trait::Ord => values.push(Formula::never()),
                    // A heap has no language order, and its identity is the
                    // multiset it holds rather than any key ([ADR-0094]).
                    Ty::Heap(_) if matches!(self.wanted, Trait::Ord | Trait::Hash) => {
                        values.push(Formula::never())
                    }
                    Ty::Set(inner) | Ty::List(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                        steps.push(FormulaStep::Visit(inner));
                    }
                    Ty::Tuple(parts) => {
                        steps.push(FormulaStep::Merge(parts.len()));
                        steps.extend(parts.iter().rev().map(FormulaStep::Visit));
                    }
                    Ty::Struct(id, args) => {
                        self.expand(&self.structs[id.0 as usize], args, &mut steps, &mut values);
                    }
                    Ty::Enum(id, args) => {
                        self.expand(&self.enums[id.0 as usize], args, &mut steps, &mut values);
                    }
                    Ty::Param(index) => values.push(Formula::param(*index)),
                },
            }
        }
        values.pop().unwrap_or_else(Formula::always)
    }

    fn expand<'a>(
        &self,
        formula: &Formula,
        args: &'a [Ty],
        steps: &mut Vec<FormulaStep<'a>>,
        values: &mut Vec<Formula>,
    ) {
        match formula {
            Formula::Never => values.push(Formula::never()),
            Formula::Params(params) => {
                let selected: Vec<&Ty> = params
                    .iter()
                    .filter_map(|index| args.get(*index as usize))
                    .collect();
                steps.push(FormulaStep::Merge(selected.len()));
                steps.extend(selected.into_iter().rev().map(FormulaStep::Visit));
            }
        }
    }
}

fn replace(slot: &mut Formula, next: Formula) -> bool {
    let changed = *slot != next;
    *slot = next;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        World::new()
    }

    #[test]
    fn scalars_derive_everything_except_a_float_hash() {
        let world = world();
        for t in ALL {
            assert!(holds(&world, &Ty::Int, t, &[]));
            assert!(holds(&world, &Ty::Str, t, &[]));
        }
        assert!(holds(&world, &Ty::Float, Trait::Ord, &[]));
        assert!(!holds(&world, &Ty::Float, Trait::Hash, &[]));
    }

    #[test]
    fn a_container_is_only_as_good_as_its_contents() {
        let world = world();
        let floats = Ty::List(Box::new(Ty::Float));
        assert!(holds(&world, &floats, Trait::Show, &[]));
        assert!(!holds(&world, &floats, Trait::Hash, &[]));
        assert_eq!(
            blame(&world, &floats, Trait::Hash, &[]),
            Some(Ty::Float),
            "the diagnostic should point at the Float, not the List"
        );
    }

    #[test]
    fn functions_have_only_copy() {
        let world = world();
        let f = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
        for t in ALL.into_iter().filter(|trait_| *trait_ != Trait::Copy) {
            assert!(!holds(&world, &f, t, &[]));
        }
        assert!(holds(&world, &f, Trait::Copy, &[]));
    }

    #[test]
    fn identity_handles_are_not_data() {
        let world = world();
        assert!(!holds(
            &world,
            &Ty::Task(Box::new(Ty::Int)),
            Trait::Data,
            &[]
        ));
        assert!(holds(
            &world,
            &Ty::Task(Box::new(Ty::Int)),
            Trait::Copy,
            &[]
        ));
        assert!(!holds(
            &world,
            &Ty::Chan(Box::new(Ty::Int)),
            Trait::Data,
            &[]
        ));
        assert!(holds(
            &world,
            &Ty::Chan(Box::new(Ty::Int)),
            Trait::Copy,
            &[]
        ));
        assert!(holds(
            &world,
            &Ty::List(Box::new(Ty::Int)),
            Trait::Data,
            &[]
        ));
        assert!(!holds(
            &world,
            &Ty::List(Box::new(Ty::Chan(Box::new(Ty::Int)))),
            Trait::Data,
            &[]
        ));
    }

    #[test]
    fn a_type_parameter_has_exactly_its_bounds() {
        let world = world();
        let bounds = [close([Trait::Ord])];
        assert!(holds(&world, &Ty::Param(0), Trait::Ord, &bounds));
        assert!(
            holds(&world, &Ty::Param(0), Trait::Eq, &bounds),
            "Ord induces Eq"
        );
        assert!(!holds(&world, &Ty::Param(0), Trait::Hash, &bounds));
        assert!(!holds(&world, &Ty::Param(0), Trait::Show, &bounds));
        assert!(!holds(&world, &Ty::Param(0), Trait::Data, &bounds));
        assert!(!holds(&world, &Ty::Param(0), Trait::Copy, &bounds));

        let data = [close([Trait::Data])];
        assert!(holds(&world, &Ty::Param(0), Trait::Copy, &data));
    }

    #[test]
    fn option_of_float_follows_its_payload() {
        let world = world();
        let opt_float = Ty::Enum(world.option, vec![Ty::Float]);
        assert!(holds(&world, &opt_float, Trait::Ord, &[]));
        assert!(!holds(&world, &opt_float, Trait::Hash, &[]));
        let opt_int = Ty::Enum(world.option, vec![Ty::Int]);
        assert!(holds(&world, &opt_int, Trait::Hash, &[]));
    }

    #[test]
    fn desc_has_exactly_its_payloads_traits() {
        let world = world();
        let desc_int = Ty::Enum(world.desc, vec![Ty::Int]);
        for derived in ALL {
            assert!(holds(&world, &desc_int, derived, &[]), "{derived:?}");
        }

        let desc_float = Ty::Enum(world.desc, vec![Ty::Float]);
        assert!(holds(&world, &desc_float, Trait::Ord, &[]));
        assert!(!holds(&world, &desc_float, Trait::Hash, &[]));

        let function = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
        let desc_function = Ty::Enum(world.desc, vec![function]);
        for derived in ALL.into_iter().filter(|trait_| *trait_ != Trait::Copy) {
            assert!(!holds(&world, &desc_function, derived, &[]), "{derived:?}");
        }
        assert!(holds(&world, &desc_function, Trait::Copy, &[]));
    }

    #[test]
    fn maps_are_never_ordered() {
        let world = world();
        let map = Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int));
        assert!(holds(&world, &map, Trait::Hash, &[]));
        assert!(!holds(&world, &map, Trait::Ord, &[]));
    }

    #[test]
    fn sets_are_unordered_and_deques_follow_their_elements() {
        let world = world();
        let set = Ty::Set(Box::new(Ty::Int));
        assert!(holds(&world, &set, Trait::Hash, &[]));
        assert!(!holds(&world, &set, Trait::Ord, &[]));

        let deque = Ty::Deque(Box::new(Ty::Int));
        assert!(holds(&world, &deque, Trait::Ord, &[]));
        assert!(holds(&world, &deque, Trait::Hash, &[]));
    }

    #[test]
    fn deeply_nested_trait_solving_and_blame_fit_a_small_host_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let world = world();
                let leaf = Ty::Fn(Vec::new(), Box::new(Ty::Int));
                let mut ty = leaf.clone();
                for _ in 0..100_000 {
                    ty = Ty::List(Box::new(ty));
                }

                assert!(!holds(&world, &ty, Trait::Data, &[]));
                assert_eq!(blame(&world, &ty, Trait::Data, &[]), Some(leaf));

                while let Ty::List(inner) = ty {
                    ty = *inner;
                }
            })
            .expect("small-stack trait worker starts")
            .join()
            .expect("trait solving stays off the host stack");
    }

    #[test]
    fn opacity_replaces_structural_traits_with_the_public_copy_contract() {
        let mut world = world();
        let desc = world.desc;
        world.enums[desc.0 as usize].is_opaque = true;
        let ty = Ty::Enum(desc, vec![Ty::Int]);

        for trait_ in ALL.into_iter().filter(|trait_| *trait_ != Trait::Copy) {
            assert!(!holds(&world, &ty, trait_, &[]), "{trait_:?}");
        }
        assert!(holds(&world, &ty, Trait::Copy, &[]));
        assert_eq!(blame(&world, &ty, Trait::Show, &[]), Some(ty.clone()));

        let owner = world.enum_info(desc).module;
        for trait_ in ALL {
            assert!(holds_from(&world, owner, &ty, trait_, &[]), "{trait_:?}");
        }

        let range = world.range;
        world.structs[range.0 as usize].is_opaque = true;
        world.structs[range.0 as usize].is_resource = true;
        let resource = Ty::Struct(range, Vec::new());
        assert!(!holds(&world, &resource, Trait::Copy, &[]));
    }
}
