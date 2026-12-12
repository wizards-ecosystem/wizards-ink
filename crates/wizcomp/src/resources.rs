use std::collections::BTreeMap;

use wasmtime::component::ResourceAny;

/// The guest resources a program holds, by the handle its linear wrapper carries.
#[derive(Debug, Default)]
pub struct Resources {
    next: u64,
    held: BTreeMap<u64, (u64, ResourceAny)>,
}

impl Resources {
    pub fn insert(&mut self, instance: u64, resource: ResourceAny) -> u64 {
        self.next += 1;
        self.held.insert(self.next, (instance, resource));
        self.next
    }

    pub fn owner(&self, handle: u64) -> Option<u64> {
        self.held.get(&handle).map(|(instance, _)| *instance)
    }

    pub fn lend(&self, handle: u64, instance: u64) -> Result<ResourceAny, String> {
        match self.held.get(&handle) {
            Some((owner, resource)) if *owner == instance => Ok(*resource),
            Some(_) => Err(format!(
                "resource {handle} belongs to another component instance"
            )),
            None => Err(format!(
                "resource {handle} is closed or its instance is gone"
            )),
        }
    }

    /// Called only after all operands and the live instance have been checked.
    pub fn disown(&mut self, handle: u64) {
        let resource = self.held.remove(&handle);
        debug_assert!(resource.is_some());
    }

    pub fn forget_instance(&mut self, instance: u64) {
        self.held.retain(|_, (owner, _)| *owner != instance);
    }
}
