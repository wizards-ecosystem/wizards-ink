//! The compiler-derived structural traits: a type has one exactly when everything it is made of has it.
//! Operators never run user code ([ADR-0021]), so the answer is the same on every backend.

mod blame;
mod bounds;
mod formula;
mod policy;
mod solver;
mod tables;

pub use bounds::TraitSet;
pub(super) use tables::{OpaqueOwners, TableCache};

use crate::check::types::materialize::{Controlled, Ordinary, ordinary};
use crate::check::types::{ModuleId, Ty};
use crate::check::world::World;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerError, CompilerRequest};

use policy::TypeProducer;
use solver::Table;

pub const ALL: [Trait; 6] = [
    Trait::Show,
    Trait::Eq,
    Trait::Ord,
    Trait::Hash,
    Trait::Transfer,
    Trait::Copy,
];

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
    /// May cross to another task, and so holds no handle: copied when it is also `Copy`, otherwise moved.
    Transfer,
    /// Can be used again after a value is read from it.
    Copy,
}

impl Trait {
    pub fn name(self) -> &'static str {
        match self {
            Self::Show => "Show",
            Self::Eq => "Eq",
            Self::Ord => "Ord",
            Self::Hash => "Hash",
            Self::Transfer => "Transfer",
            Self::Copy => "Copy",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        ordinary(bounds::parse_with(name, &Ordinary))
    }

    pub(super) fn parse_in(budget: &dyn Budget, name: &str) -> Result<Option<Self>, CompilerError> {
        bounds::parse_with(name, &Controlled(budget))
    }

    /// Traits a bound implies directly.
    pub fn implied(self) -> &'static [Self] {
        match self {
            Self::Show | Self::Eq => &[Self::Copy],
            Self::Ord | Self::Hash => &[Self::Eq, Self::Copy],
            _ => &[],
        }
    }

    /// What a type with this trait can do, as the clause after "must".
    pub fn requirement(self) -> &'static str {
        match self {
            Self::Show => "have a text form",
            Self::Eq => "be compared with `==`",
            Self::Ord => "be ordered",
            Self::Hash => "be a map key",
            Self::Transfer => "cross between tasks",
            Self::Copy => "be copied",
        }
    }
}

/// Held back from interfaces for the bound `Shared` and graph domains will use.
pub(super) const RESERVED_NAME: &str = "Data";

/// Closes a written bound set under [`Trait::implied`].
pub fn close(values: impl IntoIterator<Item = Trait>) -> TraitSet {
    ordinary(bounds::close_with(values, &Ordinary))
}

pub(super) fn close_in(budget: &dyn Budget, values: &[Trait]) -> Result<TraitSet, CompilerError> {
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

pub(super) fn holds_from_in(
    budget: &dyn Budget,
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Result<bool, CompilerError> {
    holds_with(world, from, ty, wanted, bounds, &Controlled(budget))
}

pub(super) fn blame_from_in(
    budget: &dyn Budget,
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Result<Option<Ty>, CompilerError> {
    blame_with(world, from, ty, wanted, bounds, &Controlled(budget))
}

pub(super) fn holds_from_ordinary(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> bool {
    ordinary(holds_with(world, from, ty, wanted, bounds, &Ordinary))
}

fn holds_with<M: TypeProducer>(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
    meter: &M,
) -> Result<bool, M::Error> {
    let table = world.trait_tables().solve(world, wanted, from, meter)?;
    let result = table.table().holds(ty, bounds, meter)?;
    table.retire(meter)?;
    meter.poll()?;
    Ok(result)
}

fn blame_with<M: TypeProducer>(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
    meter: &M,
) -> Result<Option<Ty>, M::Error> {
    let table = world.trait_tables().solve(world, wanted, from, meter)?;
    let result = blame::find(world, table.table(), ty, bounds, meter)?;
    table.retire(meter)?;
    meter.poll()?;
    Ok(result)
}

#[cfg(test)]
mod tests;
