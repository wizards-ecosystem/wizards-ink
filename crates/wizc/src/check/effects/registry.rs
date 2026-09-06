use std::fmt;

use crate::check::types::ModuleId;
use crate::check::types::materialize::{Controlled, Materializer, Ordinary, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{DeclareError, EffectId, EffectInfo, Effects};

impl Default for Effects {
    fn default() -> Self {
        ordinary(Self::new_for(&Ordinary))
    }
}

impl fmt::Debug for EffectInfo {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_struct("EffectInfo")
            .field("path", &self.path)
            .field("parent", &self.parent)
            .field("children", &self.children)
            .field("declared", &self.declared)
            .field("owner", &self.owner)
            .finish()
    }
}

impl fmt::Debug for Effects {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_struct("Effects")
            .field("infos", &self.infos)
            .field("by_path", &self.by_path)
            .finish()
    }
}

impl Effects {
    pub(in crate::check) fn new_for<M: Materializer>(meter: &M) -> Result<Self, M::Error> {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.poll()?;
        Ok(Self {
            infos: Vec::new(),
            by_path: Default::default(),
            infos_capacity: 0,
            paths_capacity: 0,
            path_hash_work: 0,
        })
    }

    /// Declares a standard effect and its namespace ancestors.
    pub fn declare(&mut self, path: &str) -> EffectId {
        ordinary(self.declare_for(&Ordinary, path, None))
            .expect("standard declarations accept repeated paths")
    }

    /// Equal paths declared by different modules are distinct effects.
    pub fn declare_in(
        &mut self,
        path: &str,
        module: ModuleId,
        is_pub: bool,
    ) -> Result<EffectId, DeclareError> {
        ordinary(self.declare_for(&Ordinary, path, Some((module, is_pub))))
            .ok_or(DeclareError::Duplicate)
    }

    pub(in crate::check) fn declare_for<M: Materializer>(
        &mut self,
        meter: &M,
        path: &str,
        owner: Option<(ModuleId, bool)>,
    ) -> Result<Option<EffectId>, M::Error> {
        meter.work(1)?;
        let module = owner.map(|(module, _)| module);
        let mut missing = Vec::new();
        let mut missing_capacity = 0;
        let mut prefix = path;
        let parent = loop {
            if let Some(id) = self.lookup_for(meter, module, prefix)? {
                if missing.is_empty() && owner.is_some() {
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
            meter.frame(&mut missing, &mut missing_capacity, || prefix)?;
            match last_dot(meter, prefix)? {
                Some(dot) => prefix = &prefix[..dot],
                None => break None,
            }
        };

        let count = missing.len();
        let mut infos = Vec::new();
        let mut keys = Vec::new();
        meter.grow(&mut infos, &mut 0, count)?;
        meter.grow(&mut keys, &mut 0, count)?;
        let mut next_parent = parent;
        let mut hash_work = self.path_hash_work;
        for index in (0..count).rev() {
            meter.work(1)?;
            let prefix = missing[index];
            meter.work(1)?;
            let id = EffectId(meter.index(meter.add(self.infos.len(), infos.len())?)?);
            meter.nodes(2)?;
            let path = copy(meter, prefix)?;
            let key = copy(meter, prefix)?;
            let mut children = Vec::new();
            let mut children_capacity = 0;
            if index != 0 {
                meter.work(2)?;
                let child = EffectId(meter.index(meter.add(id.0 as usize, 1)?)?);
                meter.grow(&mut children, &mut children_capacity, 1)?;
                children.push(child);
            }
            let key_work = key_hash_work(meter, module, prefix)?;
            hash_work = meter.add(hash_work, key_work)?;
            meter.work(key_work)?;
            meter.work(5)?;
            infos.push(EffectInfo {
                path,
                parent: next_parent,
                children,
                children_capacity,
                declared: false,
                owner: module.map(|module| (module, false)),
            });
            keys.push(key);
            next_parent = Some(id);
        }
        let id = next_parent.expect("an effect path has a root");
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
        }
        meter.work(meter.add(count, 3)?)?;
        meter.work(if owner.is_some() { 4 } else { 2 })?;
        meter.poll()?;

        let first = self.infos.len();
        for (info, key) in infos.into_iter().zip(keys) {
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
        self.path_hash_work = hash_work;
        let info = &mut self.infos[id.0 as usize];
        info.declared = true;
        if let Some((_, is_pub)) = owner {
            info.owner.as_mut().expect("a module-owned effect").1 = is_pub;
        }
        Ok(Some(id))
    }

    pub fn lookup(&self, path: &str) -> Option<EffectId> {
        ordinary(self.lookup_for(&Ordinary, None, path))
    }

    pub fn lookup_in(&self, module: ModuleId, path: &str) -> Option<EffectId> {
        ordinary(self.lookup_for(&Ordinary, Some(module), path))
    }

    pub(crate) fn lookup_with_budget(
        &self,
        budget: &dyn Budget,
        path: &str,
    ) -> Result<Option<EffectId>, CompilerError> {
        self.lookup_for(&Controlled(budget), None, path)
    }

    pub(in crate::check) fn lookup_for<M: Materializer>(
        &self,
        meter: &M,
        module: Option<ModuleId>,
        path: &str,
    ) -> Result<Option<EffectId>, M::Error> {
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
        ordinary(self.visible_for(&Ordinary, id, module))
    }

    pub(in crate::check) fn visible_for<M: Materializer>(
        &self,
        meter: &M,
        id: EffectId,
        module: ModuleId,
    ) -> Result<bool, M::Error> {
        let mut pending = Vec::new();
        let mut capacity = 0;
        meter.work(1)?;
        meter.frame(&mut pending, &mut capacity, || id)?;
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
                    meter.frame(&mut pending, &mut capacity, || info.children[index])?;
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
        ordinary(self.covers_for(&Ordinary, outer, inner))
    }

    pub(crate) fn covers_with_budget(
        &self,
        budget: &dyn Budget,
        outer: EffectId,
        inner: EffectId,
    ) -> Result<bool, CompilerError> {
        self.covers_for(&Controlled(budget), outer, inner)
    }

    fn covers_for<M: Materializer>(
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
