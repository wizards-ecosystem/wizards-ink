use std::collections::BTreeSet;

use super::{ExecutionError, Reg, Site};

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Provenance {
    pub(super) locals: BTreeSet<Reg>,
    pub(super) parameters: BTreeSet<Reg>,
    stale: bool,
}

pub(super) static OWNED: Provenance = Provenance {
    locals: BTreeSet::new(),
    parameters: BTreeSet::new(),
    stale: false,
};

impl Provenance {
    pub(super) fn tracked(&self) -> bool {
        !self.locals.is_empty() || !self.parameters.is_empty() || self.stale
    }

    pub(super) fn parameter(reg: Reg) -> Self {
        Self {
            parameters: BTreeSet::from([reg]),
            ..Self::default()
        }
    }

    pub(super) fn borrow(&self, owner: Reg) -> Self {
        let mut result = self.clone();
        result.locals.insert(owner);
        result
    }

    pub(super) fn invalidate(&mut self, owner: Reg) {
        self.stale |= self.locals.contains(&owner);
    }

    pub(super) fn read(&self, site: Site) -> Result<(), ExecutionError> {
        site.require(
            !self.stale,
            "a borrowed slot retains its original live owner",
        )
    }

    pub(super) fn owned(&self, summary: &mut Summary, site: Site) -> Result<(), ExecutionError> {
        self.read(site)?;
        site.require(
            self.locals.is_empty(),
            "an owning operation has an owned slot",
        )?;
        summary.owned.extend(&self.parameters);
        Ok(())
    }

    pub(super) fn returned(&self, summary: &mut Summary, site: Site) -> Result<(), ExecutionError> {
        self.read(site)?;
        site.require(
            self.locals.is_empty(),
            "a returned borrow outlives its frame",
        )?;
        summary.returned.extend(&self.parameters);
        Ok(())
    }

    pub(super) fn meet(&mut self, other: &Self) -> bool {
        let before = (self.locals.len(), self.parameters.len(), self.stale);
        self.locals.extend(&other.locals);
        self.parameters.extend(&other.parameters);
        self.stale |= other.stale;
        before != (self.locals.len(), self.parameters.len(), self.stale)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) returned: BTreeSet<Reg>,
    pub(super) owned: BTreeSet<Reg>,
}
