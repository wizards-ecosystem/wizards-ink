//! Effects: the static labels a `uses` clause renders.
//!
//! The compiler has no built-in effect list ([docs/design/effects.md]). Effects
//! are *declared*: by the std modules that own the primitives, and by any
//! module writing `effect ai`. Declaring `fs.read` also declares the namespace
//! `fs`, which is what makes `uses fs` a rollup of everything under it.

use std::collections::HashMap;

use crate::check::types::ModuleId;

mod canonical;
mod registry;
mod set;

pub(in crate::check) use registry::EffectDeclarations;
pub use set::EffectSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EffectId(pub u32);

struct EffectInfo {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
    children_capacity: u64,
    /// Written by someone, rather than conjured as an ancestor. An effect a
    /// primitive can actually carry is never rolled up into or out of.
    declared: bool,
    /// The module that wrote it, and whether that module exported it. `None`
    /// means the standard library, which every module can name.
    owner: Option<(ModuleId, bool)>,
}

/// Every effect known to a program, as a forest of dotted paths.
pub struct Effects {
    infos: Vec<EffectInfo>,
    by_path: HashMap<(Option<ModuleId>, String), EffectId>,
    infos_capacity: u64,
    paths_capacity: u64,
    path_hash_work: usize,
}

/// Why a `effect` declaration was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclareError {
    /// Already declared in the same module.
    Duplicate,
}

impl Effects {
    pub(crate) fn declaration_owner(&self, id: EffectId) -> Option<(ModuleId, bool)> {
        self.infos[id.0 as usize].owner
    }

    pub fn path(&self, id: EffectId) -> &str {
        &self.infos[id.0 as usize].path
    }

    pub fn parent(&self, id: EffectId) -> Option<EffectId> {
        self.infos[id.0 as usize].parent
    }

    pub fn children(&self, id: EffectId) -> &[EffectId] {
        &self.infos[id.0 as usize].children
    }

    pub(in crate::check) fn len(&self) -> usize {
        self.infos.len()
    }

    pub fn all(&self) -> impl Iterator<Item = EffectId> + '_ {
        (0..self.infos.len()).map(|i| EffectId(i as u32))
    }

    pub fn is_declared(&self, id: EffectId) -> bool {
        self.infos[id.0 as usize].declared
    }
}

#[cfg(test)]
mod tests;
