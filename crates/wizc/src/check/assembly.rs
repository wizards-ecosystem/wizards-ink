use std::sync::{Arc, Weak};

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::RetirementPermit;
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};

use super::definitions::RetainedSemanticOwners;
use super::definitions::components::{CoordinateData, Coordinates};
use super::definitions::outline::{Catalog, InitialCatalog};
use super::definitions::rebind::Bindings;
use super::transaction::retire::{self, Retirement};
use super::types::Ty;
use super::world::World;

pub(super) struct AssemblyInputs {
    world: Weak<World>,
    coordinates: Arc<CoordinateData>,
    bindings: Arc<Bindings>,
    catalog: Option<InitialCatalog>,
}

impl AssemblyInputs {
    pub(super) fn new(
        budget: &dyn Budget,
        world: &Arc<World>,
        coordinates: &Coordinates,
        bindings: &Arc<Bindings>,
        catalog: &Catalog,
    ) -> Result<Arc<Self>, CompilerError> {
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let weak = RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        let catalog = catalog.capture_initial(budget, world, coordinates)?;
        let world = weak.create(|| Arc::downgrade(world)).into_inner();
        let coordinates = coordinates.share_data(budget)?;
        let bindings = Self::share_bindings(budget, bindings)?;
        let value = record
            .create(|| Self {
                world,
                coordinates,
                bindings,
                catalog,
            })
            .into_inner();
        budget.poll()?;
        Ok(handle.create(|| Arc::new(value)).into_inner())
    }

    pub(super) fn reuse(
        &self,
        budget: &dyn Budget,
        world: &Arc<World>,
    ) -> Result<Option<(Coordinates, Arc<Bindings>)>, CompilerError> {
        budget.work(1)?;
        if !std::ptr::eq(self.world.as_ptr(), Arc::as_ptr(world)) {
            return Ok(None);
        }
        let coordinates = Coordinates::from_data(budget, &self.coordinates)?;
        let bindings = Self::share_bindings(budget, &self.bindings)?;
        budget.poll()?;
        Ok(Some((coordinates, bindings)))
    }

    pub(super) fn initial_catalog(
        &self,
        budget: &dyn Budget,
        world: &Arc<World>,
        initial_types: &[Ty],
    ) -> Result<Option<Catalog>, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let Some(catalog) = &self.catalog else {
            return Ok(None);
        };
        catalog.reuse(budget, world, &self.coordinates, initial_types)
    }

    pub(super) fn retained_catalog_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        if let Some(catalog) = &self.catalog {
            catalog.retained_owners(budget, counts)?;
        }
        Ok(())
    }

    pub(super) fn freeze_bindings(
        budget: &dyn Budget,
        bindings: Bindings,
    ) -> Result<Arc<Bindings>, CompilerError> {
        budget.nodes(1)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::new(bindings)).into_inner())
    }

    fn share_bindings(
        budget: &dyn Budget,
        bindings: &Arc<Bindings>,
    ) -> Result<Arc<Bindings>, CompilerError> {
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::clone(bindings)).into_inner())
    }
}

impl Retirement for AssemblyInputs {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.world as &dyn Retirement,
                &self.coordinates,
                &self.bindings,
                &self.catalog,
            ],
        )
    }
}

impl Retirement for Arc<AssemblyInputs> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

#[cfg(test)]
mod tests;
