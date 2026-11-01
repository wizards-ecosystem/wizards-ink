use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, RetirementPermit, reserve_map, reserve_next, reserve_set, reserve_vec, text_eq,
};

use super::identity::{DefinitionKeys, Identity, SourceModule, owned_text, source_slice};

pub(in crate::check) enum Atom {
    Scalar(u64),
    Text(String),
    Definition(Arc<Identity>),
}

impl Retirement for Atom {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        match self {
            Self::Scalar(_) => retire::record(budget, []),
            Self::Text(text) => retire::record(budget, [text]),
            Self::Definition(key) => retire::record(budget, [key]),
        }
    }
}

pub(in crate::check) struct Outline {
    atoms: Vec<Atom>,
    capacity: u64,
}

impl Outline {
    #[cfg(test)]
    pub(super) fn describe(&self) -> String {
        self.atoms
            .iter()
            .map(|atom| match atom {
                Atom::Scalar(value) => format!("scalar:{value}"),
                Atom::Text(value) => format!("text:{value}"),
                Atom::Definition(value) => format!("definition:{}:{}", value.module, value.name),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(super) fn freeze(self, budget: &dyn Budget) -> Result<Arc<Self>, CompilerError> {
        budget.nodes(1)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::new(self)).into_inner())
    }

    pub(super) fn share(
        budget: &dyn Budget,
        outline: &Arc<Self>,
    ) -> Result<Arc<Self>, CompilerError> {
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::clone(outline)).into_inner())
    }

    pub(in crate::check) fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let atoms = retire::admit(budget, 1, Vec::new)?;
        Ok(owner.create(|| Self { atoms, capacity: 0 }).into_inner())
    }

    pub(in crate::check) fn scalar(
        &mut self,
        budget: &dyn Budget,
        value: u64,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        self.push(budget, retire::admit(budget, 1, || Atom::Scalar(value))?)
    }

    pub(in crate::check) fn text(
        &mut self,
        budget: &dyn Budget,
        text: &str,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let text = owned_text(budget, text)?;
        self.push(budget, owner.create(|| Atom::Text(text)).into_inner())
    }

    pub(in crate::check) fn definition(
        &mut self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
    ) -> Result<(), CompilerError> {
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let key = Identity::share(budget, key)?;
        self.push(budget, owner.create(|| Atom::Definition(key)).into_inner())
    }

    pub(in crate::check) fn ty(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        ty: &Ty,
        structs: &[Arc<Identity>],
        enums: &[Arc<Identity>],
    ) -> Result<(), CompilerError> {
        let mut pending = retire::admit(budget, 1, Vec::new)?;
        let mut capacity = 0;
        let outcome = (|| {
            let mut append = |pending: &mut Vec<_>, ty| {
                reserve_next(budget, pending, &mut capacity)?;
                budget.nodes(1)?;
                pending.push(retire::admit(budget, 1, || ty)?);
                Ok::<_, CompilerError>(())
            };
            append(&mut pending, ty)?;
            let mut cursor = 0;
            while cursor < pending.len() {
                budget.work(1)?;
                budget.poll()?;
                let ty = pending[cursor];
                cursor += 1;
                let tag = match ty {
                    Ty::Int => 0,
                    Ty::Float => 1,
                    Ty::Bool => 2,
                    Ty::Str => 3,
                    Ty::Never => 4,
                    Ty::Error => 5,
                    Ty::Tuple(_) => 6,
                    Ty::List(_) => 7,
                    Ty::Map(_, _) => 8,
                    Ty::Set(_) => 9,
                    Ty::Deque(_) => 10,
                    Ty::Heap(_) => 11,
                    Ty::Fn(..) => 12,
                    Ty::Task(_) => 13,
                    Ty::Chan(_) => 14,
                    Ty::Struct(_, _) => 15,
                    Ty::Enum(_, _) => 16,
                    Ty::Param(_) => 17,
                    Ty::Var(_) => 18,
                    Ty::Fixed(_) => 19,
                    Ty::Raw(_) => 20,
                    Ty::Bytes => 21,
                };
                self.scalar(budget, tag)?;
                match ty {
                    Ty::Struct(id, _) => {
                        budget.lookup(1)?;
                        let key = structs
                            .get(id.0 as usize)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        self.definition(budget, key)?;
                    }
                    Ty::Enum(id, _) => {
                        budget.lookup(1)?;
                        let key = enums
                            .get(id.0 as usize)
                            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                        self.definition(budget, key)?;
                    }
                    Ty::Param(index) | Ty::Var(index) => self.scalar(budget, u64::from(*index))?,
                    Ty::Fixed(kind) => self.scalar(budget, *kind as u64)?,
                    Ty::Raw(kind) => self.scalar(budget, *kind as u64)?,
                    Ty::Fn(_, _, row) => match row {
                        crate::check::types::Row::Forwarded => self.scalar(budget, 0)?,
                        crate::check::types::Row::Var(index) => {
                            self.scalar(budget, 1)?;
                            self.scalar(budget, u64::from(*index))?;
                        }
                        crate::check::types::Row::Uses(row) => {
                            self.scalar(budget, 2)?;
                            self.count(budget, row.effects().len())?;
                            for &effect in row.effects() {
                                self.effect(budget, world, effect)?;
                            }
                        }
                    },
                    _ => {}
                }
                let mut count = 0_u64;
                for child in ty.children() {
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?;
                    append(&mut pending, child)?;
                }
                self.scalar(budget, count)?;
            }
            Ok(())
        })();
        retire::finish(budget, pending, outcome)
    }

    pub(in crate::check) fn effects(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        effects: &crate::check::effects::EffectSet,
    ) -> Result<(), CompilerError> {
        self.count(budget, effects.iter().len())?;
        for effect in effects.iter() {
            self.effect(budget, world, effect)?;
        }
        Ok(())
    }

    pub(in crate::check) fn effect(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        effect: crate::check::effects::EffectId,
    ) -> Result<(), CompilerError> {
        budget.lookup(2)?;
        match world.effects.declaration_owner(effect) {
            Some((module, public)) => {
                self.scalar(budget, 1)?;
                self.text(budget, &world.modules[module.0 as usize].name)?;
                self.scalar(budget, u64::from(public))?;
            }
            None => self.scalar(budget, 0)?,
        }
        self.text(budget, world.effects.path(effect))
    }

    pub(in crate::check) fn function(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        sources: &[SourceModule<'_>],
        index: usize,
    ) -> Result<Self, CompilerError> {
        let info = &world.fns[index];
        let mut output = Self::new(budget)?;
        let source_index = (info.module.0 as usize)
            .checked_sub(crate::check::world::STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(1)?;
        let source = sources
            .get(source_index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        output.scalar(budget, u64::from(info.public))?;
        output.bounds(budget, &info.bounds, &info.generic_names)?;
        output.witnesses(budget, world, keys, &info.witnesses)?;
        output.parameters(budget, world, keys, &info.params, Some(source))?;
        output.ty(budget, world, &info.return_type, &keys.structs, &keys.enums)?;
        output.effects(budget, world, &info.declared_effects)?;
        output.count(budget, info.effect_params.len())?;
        for param in &info.effect_params {
            output.scalar(budget, u64::from(*param))?;
        }
        match info.conformance {
            Some(id) => {
                output.scalar(budget, 1)?;
                output.definition(budget, &keys.conformances[id.0 as usize])?;
            }
            None => output.scalar(budget, 0)?,
        }
        Ok(output)
    }

    pub(super) fn authority_header(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        sources: &[SourceModule<'_>],
        index: usize,
    ) -> Result<Self, CompilerError> {
        let info = &world.fns[index];
        let source_index = (info.module.0 as usize)
            .checked_sub(crate::check::world::STD_MODULES)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        budget.lookup(1)?;
        let source = sources
            .get(source_index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut output = Self::new(budget)?;
        output.scalar(budget, u64::from(info.public))?;
        output.bounds(budget, &info.bounds, &info.generic_names)?;
        output.witnesses(budget, world, keys, &info.witnesses)?;
        output.count(budget, info.params.len())?;
        for param in &info.params {
            output.scalar(budget, u64::from(param.inout) | u64::from(param.read) << 1)?;
            match &param.label {
                Some(label) => {
                    output.scalar(budget, 1)?;
                    output.text(budget, label)?;
                }
                None => output.scalar(budget, 0)?,
            }
            output.ty(budget, world, &param.ty, &keys.structs, &keys.enums)?;
            match param.default {
                Some(default) => {
                    output.scalar(budget, 1)?;
                    output.text(
                        budget,
                        source_slice(budget, source.text, source.ast.expr(default).span)?,
                    )?;
                }
                None => output.scalar(budget, 0)?,
            }
        }
        output.ty(budget, world, &info.return_type, &keys.structs, &keys.enums)?;
        match info.conformance {
            Some(id) => {
                output.scalar(budget, 1)?;
                output.definition(budget, &keys.conformances[id.0 as usize])?;
            }
            None => output.scalar(budget, 0)?,
        }
        Ok(output)
    }

    pub(in crate::check) fn structure(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        index: usize,
    ) -> Result<Self, CompilerError> {
        let info = &world.structs[index];
        let mut output = Self::new(budget)?;
        for flag in [info.public, info.opaque, info.resource] {
            output.scalar(budget, u64::from(flag))?;
        }
        output.bounds(budget, &info.bounds, &info.generic_names)?;
        output.count(budget, info.fields.len())?;
        for (name, ty) in &info.fields {
            output.text(budget, name)?;
            output.ty(budget, world, ty, &keys.structs, &keys.enums)?;
        }
        match info.close {
            Some(id) => {
                output.scalar(budget, 1)?;
                output.definition(budget, &keys.functions[id.0 as usize])?;
            }
            None => output.scalar(budget, 0)?,
        }
        Ok(output)
    }

    pub(in crate::check) fn enumeration(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        index: usize,
    ) -> Result<Self, CompilerError> {
        let info = &world.enums[index];
        let mut output = Self::new(budget)?;
        output.scalar(budget, u64::from(info.public))?;
        output.scalar(budget, u64::from(info.opaque))?;
        output.bounds(budget, &info.bounds, &info.generic_names)?;
        output.count(budget, info.variants.len())?;
        for (name, payload) in &info.variants {
            output.text(budget, name)?;
            output.count(budget, payload.len())?;
            for ty in payload {
                output.ty(budget, world, ty, &keys.structs, &keys.enums)?;
            }
        }
        for labels in &info.labels {
            output.count(budget, labels.len())?;
            for label in labels {
                output.text(budget, label)?;
            }
        }
        Ok(output)
    }

    pub(in crate::check) fn interface(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        index: usize,
    ) -> Result<Self, CompilerError> {
        let info = &world.interfaces[index];
        let mut output = Self::new(budget)?;
        output.scalar(budget, u64::from(info.public))?;
        output.bounds(budget, &info.bounds, &info.generic_names)?;
        output.count(budget, info.requirements.len())?;
        for requirement in &info.requirements {
            output.text(budget, &requirement.name)?;
            output.parameters(budget, world, keys, &requirement.params, None)?;
            output.ty(
                budget,
                world,
                &requirement.return_type,
                &keys.structs,
                &keys.enums,
            )?;
            output.effects(budget, world, &requirement.declared_effects)?;
            output.count(budget, requirement.effect_params.len())?;
            for param in &requirement.effect_params {
                output.scalar(budget, u64::from(*param))?;
            }
        }
        Ok(output)
    }

    pub(in crate::check) fn conformance(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        index: usize,
    ) -> Result<Self, CompilerError> {
        use crate::check::world::Head;
        let info = &world.conformances[index];
        let mut output = Self::new(budget)?;
        output.bounds(budget, &info.bounds, &info.generic_names)?;
        output.witnesses(budget, world, keys, &info.witnesses)?;
        let tag = match info.head {
            None => 0,
            Some(Head::Int) => 1,
            Some(Head::Float) => 2,
            Some(Head::Bool) => 3,
            Some(Head::Str) => 4,
            Some(Head::List) => 5,
            Some(Head::Map) => 6,
            Some(Head::Set) => 7,
            Some(Head::Deque) => 8,
            Some(Head::Heap) => 9,
            Some(Head::Task) => 10,
            Some(Head::Chan) => 11,
            Some(Head::Struct(_)) => 12,
            Some(Head::Enum(_)) => 13,
            Some(Head::Bytes) => 14,
            Some(Head::Fixed(_)) => 15,
        };
        output.scalar(budget, tag)?;
        match info.head {
            Some(Head::Fixed(kind)) => output.scalar(budget, kind as u64)?,
            Some(Head::Struct(id)) => output.definition(budget, &keys.structs[id.0 as usize])?,
            Some(Head::Enum(id)) => output.definition(budget, &keys.enums[id.0 as usize])?,
            _ => {}
        }
        match info.interface {
            Some(id) => {
                output.scalar(budget, 1)?;
                output.definition(budget, &keys.interfaces[id.0 as usize])?;
            }
            None => output.scalar(budget, 0)?,
        }
        output.count(budget, info.args.len())?;
        for arg in &info.args {
            output.ty(budget, world, arg, &keys.structs, &keys.enums)?;
        }
        output.count(budget, info.implementations.len())?;
        for implementation in &info.implementations {
            match implementation {
                Some(id) => {
                    output.scalar(budget, 1)?;
                    output.definition(budget, &keys.functions[id.0 as usize])?;
                }
                None => output.scalar(budget, 0)?,
            }
        }
        Ok(output)
    }

    pub(in crate::check) fn constant(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        index: usize,
        inferred: &Ty,
    ) -> Result<Self, CompilerError> {
        let mut output = Self::constant_signature(budget, world, keys, index)?;
        output.ty(budget, world, inferred, &keys.structs, &keys.enums)?;
        Ok(output)
    }

    pub(in crate::check) fn constant_signature(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        index: usize,
    ) -> Result<Self, CompilerError> {
        let info = &world.consts[index];
        let mut output = Self::new(budget)?;
        output.scalar(budget, u64::from(info.public))?;
        match &info.annotation {
            Some(annotation) => {
                output.scalar(budget, 1)?;
                output.ty(budget, world, annotation, &keys.structs, &keys.enums)?;
            }
            None => output.scalar(budget, 0)?,
        }
        Ok(output)
    }

    pub(in crate::check) fn same(
        &self,
        budget: &dyn Budget,
        other: &Self,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if std::ptr::eq(self, other) {
            return Ok(true);
        }
        if self.atoms.len() != other.atoms.len() {
            return Ok(false);
        }
        for (left, right) in self.atoms.iter().zip(&other.atoms) {
            budget.work(1)?;
            budget.poll()?;
            let equal = match (left, right) {
                (Atom::Scalar(left), Atom::Scalar(right)) => left == right,
                (Atom::Text(left), Atom::Text(right)) => text_eq(budget, left, right)?,
                (Atom::Definition(left), Atom::Definition(right)) => left.same(budget, right)?,
                _ => false,
            };
            if !equal {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn push(&mut self, budget: &dyn Budget, atom: Atom) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let needed = self
            .atoms
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut self.atoms, &mut self.capacity, needed)?;
        self.atoms.push(atom);
        Ok(())
    }

    fn count(&mut self, budget: &dyn Budget, count: usize) -> Result<(), CompilerError> {
        self.scalar(
            budget,
            u64::try_from(count).map_err(|_| budget.overflow_error())?,
        )
    }

    fn bounds(
        &mut self,
        budget: &dyn Budget,
        bounds: &[crate::check::traits::TraitSet],
        names: &[String],
    ) -> Result<(), CompilerError> {
        self.count(budget, bounds.len())?;
        for bound in bounds {
            self.count(budget, bound.len())?;
            for requirement in bound {
                self.scalar(budget, *requirement as u64)?;
            }
        }
        self.count(budget, names.len())?;
        for name in names {
            self.text(budget, name)?;
        }
        Ok(())
    }

    fn witnesses(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        witnesses: &[crate::check::world::BoundWitness],
    ) -> Result<(), CompilerError> {
        self.count(budget, witnesses.len())?;
        for witness in witnesses {
            self.scalar(budget, u64::from(witness.param))?;
            budget.lookup(1)?;
            self.definition(budget, &keys.interfaces[witness.interface.0 as usize])?;
            self.count(budget, witness.args.len())?;
            for arg in &witness.args {
                self.ty(budget, world, arg, &keys.structs, &keys.enums)?;
            }
        }
        Ok(())
    }

    fn parameters(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
        params: &[crate::check::world::ParamSig],
        source: Option<&SourceModule<'_>>,
    ) -> Result<(), CompilerError> {
        self.count(budget, params.len())?;
        for param in params {
            self.scalar(budget, u64::from(param.inout) | u64::from(param.read) << 1)?;
            self.scalar(budget, u64::from(param.nonescaping))?;
            match &param.label {
                Some(label) => {
                    self.scalar(budget, 1)?;
                    self.text(budget, label)?;
                }
                None => self.scalar(budget, 0)?,
            }
            self.ty(budget, world, &param.ty, &keys.structs, &keys.enums)?;
            match param.default {
                Some(default) => {
                    self.scalar(budget, 1)?;
                    let source =
                        source.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
                    self.text(
                        budget,
                        source_slice(budget, source.text, source.ast.expr(default).span)?,
                    )?;
                }
                None => self.scalar(budget, 0)?,
            }
        }
        Ok(())
    }

    fn definitions(&self) -> impl Iterator<Item = &Arc<Identity>> {
        self.atoms.iter().filter_map(|atom| match atom {
            Atom::Definition(key) => Some(key),
            _ => None,
        })
    }
}

impl Retirement for Outline {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.atoms])
    }
}

pub(in crate::check) struct Version {
    pub(in crate::check) key: Arc<Identity>,
    pub(in crate::check) outline: Outline,
    pub(in crate::check) index: u32,
}

impl Version {
    pub(in crate::check) fn share(
        budget: &dyn Budget,
        version: &Arc<Self>,
    ) -> Result<Arc<Self>, CompilerError> {
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::clone(version)).into_inner())
    }
}

impl Retirement for Version {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.key, &self.outline])
    }
}

struct VersionRows {
    versions: Vec<Arc<Version>>,
    buckets: HashMap<u64, (Vec<usize>, u64)>,
    version_capacity: u64,
    bucket_capacity: u64,
}

impl VersionRows {
    fn append(
        &mut self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
        outline: Outline,
        index: u32,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.nodes(2)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        let key = Identity::share(budget, key)?;
        let fingerprint = key.fingerprint;
        let version = record
            .create(|| Version {
                key,
                outline,
                index,
            })
            .into_inner();
        let version = handle.create(|| Arc::new(version)).into_inner();
        reserve_next(budget, &mut self.versions, &mut self.version_capacity)?;
        let slot = self.versions.len();
        self.versions.push(version);
        budget.lookup(8)?;
        if !self.buckets.contains_key(&fingerprint) {
            let needed = self
                .buckets
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_map(budget, &mut self.buckets, &mut self.bucket_capacity, needed)?;
            budget.nodes(3)?;
            let pair = RetirementPermit::new(budget, 2)?;
            let bucket = RetirementPermit::new(budget, 2)?;
            let values = retire::admit(budget, 1, Vec::new)?;
            let bucket = bucket.create(|| (values, 0)).into_inner();
            let (key, bucket) = pair.create(|| (fingerprint, bucket)).into_inner();
            self.buckets.insert(key, bucket);
        }
        budget.lookup(8)?;
        let (values, capacity) = self
            .buckets
            .get_mut(&fingerprint)
            .expect("admitted definition bucket");
        reserve_next(budget, values, capacity)?;
        budget.nodes(1)?;
        values.push(retire::admit(budget, 1, || slot)?);
        Ok(())
    }

    fn append_declarations(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        keys: &DefinitionKeys,
    ) -> Result<(), CompilerError> {
        for (index, key) in keys.effects.iter().enumerate() {
            let id = crate::check::effects::EffectId(
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            );
            let mut outline = Outline::new(budget)?;
            budget.lookup(4)?;
            outline.scalar(budget, u64::from(world.effects.is_declared(id)))?;
            let public = world
                .effects
                .declaration_owner(id)
                .is_none_or(|(_, public)| public);
            outline.scalar(budget, u64::from(public))?;
            self.append(budget, key, outline, id.0)?;
        }
        for (index, key) in keys.structs.iter().enumerate() {
            self.append(
                budget,
                key,
                Outline::structure(budget, world, keys, index)?,
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )?;
        }
        for (index, key) in keys.enums.iter().enumerate() {
            self.append(
                budget,
                key,
                Outline::enumeration(budget, world, keys, index)?,
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )?;
        }
        for (index, key) in keys.interfaces.iter().enumerate() {
            self.append(
                budget,
                key,
                Outline::interface(budget, world, keys, index)?,
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )?;
        }
        for (index, key) in keys.conformances.iter().enumerate() {
            self.append(
                budget,
                key,
                Outline::conformance(budget, world, keys, index)?,
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )?;
        }
        Ok(())
    }
}

pub(in crate::check) struct CatalogFacts {
    pub(in crate::check) keys: DefinitionKeys,
    versions: Vec<Arc<Version>>,
    buckets: HashMap<u64, (Vec<usize>, u64)>,
    initial_types: Vec<Ty>,
    namespace: Option<Weak<crate::check::world::World>>,
}

impl CatalogFacts {
    fn share(budget: &dyn Budget, facts: &Arc<Self>) -> Result<Arc<Self>, CompilerError> {
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::clone(facts)).into_inner())
    }

    fn matches_world(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(
            matches!(&self.namespace, Some(anchor) if anchor.strong_count() != 0 && std::ptr::eq(anchor.as_ptr(), world)),
        )
    }
}

impl Retirement for CatalogFacts {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(
            budget,
            [
                &self.keys as &dyn Retirement,
                &self.versions,
                &self.buckets,
                &self.initial_types,
                &self.namespace,
            ],
        )
    }
}

pub(in crate::check) struct Catalog {
    facts: Arc<CatalogFacts>,
    replacements: HashMap<usize, Arc<Version>>,
    replacement_capacity: u64,
    evaluations: RefCell<Option<super::dependencies::Evaluations>>,
    mappings: super::identity::Mappings<usize>,
}

impl Catalog {
    #[cfg(test)]
    pub(super) fn evaluations_unborrowed(&self) -> bool {
        self.evaluations.try_borrow_mut().is_ok()
    }

    pub(super) fn with_evaluations<T>(
        &self,
        budget: &dyn Budget,
        work: impl FnOnce(&mut super::dependencies::Evaluations) -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let evaluations = self.evaluations.borrow_mut().take();
        let Some(mut evaluations) = evaluations else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        let result = work(&mut evaluations);
        *self.evaluations.borrow_mut() = Some(evaluations);
        result
    }

    pub(in crate::check) fn replace_constant(
        &mut self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        index: usize,
        ty: &Ty,
    ) -> Result<(), CompilerError> {
        budget.lookup(1)?;
        let key = &self.keys.constants[index];
        budget.lookup(8)?;
        let Some((indices, _)) = self.buckets.get(&key.fingerprint) else {
            return Err(budget.stop_error(CompilerError::Invalidated));
        };
        let mut slot = None;
        for candidate in indices {
            budget.work(1)?;
            let version = self.version(budget, *candidate)?;
            if version.index as usize == index && version.key.same(budget, key)? {
                slot = Some(*candidate);
                break;
            }
        }
        let slot = slot.ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let outline = Outline::constant(budget, world, &self.keys, index, ty)?;
        budget.nodes(2)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        let key = Identity::share(budget, key)?;
        let index = u32::try_from(index).map_err(|_| budget.overflow_error())?;
        let version = record
            .create(|| Version {
                key,
                outline,
                index,
            })
            .into_inner();
        let version = handle.create(|| Arc::new(version)).into_inner();
        budget.poll()?;
        let previous = self.evaluations.get_mut().take();
        let next = super::dependencies::Evaluations::new(budget)?;
        retire::finish(budget, previous, Ok(()))?;
        *self.evaluations.get_mut() = Some(next);
        budget.lookup(std::mem::size_of::<usize>() as u64)?;
        let new_entry = !self.replacements.contains_key(&slot);
        if new_entry {
            let needed = self
                .replacements
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_map(
                budget,
                &mut self.replacements,
                &mut self.replacement_capacity,
                needed,
            )?;
        }
        budget.nodes(1)?;
        let entry = RetirementPermit::new(budget, 1)?;
        budget.poll()?;
        let (slot, version) = entry.create(|| (slot, version)).into_inner();
        let old = self.replacements.insert(slot, version);
        retire::finish(budget, old, Ok(()))
    }

    #[cfg(test)]
    pub(in crate::check) fn create(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        sources: &[SourceModule<'_>],
        const_tys: &[Ty],
    ) -> Result<Self, CompilerError> {
        Self::new_in(budget, world, sources, const_tys, None)
    }

    pub(in crate::check) fn new_bound(
        budget: &dyn Budget,
        world: &Arc<crate::check::world::World>,
        sources: &[SourceModule<'_>],
        const_tys: &[Ty],
    ) -> Result<Self, CompilerError> {
        Self::new_in(budget, world, sources, const_tys, Some(world))
    }

    pub(in crate::check) fn capture_initial(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        coordinates: &super::components::Coordinates,
    ) -> Result<Option<InitialCatalog>, CompilerError> {
        budget.nodes(1)?;
        let option = RetirementPermit::new(budget, 1)?;
        if !self.facts.matches_world(budget, world)? {
            return Ok(None);
        }
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let facts = CatalogFacts::share(budget, &self.facts)?;
        let coordinates = coordinates.weak_data(budget)?;
        budget.poll()?;
        Ok(option
            .create(|| {
                Some(
                    owner
                        .create(|| InitialCatalog { facts, coordinates })
                        .into_inner(),
                )
            })
            .into_inner())
    }

    pub(super) fn share_namespace(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
    ) -> Result<Option<Weak<crate::check::world::World>>, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        budget.nodes(1)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let namespace = match &self.namespace {
            Some(anchor) if anchor.strong_count() != 0 && std::ptr::eq(anchor.as_ptr(), world) => {
                budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
                let weak = RetirementPermit::new(budget, 1)?;
                budget.poll()?;
                Some(weak.create(|| Weak::clone(anchor)).into_inner())
            }
            _ => None,
        };
        budget.poll()?;
        Ok(owner.create(|| namespace).into_inner())
    }

    pub(super) fn same_namespace(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        captured: Option<&Weak<crate::check::world::World>>,
    ) -> Result<bool, CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        Ok(
            matches!((&self.namespace, captured), (Some(current), Some(previous))
            if current.strong_count() != 0
                && Weak::ptr_eq(current, previous)
                && std::ptr::eq(current.as_ptr(), world)),
        )
    }

    pub(in crate::check) fn dependency_closure<'catalog>(
        &'catalog self,
        budget: &dyn Budget,
        outlines: &[&'catalog Outline],
        additional: &[&'catalog Arc<Identity>],
    ) -> Result<Option<Vec<Arc<Version>>>, CompilerError> {
        budget.nodes(3)?;
        let mut pending = retire::admit(budget, 1, Vec::new)?;
        let mut found = retire::admit(budget, 1, HashSet::new)?;
        let mut versions = retire::admit(budget, 1, Vec::new)?;
        let mut pending_capacity = 0;
        let mut found_capacity = 0;
        let mut version_capacity = 0;
        let outcome = (|| {
            let mut append = |pending: &mut Vec<_>, key| {
                reserve_next(budget, pending, &mut pending_capacity)?;
                budget.nodes(1)?;
                pending.push(retire::admit(budget, 1, || key)?);
                Ok::<_, CompilerError>(())
            };
            for outline in outlines {
                for key in outline.definitions() {
                    append(&mut pending, key)?;
                }
            }
            for key in additional {
                append(&mut pending, *key)?;
            }
            let mut cursor = 0;
            while cursor < pending.len() {
                budget.work(1)?;
                budget.poll()?;
                let key = pending[cursor];
                cursor += 1;
                if matches!(
                    key.kind,
                    super::identity::Kind::Module | super::identity::Kind::Test
                ) {
                    continue;
                }
                let Some(version) = self.find(budget, key)? else {
                    return Ok(false);
                };
                let identity = Arc::as_ptr(version) as usize;
                budget.lookup(std::mem::size_of::<usize>() as u64)?;
                if found.contains(&identity) {
                    continue;
                }
                let needed = found
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                reserve_set(budget, &mut found, &mut found_capacity, needed)?;
                budget.nodes(1)?;
                found.insert(retire::admit(budget, 1, || identity)?);
                reserve_next(budget, &mut versions, &mut version_capacity)?;
                versions.push(Version::share(budget, version)?);
                for key in version.outline.definitions() {
                    append(&mut pending, key)?;
                }
            }
            Ok(true)
        })();
        let accepted = retire::finish(budget, pending, outcome);
        let accepted = retire::finish(budget, found, accepted)?;
        if accepted {
            Ok(Some(versions))
        } else {
            retire::finish(budget, versions, Ok(()))?;
            Ok(None)
        }
    }

    pub(in crate::check) fn find(
        &self,
        budget: &dyn Budget,
        key: &Identity,
    ) -> Result<Option<&Arc<Version>>, CompilerError> {
        self.find_position(budget, key)?
            .map(|index| self.version(budget, index))
            .transpose()
    }

    pub(in crate::check) fn find_shared(
        &self,
        budget: &dyn Budget,
        key: &Arc<Identity>,
    ) -> Result<Option<&Arc<Version>>, CompilerError> {
        let index = self
            .mappings
            .resolve(budget, key, || self.find_position(budget, key))?;
        index.map(|index| self.version(budget, index)).transpose()
    }

    fn version(&self, budget: &dyn Budget, index: usize) -> Result<&Arc<Version>, CompilerError> {
        budget.lookup(std::mem::size_of::<usize>() as u64)?;
        if let Some(version) = self.replacements.get(&index) {
            return Ok(version);
        }
        budget.lookup(1)?;
        self.facts
            .versions
            .get(index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    }

    fn new_in(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        sources: &[SourceModule<'_>],
        const_tys: &[Ty],
        namespace: Option<&Arc<crate::check::world::World>>,
    ) -> Result<Self, CompilerError> {
        budget.nodes(4)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let namespace = bind_namespace(budget, namespace)?;
        let keys = DefinitionKeys::create(budget, world, sources)?;
        let mut rows = VersionRows {
            versions: retire::admit(budget, 1, Vec::new)?,
            buckets: retire::admit(budget, 1, HashMap::new)?,
            version_capacity: 0,
            bucket_capacity: 0,
        };
        rows.append_declarations(budget, world, &keys)?;
        for (index, key) in keys.functions.iter().enumerate() {
            rows.append(
                budget,
                key,
                Outline::function(budget, world, &keys, sources, index)?,
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )?;
        }
        for (index, key) in keys.constants.iter().enumerate() {
            budget.lookup(1)?;
            let ty = const_tys
                .get(index)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            rows.append(
                budget,
                key,
                Outline::constant(budget, world, &keys, index, ty)?,
                u32::try_from(index).map_err(|_| budget.overflow_error())?,
            )?;
        }
        let VersionRows {
            versions, buckets, ..
        } = rows;
        let mut initial_types = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut initial_types, &mut 0, const_tys.len())?;
        for ty in const_tys {
            budget.work(1)?;
            initial_types.push(ty.copy_in(budget)?);
        }
        budget.nodes(1)?;
        budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        let facts = owner
            .create(|| CatalogFacts {
                keys,
                versions,
                buckets,
                initial_types,
                namespace,
            })
            .into_inner();
        let facts = handle.create(|| Arc::new(facts)).into_inner();
        Self::from_facts(budget, facts)
    }

    fn find_position(
        &self,
        budget: &dyn Budget,
        key: &Identity,
    ) -> Result<Option<usize>, CompilerError> {
        budget.lookup(8)?;
        let Some((candidates, _)) = self.buckets.get(&key.fingerprint) else {
            return Ok(None);
        };
        let mut found = None;
        for index in candidates {
            budget.lookup(1)?;
            let version = self.version(budget, *index)?;
            if key.same(budget, &version.key)? {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(*index);
            }
        }
        Ok(found)
    }

    fn from_facts(budget: &dyn Budget, facts: Arc<CatalogFacts>) -> Result<Self, CompilerError> {
        budget.nodes(2)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let replacements = retire::admit(budget, 1, HashMap::new)?;
        let evaluations = super::dependencies::Evaluations::new(budget)?;
        let mappings = super::identity::Mappings::new(budget)?;
        budget.poll()?;
        Ok(owner
            .create(|| Self {
                facts,
                replacements,
                replacement_capacity: 0,
                evaluations: RefCell::new(Some(evaluations)),
                mappings,
            })
            .into_inner())
    }
}

impl std::ops::Deref for Catalog {
    type Target = CatalogFacts;
    fn deref(&self) -> &Self::Target {
        &self.facts
    }
}

impl Retirement for Catalog {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        let evaluations = self.evaluations.borrow_mut().take();
        let result = retire::record(
            budget,
            [
                &self.facts as &dyn Retirement,
                &self.replacements,
                &evaluations,
                &self.mappings,
            ],
        );
        *self.evaluations.borrow_mut() = evaluations;
        result
    }
}

pub(in crate::check) struct InitialCatalog {
    facts: Arc<CatalogFacts>,
    coordinates: Weak<super::components::CoordinateData>,
}

impl InitialCatalog {
    pub(in crate::check) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut super::RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        super::count_owner(budget, &mut counts.initial_catalogs)?;
        super::count_owner(budget, &mut counts.catalog_facts)?;
        for _ in &self.facts.versions {
            super::count_owner(budget, &mut counts.initial_catalog_versions)?;
        }
        budget.work(1)?;
        budget.poll()?;
        if self.facts.namespace.is_some() {
            super::count_owner(budget, &mut counts.catalog_world_anchors)?;
        }
        super::count_owner(budget, &mut counts.catalog_coordinate_anchors)
    }

    pub(in crate::check) fn reuse(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        coordinates: &Arc<super::components::CoordinateData>,
        initial_types: &[Ty],
    ) -> Result<Option<Catalog>, CompilerError> {
        if !self.facts.matches_world(budget, world)?
            || !super::components::CoordinateData::same_allocation(
                budget,
                coordinates,
                &self.coordinates,
            )?
        {
            return Ok(None);
        }
        budget.work(1)?;
        budget.poll()?;
        if initial_types.len() != self.facts.initial_types.len() {
            return Ok(None);
        }
        for (current, original) in initial_types.iter().zip(&self.facts.initial_types) {
            budget.work(1)?;
            if !current.equal_for(
                original,
                &crate::check::types::materialize::Controlled(budget),
            )? {
                return Ok(None);
            }
        }
        let facts = CatalogFacts::share(budget, &self.facts)?;
        Catalog::from_facts(budget, facts).map(Some)
    }
}

impl Retirement for InitialCatalog {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::record(budget, [&self.facts as &dyn Retirement, &self.coordinates])
    }
}

impl Retirement for Arc<Outline> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<Version> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

impl Retirement for Arc<CatalogFacts> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

pub(super) fn bind_namespace(
    budget: &dyn Budget,
    world: Option<&Arc<crate::check::world::World>>,
) -> Result<Option<Weak<crate::check::world::World>>, CompilerError> {
    budget.nodes(1)?;
    let owner = RetirementPermit::new(budget, 1)?;
    let namespace = match world {
        Some(world) => {
            budget.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
            let weak = RetirementPermit::new(budget, 1)?;
            budget.poll()?;
            Some(weak.create(|| Arc::downgrade(world)).into_inner())
        }
        None => None,
    };
    budget.poll()?;
    Ok(owner.create(|| namespace).into_inner())
}
