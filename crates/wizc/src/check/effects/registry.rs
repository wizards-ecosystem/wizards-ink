use std::collections::HashMap;
use std::fmt;

use crate::check::types::ModuleId;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{DeclareError, EffectId, EffectInfo, Effects};

pub(in crate::check) struct EffectDeclarations {
    staged: Effects,
    infos_capacity: u64,
    paths_capacity: u64,
    path_hash_work: usize,
    prepared: bool,
}

impl EffectDeclarations {
    pub(in crate::check) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        let staged = Effects::new_with(meter)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        Ok(Self {
            staged,
            infos_capacity: 0,
            paths_capacity: 0,
            path_hash_work: 0,
            prepared: false,
        })
    }

    pub(in crate::check) fn declare_with<M: Producer>(
        &mut self,
        meter: &M,
        base: &Effects,
        path: &str,
        owner: (ModuleId, bool),
    ) -> Result<Option<EffectId>, M::Error> {
        if base.lookup_with(meter, Some(owner.0), path)?.is_some() {
            meter.poll()?;
            return Ok(None);
        }
        let Some(local) = self.staged.declare_with(meter, path, Some(owner))? else {
            return Ok(None);
        };
        let index = meter.add(base.infos.len(), local.0 as usize)?;
        Ok(Some(EffectId(meter.index(index)?)))
    }

    pub(in crate::check) fn prepare<M: Producer>(
        &mut self,
        meter: &M,
        base: &mut Effects,
    ) -> Result<(), M::Error> {
        assert!(!self.prepared, "unprepared effect declarations");
        if self.staged.infos.is_empty() {
            meter.work(4)?;
            meter.poll()?;
            self.infos_capacity = base.infos_capacity;
            self.paths_capacity = base.paths_capacity;
            self.path_hash_work = base.path_hash_work;
            self.prepared = true;
            return Ok(());
        }
        let offset = base.infos.len();
        for info in &mut self.staged.infos {
            meter.work(1)?;
            if let Some(parent) = &mut info.parent {
                meter.work(1)?;
                *parent = rebase(meter, offset, *parent)?;
            }
            for child in &mut info.children {
                meter.work(1)?;
                *child = rebase(meter, offset, *child)?;
            }
        }
        for (key, id) in &mut self.staged.by_path {
            meter.work(1)?;
            let key_work = key_hash_work(meter, key.0, &key.1)?;
            meter.work(meter.add(key_work, 5)?)?;
            assert!(!base.by_path.contains_key(key), "a new effect declaration");
            *id = rebase(meter, offset, *id)?;
        }

        let mut infos_capacity = base.infos_capacity;
        meter.grow(
            &mut base.infos,
            &mut infos_capacity,
            self.staged.infos.len(),
        )?;
        let required = meter.add(base.by_path.len(), self.staged.by_path.len())?;
        let mut paths_capacity = base.paths_capacity;
        if required as u128 > u128::from(paths_capacity) {
            meter.work(base.path_hash_work)?;
        }
        meter.grow_map(
            &mut base.by_path,
            &mut paths_capacity,
            self.staged.by_path.len(),
        )?;
        let path_hash_work = meter.add(base.path_hash_work, self.staged.path_hash_work)?;
        meter.work(4)?;
        meter.poll()?;
        self.infos_capacity = infos_capacity;
        self.paths_capacity = paths_capacity;
        self.path_hash_work = path_hash_work;
        self.prepared = true;
        Ok(())
    }

    pub(in crate::check) fn commit(mut self, base: &mut Effects) {
        assert!(self.prepared, "prepared effect declarations");
        base.infos.append(&mut self.staged.infos);
        for (key, id) in self.staged.by_path.drain() {
            assert!(
                base.by_path.insert(key, id).is_none(),
                "a prepared effect declaration"
            );
        }
        base.infos_capacity = self.infos_capacity;
        base.paths_capacity = self.paths_capacity;
        base.path_hash_work = self.path_hash_work;
    }
}

struct MissingPrefixes<'path> {
    prefixes: Vec<&'path str>,
    parent: Option<EffectId>,
    prepared: bool,
}

struct StagedEntries {
    infos: Vec<EffectInfo>,
    keys: Vec<String>,
    leaf: Option<EffectId>,
    hash_work: usize,
}

impl Default for Effects {
    fn default() -> Self {
        ordinary(Self::new_with(&Ordinary))
    }
}

impl fmt::Debug for EffectInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EffectInfo")
            .field("path", &self.path)
            .field("parent", &self.parent)
            .field("children", &self.children)
            .field("declared", &self.declared)
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Effects {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Effects")
            .field("infos", &self.infos)
            .field("by_path", &self.by_path)
            .finish_non_exhaustive()
    }
}

impl Effects {
    pub(in crate::check) fn new_with<M: Producer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(3)?;
        Ok(Self {
            infos: Vec::new(),
            by_path: HashMap::default(),
            infos_capacity: 0,
            paths_capacity: 0,
            path_hash_work: 0,
        })
    }

    #[cfg(test)]
    pub(in crate::check) fn storage_state(&self) -> (u64, u64, usize) {
        (
            self.infos_capacity,
            self.paths_capacity,
            self.path_hash_work,
        )
    }

    /// The declaration of a standard effect and its namespace ancestors.
    pub fn declare(&mut self, path: &str) -> EffectId {
        ordinary(self.declare_with(&Ordinary, path, None))
            .expect("standard declarations accept repeated paths")
    }

    /// Equal paths declared by different modules are distinct effects.
    pub fn declare_in(
        &mut self,
        path: &str,
        module: ModuleId,
        public: bool,
    ) -> Result<EffectId, DeclareError> {
        ordinary(self.declare_with(&Ordinary, path, Some((module, public))))
            .ok_or(DeclareError::Duplicate)
    }

    pub(in crate::check) fn declare_with<M: Producer>(
        &mut self,
        meter: &M,
        path: &str,
        owner: Option<(ModuleId, bool)>,
    ) -> Result<Option<EffectId>, M::Error> {
        meter.work(1)?;
        let module = owner.map(|(module, _)| module);
        let Some(missing) = self.missing_prefixes(meter, path, owner)? else {
            return Ok(None);
        };
        let parent = missing.parent;
        let staged = self.stage_entries(meter, module, &missing)?;
        if missing.prepared {
            meter.work(meter.add(missing.prefixes.len(), 1)?)?;
            meter.poll()?;
        }
        let count = missing.prefixes.len();
        drop(missing);
        let id = staged.leaf.expect("an effect path has a root");
        self.reserve_entries(meter, count, parent, owner.is_some())?;

        let first = self.infos.len();
        for (info, key) in staged.infos.into_iter().zip(staged.keys) {
            let id = EffectId(self.infos.len() as u32);
            self.infos.push(info);
            self.by_path.insert((module, key), id);
        }
        if count != 0
            && let Some(parent) = parent
        {
            self.infos[parent.0 as usize]
                .children
                .push(EffectId(first as u32));
        }
        self.path_hash_work = staged.hash_work;
        let info = &mut self.infos[id.0 as usize];
        info.declared = true;
        if let Some((_, public)) = owner {
            info.owner.as_mut().expect("a module-owned effect").1 = public;
        }
        Ok(Some(id))
    }

    pub(in crate::check) fn prepare_drop<M: Materializer>(
        &self,
        meter: &M,
    ) -> Result<(), M::Error> {
        meter.work(3)?;
        for info in &self.infos {
            meter.work(3)?;
            meter.work(info.children.len())?;
        }
        for _ in &self.by_path {
            meter.work(4)?;
        }
        meter.poll()
    }

    pub fn lookup(&self, path: &str) -> Option<EffectId> {
        ordinary(self.lookup_with(&Ordinary, None, path))
    }

    pub fn lookup_in(&self, module: ModuleId, path: &str) -> Option<EffectId> {
        ordinary(self.lookup_with(&Ordinary, Some(module), path))
    }

    pub(crate) fn lookup_with_budget(
        &self,
        budget: &dyn Budget,
        path: &str,
    ) -> Result<Option<EffectId>, CompilerError> {
        self.lookup_with(&Controlled(budget), None, path)
    }

    pub(in crate::check) fn lookup_with<M: Producer>(
        &self,
        meter: &M,
        module: Option<ModuleId>,
        path: &str,
    ) -> Result<Option<EffectId>, M::Error> {
        meter.prepay_retirement(1)?;
        meter.nodes(1)?;
        let key = (module, copy(meter, path)?);
        meter.work(meter.add(key_hash_work(meter, module, path)?, 1)?)?;
        let result = self.by_path.get(&key).copied();
        meter.work(if module.is_some() { 4 } else { 3 })?;
        drop(key);
        meter.poll()?;
        Ok(result)
    }

    pub fn owner(&self, id: EffectId) -> Option<ModuleId> {
        self.infos[id.0 as usize].owner.map(|(module, _)| module)
    }

    /// Private namespace visibility follows its declared descendants.
    pub fn visible_to(&self, id: EffectId, module: ModuleId) -> bool {
        ordinary(self.visible_with(&Ordinary, id, module))
    }

    pub(in crate::check) fn visible_with<M: Producer>(
        &self,
        meter: &M,
        id: EffectId,
        module: ModuleId,
    ) -> Result<bool, M::Error> {
        meter.prepay_retirement(1)?;
        let mut pending = Vec::new();
        let mut capacity = 0;
        meter.work(1)?;
        meter.prepay_retirement(1)?;
        meter.nodes(1)?;
        meter.grow(&mut pending, &mut capacity, 1)?;
        pending.push(id);
        let mut visible = true;
        while !pending.is_empty() {
            meter.work(2)?;
            let id = pending.pop().expect("a pending effect");
            let info = &self.infos[id.0 as usize];
            let Some((owner, public)) = info.owner else {
                continue;
            };
            meter.work(1)?;
            if owner == module {
                continue;
            }
            meter.work(1)?;
            if !info.declared {
                for index in (0..info.children.len()).rev() {
                    meter.work(1)?;
                    meter.prepay_retirement(1)?;
                    meter.nodes(1)?;
                    meter.grow(&mut pending, &mut capacity, 1)?;
                    pending.push(info.children[index]);
                }
                continue;
            }
            meter.work(1)?;
            if !public {
                visible = false;
                break;
            }
        }
        meter.work(meter.add(pending.len(), 1)?)?;
        meter.poll()?;
        Ok(visible)
    }

    /// An effect covers itself and every descendant within its nominal tree.
    pub fn covers(&self, outer: EffectId, inner: EffectId) -> bool {
        ordinary(self.covers_with(&Ordinary, outer, inner))
    }

    pub(crate) fn covers_in(
        &self,
        budget: &dyn Budget,
        outer: EffectId,
        inner: EffectId,
    ) -> Result<bool, CompilerError> {
        self.covers_with(&Controlled(budget), outer, inner)
    }

    fn missing_prefixes<'path, M: Producer>(
        &self,
        meter: &M,
        path: &'path str,
        owner: Option<(ModuleId, bool)>,
    ) -> Result<Option<MissingPrefixes<'path>>, M::Error> {
        let module = owner.map(|(module, _)| module);
        let mut prefixes = Vec::new();
        let mut capacity = 0;
        let mut prepared = false;
        let mut prefix = path;
        let parent = loop {
            if let Some(id) = self.lookup_with(meter, module, prefix)? {
                if prefixes.is_empty() && owner.is_some() {
                    meter.work(1)?;
                    if self.infos[id.0 as usize].declared {
                        meter.work(1)?;
                        meter.poll()?;
                        return Ok(None);
                    }
                }
                break Some(id);
            }
            meter.work(1)?;
            if prepared {
                meter.prepay_retirement(1)?;
            } else {
                meter.prepay_retirement(2)?;
                prepared = true;
            }
            meter.nodes(1)?;
            meter.grow(&mut prefixes, &mut capacity, 1)?;
            prefixes.push(prefix);
            match last_dot(meter, prefix)? {
                Some(dot) => prefix = &prefix[..dot],
                None => break None,
            }
        };
        Ok(Some(MissingPrefixes {
            prefixes,
            parent,
            prepared,
        }))
    }

    fn stage_entries<M: Producer>(
        &self,
        meter: &M,
        module: Option<ModuleId>,
        missing: &MissingPrefixes<'_>,
    ) -> Result<StagedEntries, M::Error> {
        let count = missing.prefixes.len();
        if count != 0 {
            meter.prepay_retirement(2)?;
        }
        let mut infos = Vec::new();
        let mut keys = Vec::new();
        meter.grow(&mut infos, &mut 0, count)?;
        meter.grow(&mut keys, &mut 0, count)?;
        let mut next_parent = missing.parent;
        let mut hash_work = self.path_hash_work;
        for index in (0..count).rev() {
            meter.work(1)?;
            let prefix = missing.prefixes[index];
            meter.work(1)?;
            let id = EffectId(meter.index(meter.add(self.infos.len(), infos.len())?)?);
            meter.nodes(2)?;
            let path = owned_copy(meter, prefix)?;
            let key = owned_copy(meter, prefix)?;
            meter.prepay_retirement(1)?;
            let mut children = Vec::new();
            let mut children_capacity = 0;
            if index != 0 {
                meter.work(2)?;
                let child = EffectId(meter.index(meter.add(id.0 as usize, 1)?)?);
                meter.grow(&mut children, &mut children_capacity, 1)?;
                meter.prepay_retirement(1)?;
                children.push(child);
            }
            let key_work = key_hash_work(meter, module, prefix)?;
            hash_work = meter.add(hash_work, key_work)?;
            meter.work(key_work)?;
            meter.work(5)?;
            meter.prepay_retirement(1)?;
            infos.push(EffectInfo {
                path,
                parent: next_parent,
                children,
                children_capacity,
                declared: false,
                owner: module.map(|module| (module, false)),
            });
            meter.prepay_retirement(3)?;
            keys.push(key);
            next_parent = Some(id);
        }
        Ok(StagedEntries {
            infos,
            keys,
            leaf: next_parent,
            hash_work,
        })
    }

    fn reserve_entries<M: Producer>(
        &mut self,
        meter: &M,
        count: usize,
        parent: Option<EffectId>,
        owned: bool,
    ) -> Result<(), M::Error> {
        meter.grow(&mut self.infos, &mut self.infos_capacity, count)?;
        let required = meter.add(self.by_path.len(), count)?;
        if required as u128 > u128::from(self.paths_capacity) {
            meter.work(self.path_hash_work)?;
        }
        meter.grow_map(&mut self.by_path, &mut self.paths_capacity, count)?;
        if count != 0
            && let Some(parent) = parent
        {
            meter.work(1)?;
            let info = &mut self.infos[parent.0 as usize];
            meter.grow(&mut info.children, &mut info.children_capacity, 1)?;
            meter.prepay_retirement(1)?;
        }
        meter.work(meter.add(count, 3)?)?;
        meter.work(if owned { 4 } else { 2 })?;
        if count != 0 {
            meter.work(2)?;
        }
        meter.poll()
    }

    fn covers_with<M: Materializer>(
        &self,
        meter: &M,
        outer: EffectId,
        inner: EffectId,
    ) -> Result<bool, M::Error> {
        let mut cursor = Some(inner);
        while let Some(id) = cursor {
            meter.work(1)?;
            if id == outer {
                meter.poll()?;
                return Ok(true);
            }
            meter.work(1)?;
            cursor = self.parent(id);
        }
        meter.poll()?;
        Ok(false)
    }
}

fn rebase<M: Materializer>(meter: &M, offset: usize, id: EffectId) -> Result<EffectId, M::Error> {
    let index = meter.add(offset, id.0 as usize)?;
    Ok(EffectId(meter.index(index)?))
}

fn key_hash_work<M: Materializer>(
    meter: &M,
    module: Option<ModuleId>,
    path: &str,
) -> Result<usize, M::Error> {
    meter.add(path.len(), if module.is_some() { 5 } else { 1 })
}

fn copy<M: Materializer>(meter: &M, text: &str) -> Result<String, M::Error> {
    let mut output = String::new();
    meter.append(&mut output, &mut 0, text)?;
    Ok(output)
}

fn last_dot<M: Materializer>(meter: &M, text: &str) -> Result<Option<usize>, M::Error> {
    for index in (0..text.len()).rev() {
        meter.work(1)?;
        if text.as_bytes()[index] == b'.' {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn owned_copy<M: Producer>(meter: &M, text: &str) -> Result<String, M::Error> {
    meter.prepay_retirement(1)?;
    copy(meter, text)
}
