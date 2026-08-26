//! The four derived traits.
//!
//! Wizzy's operators never run user code ([ADR-0021]), so `Show`, `Eq`, `Ord`
//! and `Hash` are supplied by the compiler and derived **structurally**: a type
//! has one exactly when everything it is made of has it. There is nothing to
//! write and nothing to forget — and because derivation is structural, the
//! answer is the same on every backend.
//!
//! They exist as *names* so that generic code can ask for them: a type
//! parameter supports only what every type supports until its bound says more.

use std::collections::BTreeSet;

use crate::check::types::Ty;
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
}

pub const ALL: [Trait; 4] = [Trait::Show, Trait::Eq, Trait::Ord, Trait::Hash];

impl Trait {
    pub fn name(self) -> &'static str {
        match self {
            Trait::Show => "Show",
            Trait::Eq => "Eq",
            Trait::Ord => "Ord",
            Trait::Hash => "Hash",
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
pub fn holds(world: &World, ty: &Ty, wanted: Trait, param_bounds: &[BTreeSet<Trait>]) -> bool {
    let mut seen = Vec::new();
    holds_inner(world, ty, wanted, param_bounds, &mut seen)
}

/// The first component of `ty` that lacks `wanted` — what a diagnostic should
/// point at when a whole struct is rejected because one field is a `Float`.
pub fn blame(
    world: &World,
    ty: &Ty,
    wanted: Trait,
    param_bounds: &[BTreeSet<Trait>],
) -> Option<Ty> {
    if holds(world, ty, wanted, param_bounds) {
        return None;
    }
    for part in components(world, ty) {
        if !holds(world, &part, wanted, param_bounds) {
            return blame(world, &part, wanted, param_bounds).or(Some(part));
        }
    }
    Some(ty.clone())
}

fn components(world: &World, ty: &Ty) -> Vec<Ty> {
    match ty {
        Ty::List(t) | Ty::Set(t) | Ty::Deque(t) => vec![(**t).clone()],
        Ty::Map(k, v) => vec![(**k).clone(), (**v).clone()],
        Ty::Tuple(elems) => elems.clone(),
        Ty::Struct(id, args) => world
            .struct_info(*id)
            .fields
            .iter()
            .map(|(_, t)| t.instantiate(args))
            .collect(),
        Ty::Enum(id, args) => world
            .enum_info(*id)
            .variants
            .iter()
            .flat_map(|(_, payload)| payload.iter().map(|t| t.instantiate(args)))
            .collect(),
        _ => Vec::new(),
    }
}

fn holds_inner(
    world: &World,
    ty: &Ty,
    wanted: Trait,
    param_bounds: &[BTreeSet<Trait>],
    seen: &mut Vec<(bool, u32)>,
) -> bool {
    match ty {
        // A prior error, and divergence, unify with anything and prove nothing.
        Ty::Error | Ty::Never => true,
        Ty::Int | Ty::Bool | Ty::Str => true,
        // ADR-0024 keeps Float out of map keys even after ADR-0058 made every
        // Float finite.
        Ty::Float => wanted != Trait::Hash,
        // A task handle and a channel are identities, not data: showing, comparing
        // or hashing one would be comparing two names for the same running thing.
        Ty::Fn(..) | Ty::Task(_) | Ty::Chan(_) => false,
        // A map's equality ignores insertion order, so its hash must too; and
        // there is no order on maps worth guaranteeing.
        Ty::Map(k, v) => {
            wanted != Trait::Ord
                && holds_inner(world, k, wanted, param_bounds, seen)
                && holds_inner(world, v, wanted, param_bounds, seen)
        }
        // Set equality and hashing ignore insertion order, as Map's do. A
        // collection without a meaningful sequence has no language order.
        Ty::Set(t) => wanted != Trait::Ord && holds_inner(world, t, wanted, param_bounds, seen),
        Ty::List(t) | Ty::Deque(t) => holds_inner(world, t, wanted, param_bounds, seen),
        Ty::Tuple(elems) => elems
            .iter()
            .all(|t| holds_inner(world, t, wanted, param_bounds, seen)),
        Ty::Struct(id, args) => {
            // A resource is a thing the world holds, not data: comparing,
            // ordering or hashing one would be about its identity, and
            // showing it would invite logging a handle.
            if world.struct_info(*id).is_resource {
                return false;
            }
            if seen.contains(&(true, id.0)) {
                return true;
            }
            seen.push((true, id.0));
            let ok =
                world.struct_info(*id).fields.iter().all(|(_, t)| {
                    holds_inner(world, &t.instantiate(args), wanted, param_bounds, seen)
                });
            seen.pop();
            ok
        }
        Ty::Enum(id, args) => {
            if seen.contains(&(false, id.0)) {
                return true;
            }
            seen.push((false, id.0));
            let ok = world.enum_info(*id).variants.iter().all(|(_, payload)| {
                payload
                    .iter()
                    .all(|t| holds_inner(world, &t.instantiate(args), wanted, param_bounds, seen))
            });
            seen.pop();
            ok
        }
        Ty::Param(index) => param_bounds
            .get(*index as usize)
            .is_some_and(|bounds| bounds.contains(&wanted)),
        // Still an inference variable: the mismatch that left it unresolved is
        // already reported, so claiming the trait avoids a second complaint.
        Ty::Var(_) => true,
    }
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
    fn functions_have_none_of_them() {
        let world = world();
        let f = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
        for t in ALL {
            assert!(!holds(&world, &f, t, &[]));
        }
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
}
