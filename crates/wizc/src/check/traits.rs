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
mod tests;
