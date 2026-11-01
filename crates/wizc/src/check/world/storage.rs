use std::collections::{HashMap, HashSet};

use crate::check::types::materialize::{Materializer, Producer};

use super::{EnumId, FnId, FunctionSet, InterfaceId, ModuleId, TypeDef, ValueDef, ast};

#[derive(Default)]
pub(super) struct WorldStorage {
    pub(super) modules: u64,
    pub(super) structs: u64,
    pub(super) enums: u64,
    pub(super) builtins: u64,
    pub(super) prelude_values: MapStorage,
    pub(super) prelude_fns: MapStorage,
    pub(super) fns: u64,
    pub(super) fn_sites: SiteStorage,
    pub(super) consts: u64,
    pub(super) tests: u64,
    pub(super) interfaces: u64,
    pub(super) conformances: u64,
}

impl WorldStorage {
    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)
    }
}

#[derive(Default)]
pub(super) struct ModuleStorage {
    pub(super) types: MapStorage,
    pub(super) values: MapStorage,
    pub(super) variants: MapStorage,
    pub(super) imports: MapStorage,
    pub(super) marked_imports: SetStorage,
    pub(super) interfaces: MapStorage,
}

impl ModuleStorage {
    pub(super) fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)
    }
}

#[derive(Default)]
pub(super) struct MapStorage {
    pub(super) capacity: u64,
    pub(super) key_bytes: usize,
}

impl MapStorage {
    pub(super) fn insert<M: Producer, V: MapValue>(
        &mut self,
        meter: &M,
        map: &mut HashMap<String, V>,
        name: &str,
        make: impl FnOnce() -> Result<V, M::Error>,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(meter.add(name.len(), 1)?)?;
        let additional = usize::from(!map.contains_key(name));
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
        let value = make()?;
        if let Some(slot) = map.get_mut(name) {
            slot.prepare_drop(meter)?;
            meter.poll()?;
            let old = std::mem::replace(slot, value);
            drop(old);
            return Ok(());
        }
        meter.prepay_retirement(1)?;
        let mut key = String::new();
        meter.append(&mut key, &mut 0, name)?;
        meter.prepay_retirement(1)?;
        meter.poll()?;
        assert!(map.insert(key, value).is_none(), "a prepared map entry");
        self.key_bytes = key_bytes;
        Ok(())
    }

    pub(super) fn prepare_drop<M: Materializer, V: MapValue>(
        &self,
        meter: &M,
        map: &HashMap<String, V>,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        for value in map.values() {
            meter.work(2)?;
            value.prepare_drop(meter)?;
        }
        meter.poll()
    }
}

#[derive(Default)]
pub(super) struct SetStorage {
    pub(super) capacity: u64,
    pub(super) key_bytes: usize,
}

impl SetStorage {
    pub(super) fn insert<M: Producer>(
        &mut self,
        meter: &M,
        set: &mut HashSet<String>,
        name: &str,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(meter.add(name.len(), 1)?)?;
        if set.contains(name) {
            return meter.poll();
        }
        meter.nodes(1)?;
        let required = meter.add(set.len(), 1)?;
        let key_bytes = meter.add(self.key_bytes, name.len())?;
        if required as u64 > self.capacity {
            meter.work(self.key_bytes)?;
        }
        meter.grow_set(set, &mut self.capacity, 1)?;
        meter.prepay_retirement(1)?;
        let mut key = String::new();
        meter.append(&mut key, &mut 0, name)?;
        meter.poll()?;
        assert!(set.insert(key), "a prepared set entry");
        self.key_bytes = key_bytes;
        Ok(())
    }

    pub(super) fn prepare_drop<M: Materializer>(
        &self,
        meter: &M,
        set: &HashSet<String>,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(set.len())?;
        meter.poll()
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct SiteStorage {
    capacity: u64,
    key_work: usize,
}

impl SiteStorage {
    #[cfg(test)]
    pub(super) fn state(&self) -> (u64, usize) {
        (self.capacity, self.key_work)
    }

    pub(super) fn prepare<M: Producer>(
        &self,
        meter: &M,
        sites: &mut HashMap<(ModuleId, ast::ItemId), FnId>,
        staged: &[((ModuleId, ast::ItemId), FnId)],
    ) -> Result<Self, M::Error> {
        let mut prepared = *self;
        let required = meter.add(sites.len(), staged.len())?;
        if required as u128 > u128::from(prepared.capacity) {
            meter.work(self.key_work)?;
        }
        meter.grow_map(sites, &mut prepared.capacity, staged.len())?;
        for (key, _) in staged {
            meter.work(1)?;
            let key_work = match key.1 {
                ast::ItemId::Main => 5,
                ast::ItemId::Item(_) => 9,
            };
            meter.work(key_work + 1)?;
            assert!(!sites.contains_key(key), "a new function site");
            meter.nodes(1)?;
            prepared.key_work = meter.add(prepared.key_work, key_work)?;
            meter.work(key_work + 2)?;
            let retirement = match key.1 {
                ast::ItemId::Main => 5,
                ast::ItemId::Item(_) => 6,
            };
            meter.prepay_retirement(retirement)?;
        }
        meter.poll()?;
        Ok(prepared)
    }

    pub(super) fn commit(
        &mut self,
        sites: &mut HashMap<(ModuleId, ast::ItemId), FnId>,
        staged: &mut Vec<((ModuleId, ast::ItemId), FnId)>,
        prepared: Self,
    ) {
        for (key, id) in staged.drain(..) {
            assert!(sites.insert(key, id).is_none(), "a prepared function site");
        }
        *self = prepared;
    }

    pub(super) fn prepare_drop<M: Materializer>(
        &self,
        meter: &M,
        sites: &HashMap<(ModuleId, ast::ItemId), FnId>,
    ) -> Result<(), M::Error> {
        meter.work(1)?;
        for (_, site) in sites.keys() {
            meter.work(match site {
                ast::ItemId::Main => 5,
                ast::ItemId::Item(_) => 6,
            })?;
        }
        meter.poll()
    }
}

pub(super) trait MapValue {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error>;
}

impl MapValue for TypeDef {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)
    }
}

impl MapValue for ModuleId {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)
    }
}

impl MapValue for InterfaceId {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)
    }
}

impl MapValue for ValueDef {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        match self {
            Self::Fns(values) => values.prepare_drop(meter),
            Self::Builtins(values) => {
                meter.work(1)?;
                meter.work(values.len())
            }
            Self::Const(_) | Self::Variant(..) => Ok(()),
        }
    }
}

impl MapValue for FunctionSet {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        self.prepare_drop(meter)
    }
}

impl MapValue for Vec<(EnumId, u32)> {
    fn prepare_drop<M: Materializer>(&self, meter: &M) -> Result<(), M::Error> {
        meter.work(1)?;
        meter.work(self.len())
    }
}
