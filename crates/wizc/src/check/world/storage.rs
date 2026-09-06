use std::collections::HashMap;

use super::super::types::materialize::Materializer;
use super::{FnId, ModuleId, TypeDef, ValueDef, ast};

#[derive(Default)]
pub(super) struct WorldStorage {
    pub(super) modules: u64,
    pub(super) structs: u64,
    pub(super) enums: u64,
    pub(super) builtins: u64,
    pub(super) prelude_values: MapStorage,
    pub(super) fns: u64,
    pub(super) fn_sites: SiteStorage,
    pub(super) consts: u64,
    pub(super) tests: u64,
}

#[derive(Default)]
pub(super) struct ModuleStorage {
    pub(super) types: MapStorage,
    pub(super) values: MapStorage,
    pub(super) imports: MapStorage,
    pub(super) marked_imports: MapStorage,
}

#[derive(Default)]
pub(super) struct MapStorage {
    pub(super) capacity: u64,
    pub(super) key_bytes: usize,
}

#[derive(Default)]
pub(super) struct SiteStorage {
    capacity: u64,
    key_work: usize,
}

impl SiteStorage {
    pub(super) fn prepare<M: Materializer>(
        &mut self,
        meter: &M,
        sites: &mut HashMap<(ModuleId, ast::ItemId), FnId>,
        key: (ModuleId, ast::ItemId),
    ) -> Result<usize, M::Error> {
        meter.work(1)?;
        let key_work = match key.1 {
            ast::ItemId::Main => 5,
            ast::ItemId::Item(_) => 9,
        };
        meter.work(key_work + 1)?;
        assert!(!sites.contains_key(&key), "a new function site");
        meter.nodes(1)?;
        let required = meter.add(sites.len(), 1)?;
        if required as u64 > self.capacity {
            meter.work(self.key_work)?;
        }
        meter.grow_map(sites, &mut self.capacity, 1)?;
        let next = meter.add(self.key_work, key_work)?;
        meter.work(key_work + 2)?;
        meter.poll()?;
        Ok(next)
    }

    pub(super) fn insert(
        &mut self,
        sites: &mut HashMap<(ModuleId, ast::ItemId), FnId>,
        key: (ModuleId, ast::ItemId),
        id: FnId,
        next: usize,
    ) {
        assert!(sites.insert(key, id).is_none(), "a prepared function site");
        self.key_work = next;
    }
}

impl MapStorage {
    pub(super) fn insert<M: Materializer, V: MapValue>(
        &mut self,
        meter: &M,
        map: &mut HashMap<String, V>,
        name: &str,
        make: impl FnOnce() -> Result<V, M::Error>,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(meter.add(name.len(), 1)?)?;
        let retirement = map
            .get(name)
            .map(|value| value.retirement_work(meter))
            .transpose()?;
        let additional = usize::from(retirement.is_none());
        if additional != 0 {
            meter.nodes(1)?;
        }
        let required = meter.add(map.len(), additional)?;
        let key_bytes = if additional == 0 {
            self.key_bytes
        } else {
            meter.add(self.key_bytes, name.len())?
        };
        if required as u64 > self.capacity {
            meter.work(self.key_bytes)?;
        }
        meter.grow_map(map, &mut self.capacity, additional)?;
        let mut key = String::new();
        meter.append(&mut key, &mut 0, name)?;
        let value = make()?;
        meter.work(meter.add(name.len(), 1)?)?;
        meter.work(match retirement {
            Some(work) => meter.add(work, 2)?,
            None => 1,
        })?;
        meter.poll()?;
        drop(map.insert(key, value));
        self.key_bytes = key_bytes;
        Ok(())
    }
}

pub(super) trait MapValue {
    fn retirement_work<M: Materializer>(&self, meter: &M) -> Result<usize, M::Error>;
}

impl MapValue for TypeDef {
    fn retirement_work<M: Materializer>(&self, meter: &M) -> Result<usize, M::Error> {
        meter.work(1)?;
        Ok(1)
    }
}

impl MapValue for ModuleId {
    fn retirement_work<M: Materializer>(&self, meter: &M) -> Result<usize, M::Error> {
        meter.work(1)?;
        Ok(1)
    }
}

impl MapValue for Option<ModuleId> {
    fn retirement_work<M: Materializer>(&self, meter: &M) -> Result<usize, M::Error> {
        meter.work(1)?;
        if self.is_some() {
            meter.work(1)?;
            Ok(2)
        } else {
            Ok(1)
        }
    }
}

impl MapValue for ValueDef {
    fn retirement_work<M: Materializer>(&self, meter: &M) -> Result<usize, M::Error> {
        meter.work(1)?;
        let length = match self {
            Self::Fns(values) => values.len(),
            Self::Builtins(values) => values.len(),
            Self::Const(_) | Self::Variant(..) => return Ok(1),
        };
        meter.work(1)?;
        for _ in 0..length {
            meter.work(1)?;
        }
        meter.add(length, 2)
    }
}
