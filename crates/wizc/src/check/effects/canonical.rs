use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer, ordinary};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{EffectId, EffectSet, Effects};

impl Effects {
    /// Present ancestors absorb children; only complete pure namespaces roll up.
    pub fn canonical(&self, set: &EffectSet) -> EffectSet {
        ordinary(self.canonical_with(&Ordinary, set))
    }

    pub(crate) fn canonical_in(
        &self,
        budget: &dyn Budget,
        set: &EffectSet,
    ) -> Result<EffectSet, CompilerError> {
        self.canonical_with(&Controlled(budget), set)
    }

    pub(in crate::check) fn canonical_with<M: Producer>(
        &self,
        meter: &M,
        set: &EffectSet,
    ) -> Result<EffectSet, M::Error> {
        admit_sequence_owner(meter)?;
        let mut covered = Vec::new();
        meter.grow(&mut covered, &mut 0, self.infos.len())?;
        for _ in 0..self.infos.len() {
            meter.work(1)?;
            meter.nodes(1)?;
            meter.prepay_retirement(1)?;
            covered.push(false);
        }
        for index in 0..set.items.len() {
            meter.work(3)?;
            covered[set.items[index].0 as usize] = true;
        }
        for index in (0..self.infos.len()).rev() {
            meter.work(1)?;
            let info = &self.infos[index];
            let mut complete = !info.declared && !info.children.is_empty();
            if complete {
                for child in 0..info.children.len() {
                    meter.work(2)?;
                    if !covered[info.children[child].0 as usize] {
                        complete = false;
                        break;
                    }
                }
            }
            meter.work(2)?;
            covered[index] |= complete;
        }
        let mut output = EffectSet::new_with(meter)?;
        for index in 0..self.infos.len() {
            meter.work(1)?;
            let parent = self.infos[index].parent;
            let absorbed = if let Some(parent) = parent {
                meter.work(1)?;
                covered[parent.0 as usize]
            } else {
                false
            };
            if absorbed {
                meter.work(2)?;
                covered[index] = true;
            } else {
                meter.work(1)?;
                if covered[index] {
                    meter.work(1)?;
                    let id = EffectId(meter.index(index)?);
                    output.append_ordered(meter, id)?;
                }
            }
        }
        retire_sequence(meter, covered.len())?;
        meter.poll()?;
        Ok(output)
    }

    /// Canonical `uses` members, sorted by their displayed paths.
    pub fn render(&self, set: &EffectSet) -> String {
        ordinary(self.render_with(&Ordinary, set, false))
    }

    pub(crate) fn render_in(
        &self,
        budget: &dyn Budget,
        set: &EffectSet,
    ) -> Result<String, CompilerError> {
        self.render_with(&Controlled(budget), set, false)
    }

    /// A bare signature has no `uses` clause.
    pub fn clause(&self, set: &EffectSet) -> String {
        ordinary(self.clause_with(&Ordinary, set))
    }

    pub(super) fn clause_in(
        &self,
        budget: &dyn Budget,
        set: &EffectSet,
    ) -> Result<String, CompilerError> {
        self.clause_with(&Controlled(budget), set)
    }

    pub(super) fn clause_with<M: Producer>(
        &self,
        meter: &M,
        set: &EffectSet,
    ) -> Result<String, M::Error> {
        meter.work(1)?;
        if set.is_empty() {
            meter.prepay_retirement(1)?;
            meter.poll()?;
            Ok(String::new())
        } else {
            self.render_with(meter, set, true)
        }
    }

    pub(in crate::check) fn render_with<M: Producer>(
        &self,
        meter: &M,
        set: &EffectSet,
        clause: bool,
    ) -> Result<String, M::Error> {
        let canonical = self.canonical_with(meter, set)?;
        admit_sequence_owner(meter)?;
        let mut paths = Vec::new();
        let mut key_bytes = 0;
        meter.grow(&mut paths, &mut 0, canonical.items.len())?;
        for index in 0..canonical.items.len() {
            meter.work(2)?;
            let path = self.path(canonical.items[index]);
            key_bytes = meter.add(key_bytes, path.len())?;
            meter.prepay_retirement(1)?;
            paths.push(path);
        }
        canonical.prepare_drop(meter)?;
        drop(canonical);
        meter.sort(paths.len(), key_bytes)?;
        paths.sort_unstable();
        meter.prepay_retirement(1)?;
        let mut output = String::new();
        let mut capacity = 0;
        if clause {
            meter.append(&mut output, &mut capacity, "uses ")?;
        }
        for (index, path) in paths.iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                meter.append(&mut output, &mut capacity, ", ")?;
            }
            meter.append(&mut output, &mut capacity, path)?;
        }
        retire_sequence(meter, paths.len())?;
        meter.poll()?;
        Ok(output)
    }
}

fn admit_sequence_owner<M: Producer>(meter: &M) -> Result<(), M::Error> {
    meter.prepay_retirement(1)
}

fn retire_sequence<M: Materializer>(meter: &M, count: usize) -> Result<(), M::Error> {
    meter.work(2)?;
    meter.work(count)?;
    meter.work(count)
}

#[cfg(test)]
mod tests;
