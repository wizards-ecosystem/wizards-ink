//! The compiler-derived structural traits.
//!
//! Wizzy's operators never run user code ([ADR-0021]), so `Show`, `Eq`, `Ord`
//! `Hash`, `Data`, `Transfer`, and `Copy` are supplied by the compiler and derived **structurally**: a type
//! has one exactly when everything it is made of has it. There is nothing to
//! write and nothing to forget, and because derivation is structural, the
//! answer is the same on every backend.
//!
//! They exist as *names* so that generic code can ask for them: a type
//! parameter supports only what every type supports until its bound says more.

mod blame;
mod bounds;
mod formula;
mod policy;
mod solver;
mod tables;

#[cfg(test)]
mod metering_tests;

pub use bounds::TraitSet;

use crate::check::types::materialize::{Controlled, Ordinary, ordinary};
use crate::check::types::{ModuleId, Ty};
use crate::check::world::World;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerError, CompilerRequest};

use policy::Policy;
use solver::Table;
pub(in crate::check) use tables::{OpaqueOwners, TableCache};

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
    /// May cross to another task: copied when it is `Data`, otherwise moved.
    Transfer,
    /// Can be used again after a value is read from it.
    Copy,
}

pub const ALL: [Trait; 7] = [
    Trait::Show,
    Trait::Eq,
    Trait::Ord,
    Trait::Hash,
    Trait::Data,
    Trait::Transfer,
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
            Trait::Transfer => "Transfer",
            Trait::Copy => "Copy",
        }
    }

    pub fn parse(name: &str) -> Option<Trait> {
        ordinary(bounds::parse_with(name, &Ordinary))
    }

    pub(crate) fn parse_in(
        budget: &dyn Budget,
        name: &str,
    ) -> Result<Option<Trait>, CompilerError> {
        bounds::parse_with(name, &Controlled(budget))
    }

    /// Bounds a bound implies: an ordering and a hash both induce equality, so
    /// `T: Ord` never needs `+ Eq` beside it.
    pub fn implied(self) -> &'static [Trait] {
        match self {
            Trait::Ord | Trait::Hash => &[Trait::Eq],
            Trait::Data => &[Trait::Transfer, Trait::Copy],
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
            Trait::Transfer => "cross between tasks",
            Trait::Copy => "be copied",
        }
    }
}

/// Closes a written bound set under [`Trait::implied`].
pub fn close(values: impl IntoIterator<Item = Trait>) -> TraitSet {
    ordinary(bounds::close_with(values, &Ordinary))
}

pub(crate) fn close_in(budget: &dyn Budget, values: &[Trait]) -> Result<TraitSet, CompilerError> {
    bounds::close_with(values.iter().copied(), &Controlled(budget))
}

/// Whether `ty` has `wanted` in the given module and generic bounds.
pub fn holds_from(
    request: &CompilerRequest,
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Result<bool, CompilerError> {
    holds_from_in(request.control(), world, from, ty, wanted, bounds)
}

/// The first component that lacks `wanted`, in declaration order.
pub fn blame_from(
    request: &CompilerRequest,
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Result<Option<Ty>, CompilerError> {
    blame_from_in(request.control(), world, from, ty, wanted, bounds)
}

pub(crate) fn holds_from_in(
    budget: &dyn Budget,
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Result<bool, CompilerError> {
    holds_with(world, from, ty, wanted, bounds, &Controlled(budget))
}

pub(crate) fn blame_from_in(
    budget: &dyn Budget,
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Result<Option<Ty>, CompilerError> {
    blame_with(world, from, ty, wanted, bounds, &Controlled(budget))
}

pub(in crate::check) fn holds_from_ordinary(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> bool {
    ordinary(holds_with(world, from, ty, wanted, bounds, &Ordinary))
}

pub(in crate::check) fn blame_from_ordinary(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Option<Ty> {
    ordinary(blame_with(world, from, ty, wanted, bounds, &Ordinary))
}

fn holds_with<M: Policy>(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
    meter: &M,
) -> Result<bool, M::Error> {
    let table = world.trait_tables().solve(world, wanted, from, meter)?;
    let result = table.table().holds(ty, bounds, meter)?;
    table.release(meter)?;
    meter.poll()?;
    Ok(result)
}

fn blame_with<M: Policy>(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
    meter: &M,
) -> Result<Option<Ty>, M::Error> {
    let table = world.trait_tables().solve(world, wanted, from, meter)?;
    let result = blame::find(world, table.table(), ty, bounds, meter)?;
    table.release(meter)?;
    meter.poll()?;
    Ok(result)
}

#[cfg(test)]
fn holds_at(world: &World, from: ModuleId, ty: &Ty, wanted: Trait, bounds: &[TraitSet]) -> bool {
    let budget = crate::compiler_control::CompilerControl::new(Default::default());
    holds_from_in(&budget, world, from, ty, wanted, bounds).unwrap()
}

#[cfg(test)]
fn holds(world: &World, ty: &Ty, wanted: Trait, bounds: &[TraitSet]) -> bool {
    holds_at(world, ModuleId(u32::MAX), ty, wanted, bounds)
}

#[cfg(test)]
fn blame(world: &World, ty: &Ty, wanted: Trait, bounds: &[TraitSet]) -> Option<Ty> {
    let budget = crate::compiler_control::CompilerControl::new(Default::default());
    blame_from_in(&budget, world, ModuleId(u32::MAX), ty, wanted, bounds).unwrap()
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
        let f = Ty::Fn(
            vec![Ty::Int],
            Box::new(Ty::Int),
            crate::check::types::Row::free(),
        );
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

        let function = Ty::Fn(
            vec![Ty::Int],
            Box::new(Ty::Int),
            crate::check::types::Row::free(),
        );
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
                let leaf = Ty::Fn(
                    Vec::new(),
                    Box::new(Ty::Int),
                    crate::check::types::Row::free(),
                );
                let mut ty = leaf.clone();
                for _ in 0..100_000 {
                    ty = Ty::List(Box::new(ty));
                }

                assert!(!holds(&world, &ty, Trait::Data, &[]));
                assert_eq!(blame(&world, &ty, Trait::Data, &[]), Some(leaf));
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
        world
            .refresh_resource_shapes_in(&crate::compiler_control::CompilerControl::new(
                Default::default(),
            ))
            .unwrap();
        let ty = Ty::Enum(desc, vec![Ty::Int]);

        for trait_ in ALL.into_iter().filter(|trait_| *trait_ != Trait::Copy) {
            assert!(!holds(&world, &ty, trait_, &[]), "{trait_:?}");
        }
        assert!(holds(&world, &ty, Trait::Copy, &[]));
        assert_eq!(blame(&world, &ty, Trait::Show, &[]), Some(ty.clone()));

        let owner = world.enum_info(desc).module;
        for trait_ in ALL {
            assert!(holds_at(&world, owner, &ty, trait_, &[]), "{trait_:?}");
        }

        let range = world.range;
        world.structs[range.0 as usize].is_opaque = true;
        world.structs[range.0 as usize].is_resource = true;
        world
            .refresh_resource_shapes_in(&crate::compiler_control::CompilerControl::new(
                Default::default(),
            ))
            .unwrap();
        let resource = Ty::Struct(range, Vec::new());
        assert!(!holds(&world, &resource, Trait::Copy, &[]));
    }
}
