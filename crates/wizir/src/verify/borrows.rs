use std::collections::{BTreeMap, BTreeSet};

use super::ownership::overlaps;
use super::{CodeLocation, InvalidBytecode, Proj, Reg};

pub(super) static OWNED: Provenance = Provenance {
    locals: BTreeMap::new(),
    parameters: BTreeSet::new(),
    stale: false,
};

/// Each local owner a slot borrows from, with the interned paths it borrows.
#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Provenance {
    locals: BTreeMap<Reg, BTreeSet<u32>>,
    parameters: BTreeSet<Reg>,
    stale: bool,
}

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

    #[must_use]
    pub(super) fn borrow(&self, owner: Reg, path: u32) -> Self {
        let mut loaned = self.clone();
        loaned.locals.entry(owner).or_default().insert(path);
        loaned
    }

    pub(super) fn borrows_from(&self, owner: Reg) -> bool {
        self.locals.contains_key(&owner)
    }

    pub(super) fn invalidate(&mut self, owner: Reg) {
        self.stale |= self.locals.contains_key(&owner);
    }

    /// A write to one part of `owner` leaves loans of statically disjoint fields intact.
    pub(super) fn invalidate_part(&mut self, owner: Reg, part: &[Proj], paths: &[Vec<Proj>]) {
        self.stale |= self.locals.get(&owner).is_some_and(|loans| {
            loans
                .iter()
                .any(|&loan| overlaps(&paths[loan as usize], part))
        });
    }

    pub(super) fn read(&self, site: CodeLocation) -> Result<(), InvalidBytecode> {
        site.require(
            !self.stale,
            "a borrowed slot retains its original live owner",
        )
    }

    pub(super) fn owned(
        &self,
        summary: &mut Summary,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.read(site)?;
        site.require(
            self.locals.is_empty(),
            "an owning operation has an owned slot",
        )?;
        summary.owned.extend(&self.parameters);
        Ok(())
    }

    pub(super) fn returned(
        &self,
        summary: &mut Summary,
        site: CodeLocation,
    ) -> Result<(), InvalidBytecode> {
        self.read(site)?;
        site.require(
            self.locals.is_empty(),
            "a returned borrow outlives its frame",
        )?;
        summary.returned.extend(&self.parameters);
        Ok(())
    }

    pub(super) fn meet(&mut self, other: &Self) -> bool {
        let before = self.clone();
        for (owner, loans) in &other.locals {
            self.locals.entry(*owner).or_default().extend(loans);
        }
        self.parameters.extend(&other.parameters);
        self.stale |= other.stale;
        *self != before
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Summary {
    pub(super) returned: BTreeSet<Reg>,
    pub(super) owned: BTreeSet<Reg>,
}
