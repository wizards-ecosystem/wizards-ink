//! The JSON codecs the compiler derives
//! ([ADR-0159](../../../../../docs/decisions/0159-json-preserves-optional-states.md)).

use crate::ast;
use crate::check::effects::EffectSet;
use crate::check::traits::TraitSet;
use crate::check::types::materialize::{Controlled, Materializer};
use crate::check::types::{ConformanceId, FnId, InterfaceId, ModuleId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::span::Span;

use super::conformances::{
    BoundScope, BoundWitness, ConformanceInfo, Entailment, Head, RequirementInfo,
};
use super::{
    FnInfo, ParamSig, TypeDef, World, bootstrap, copy_ty_for_world, declarations, prepare_ty_drop,
    prepare_ty_vector_drop,
};

/// A derived `conform` block and the type it is written for.
struct Candidate<'ast> {
    module: ModuleId,
    ast: &'ast ast::Module,
    item: usize,
    head: Head,
}

impl World {
    /// `std.json`'s `Json`, when the program imports `std.json`.
    pub(in crate::check) fn json_interface(&self) -> Option<InterfaceId> {
        let json = self.json_module?;
        self.module(json)
            .interfaces
            .get("Json")
            .copied()
            .filter(|id| self.interface_info(*id).module == json)
    }

    /// Whether code in `module` may call `interface`'s requirements through a
    /// bound: `std.json`'s codecs are called only by `std.json`.
    pub(in crate::check) fn requirements_callable_in(
        &self,
        interface: InterfaceId,
        module: ModuleId,
    ) -> bool {
        let owner = self.interface_info(interface).module;
        Some(owner) != self.json_module || owner == module
    }

    /// Whether `module` imports `std.json`, by module or by a type inside it:
    /// only such a module's types derive codecs.
    pub(in crate::check) fn imports_json(&self, module: ModuleId) -> bool {
        let Some(json) = self.json_module else {
            return false;
        };
        let info = self.module(module);
        info.imports.values().any(|id| *id == json)
            || info.types.values().any(|def| match def {
                TypeDef::Struct(id) => self.struct_info(*id).module == json,
                TypeDef::Enum(id) => self.enum_info(*id).module == json,
            })
    }

    /// Whether `id` is a function the compiler derived rather than one
    /// written in the source.
    pub(crate) fn is_derived(&self, id: FnId) -> bool {
        self.fns[id.0 as usize]
            .conformance
            .is_some_and(|conformance| self.conformance_info(conformance).derived)
    }

    /// Registers the derived codec of every type whose parts all have one.
    pub(in crate::check) fn register_derived_codecs_in(
        &mut self,
        budget: &dyn Budget,
        modules: &[(String, &ast::Module)],
        ids: &[ModuleId],
    ) -> Result<(), CompilerError> {
        let meter = Controlled(budget);
        let Some(json) = self.json_interface() else {
            return Ok(());
        };
        let candidates = self.derived_candidates(&meter, modules, ids)?;
        let first = self.conformances.len();
        meter.grow(
            &mut self.conformances,
            &mut self.storage.conformances,
            candidates.len(),
        )?;
        for candidate in &candidates {
            let info = self.provisional_conformance(&meter, candidate, json)?;
            self.conformances.push(info);
        }
        loop {
            meter.poll()?;
            let mut changed = false;
            for index in first..self.conformances.len() {
                meter.work(1)?;
                if self.conformances[index].head.is_none() {
                    continue;
                }
                if !self.parts_have_codecs(&meter, index, json)? {
                    self.conformances[index].head = None;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut admitted = Vec::new();
        meter.grow(&mut admitted, &mut 0, candidates.len())?;
        let mut kept = first;
        for (offset, candidate) in candidates.iter().enumerate() {
            meter.work(1)?;
            if self.conformances[first + offset].head.is_none() {
                continue;
            }
            self.conformances.swap(kept, first + offset);
            admitted.push((kept, candidate));
            kept += 1;
        }
        for index in kept..self.conformances.len() {
            self.conformances[index].prepare_drop(&meter)?;
        }
        self.conformances.truncate(kept);
        for (index, candidate) in admitted {
            meter.work(1)?;
            self.register_codec_functions(
                &meter,
                ConformanceId(meter.index(index)?),
                candidate,
                json,
            )?;
        }
        meter.poll()
    }

    fn derived_candidates<'modules>(
        &self,
        meter: &Controlled<'_>,
        modules: &[(String, &'modules ast::Module)],
        ids: &[ModuleId],
    ) -> Result<Vec<Candidate<'modules>>, CompilerError> {
        let mut candidates = Vec::new();
        let mut capacity = 0;
        for ((_, ast), &module) in modules.iter().zip(ids) {
            meter.work(1)?;
            if !self.declared_by_program(module) || Some(module) == self.json_module {
                continue;
            }
            let start = ast.written_items().len();
            for (offset, item) in ast.derived_items().iter().enumerate() {
                meter.work(1)?;
                let ast::Item::Conform(def) = item else {
                    continue;
                };
                let Some(name) = def.target.first() else {
                    continue;
                };
                meter.work(meter.add(1, name.text.len())?)?;
                let head = match self.module(module).types.get(&name.text) {
                    Some(TypeDef::Struct(id)) if self.struct_info(*id).module == module => {
                        Head::Struct(*id)
                    }
                    Some(TypeDef::Enum(id)) if self.enum_info(*id).module == module => {
                        Head::Enum(*id)
                    }
                    _ => continue,
                };
                // A second declaration of one name has a block of its own, and the registered type has the first.
                meter.work(candidates.len())?;
                if candidates
                    .iter()
                    .any(|candidate: &Candidate<'_>| candidate.head == head)
                {
                    continue;
                }
                meter.grow(&mut candidates, &mut capacity, 1)?;
                candidates.push(Candidate {
                    module,
                    ast,
                    item: meter.add(start, offset)?,
                    head,
                });
            }
        }
        Ok(candidates)
    }

    /// The conformance a candidate has if every part has a codec: its parameters bounded by `Json` and by their own bounds.
    fn provisional_conformance(
        &self,
        meter: &Controlled<'_>,
        candidate: &Candidate<'_>,
        json: InterfaceId,
    ) -> Result<ConformanceInfo, CompilerError> {
        let (generic_names, bounds, declaration) = self.declaration_of(candidate.head);
        let mut names = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut names, &mut 0, generic_names.len())?;
        for name in generic_names {
            names.push(bootstrap::materialize::text_record(meter, name)?);
        }
        let bounds = declarations::resolve_bounds_after_with(meter, candidate.ast, bounds, &[])?;
        let mut witnesses = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut witnesses, &mut 0, names.len())?;
        for param in 0..names.len() {
            witnesses.push(bootstrap::materialize::record(meter, || {
                Ok(BoundWitness {
                    param: meter.index(param)?,
                    interface: json,
                    args: bootstrap::materialize::vector(meter)?,
                })
            })?);
        }
        let mut implementations = bootstrap::materialize::vector(meter)?;
        let count = self.interface_info(json).requirements.len();
        meter.grow(&mut implementations, &mut 0, count)?;
        for _ in 0..count {
            meter.work(1)?;
            implementations.push(None);
        }
        bootstrap::materialize::record(meter, || {
            Ok(ConformanceInfo {
                module: candidate.module,
                item: meter.index(candidate.item)?,
                span: declaration,
                generics: meter.index(names.len())?,
                generic_names: names,
                bounds,
                witnesses,
                head: Some(candidate.head),
                interface: Some(json),
                args: bootstrap::materialize::vector(meter)?,
                implementations,
                derived: true,
            })
        })
    }

    /// Whether every field or payload of the conformance's type has a codec where its bounds hold.
    fn parts_have_codecs(
        &self,
        meter: &Controlled<'_>,
        index: usize,
        json: InterfaceId,
    ) -> Result<bool, CompilerError> {
        let info = &self.conformances[index];
        let scope = BoundScope {
            traits: &info.bounds,
            interfaces: &info.witnesses,
        };
        let has_codec = |ty: &Ty| -> Result<bool, CompilerError> {
            meter.work(1)?;
            let answer = self.entails_with(meter, ty, json, &[], scope)?;
            let holds = matches!(answer, Entailment::Holds(_));
            meter.work(1)?;
            drop(answer);
            Ok(holds)
        };
        match info.head {
            Some(Head::Struct(id)) => {
                for (_, ty) in &self.struct_info(id).fields {
                    if !has_codec(ty)? {
                        return Ok(false);
                    }
                }
            }
            Some(Head::Enum(id)) => {
                for (_, payload) in &self.enum_info(id).variants {
                    for ty in payload {
                        if !has_codec(ty)? {
                            return Ok(false);
                        }
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The four functions after a derived block, each with its requirement's signature read for the conforming type.
    fn register_codec_functions(
        &mut self,
        meter: &Controlled<'_>,
        id: ConformanceId,
        candidate: &Candidate<'_>,
        json: InterfaceId,
    ) -> Result<(), CompilerError> {
        let conformance = self.conformance_info(id);
        let mut substitution = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut substitution, &mut 0, 1)?;
        substitution.push(
            candidate
                .head
                .applied_to_params(meter, conformance.generics)?,
        );
        let mut functions = Vec::new();
        let mut capacity = 0;
        let mut sites = Vec::new();
        let mut sites_capacity = 0;
        let mut implementations = Vec::new();
        let mut implementations_capacity = 0;
        let requirements = &self.interface_info(json).requirements;
        for item in &candidate.ast.items[candidate.item + 1..] {
            meter.work(1)?;
            let ast::Item::Fn(def) = item else {
                break;
            };
            if def.conformance != Some(meter.index(candidate.item)?) {
                break;
            }
            let mut requirement = None;
            for (index, written) in requirements.iter().enumerate() {
                meter.work(1)?;
                if meter.text_eq(&written.name, &def.name.text)? {
                    requirement = Some(index);
                    break;
                }
            }
            let Some(requirement) = requirement else {
                return Err(meter.0.stop_error(CompilerError::Invalidated));
            };
            let written = &requirements[requirement];
            let (params, owned_return_type) =
                codec_signature(meter, written, def, conformance, &substitution)?;
            let fn_id = FnId(meter.index(meter.add(self.fns.len(), functions.len())?)?);
            let info = self.codec_function(meter, id, candidate, def, params, owned_return_type)?;
            meter.grow(&mut functions, &mut capacity, 1)?;
            functions.push(info);
            meter.grow(&mut sites, &mut sites_capacity, 1)?;
            sites.push(((candidate.module, def.site), fn_id));
            meter.grow(&mut implementations, &mut implementations_capacity, 1)?;
            implementations.push((requirement, fn_id));
        }
        prepare_ty_vector_drop(&substitution, meter)?;
        drop(substitution);
        let prepared = self
            .storage
            .fn_sites
            .prepare(meter, &mut self.fn_sites, &sites)?;
        meter.grow(&mut self.fns, &mut self.storage.fns, functions.len())?;
        self.fns.append(&mut functions);
        self.storage
            .fn_sites
            .commit(&mut self.fn_sites, &mut sites, prepared);
        for (requirement, fn_id) in implementations {
            meter.work(1)?;
            self.conformances[id.0 as usize].implementations[requirement] = Some(fn_id);
        }
        Ok(())
    }

    /// A derived codec's type: its parameters' names and bounds, and its declaration, which the generated source has no text for.
    fn declaration_of(&self, head: Head) -> (&[String], &[TraitSet], Span) {
        match head {
            Head::Struct(id) => {
                let info = self.struct_info(id);
                (&info.generic_names, &info.bounds, info.span)
            }
            Head::Enum(id) => {
                let info = self.enum_info(id);
                (&info.generic_names, &info.bounds, info.span)
            }
            _ => unreachable!("a derived codec is written for a struct or an enum"),
        }
    }

    fn codec_function(
        &self,
        meter: &Controlled<'_>,
        id: ConformanceId,
        candidate: &Candidate<'_>,
        def: &ast::FnDef,
        params: Vec<ParamSig>,
        owned_return_type: Ty,
    ) -> Result<FnInfo, CompilerError> {
        let conformance = self.conformance_info(id);
        let leading = Self::leading_witnesses(
            meter,
            &conformance.witnesses,
            bootstrap::materialize::vector(meter)?,
        )?;
        let mut names = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut names, &mut 0, conformance.generic_names.len())?;
        for name in &conformance.generic_names {
            names.push(bootstrap::materialize::text_record(meter, name)?);
        }
        bootstrap::materialize::record(meter, || {
            Ok(FnInfo {
                module: candidate.module,
                site: def.site,
                name: bootstrap::materialize::text(meter, &def.name.text)?,
                name_span: conformance.span,
                docs: bootstrap::materialize::text(meter, "")?,
                generics: conformance.generics,
                generic_names: names,
                bounds: declarations::resolve_bounds_after_with(
                    meter,
                    candidate.ast,
                    &conformance.bounds,
                    &[],
                )?,
                witnesses: leading,
                conformance: Some(id),
                params,
                return_type: owned_return_type,
                declared_effects: EffectSet::new_with(meter)?,
                uses_span: None,
                sig_end: conformance.span.end,
                effect_params: bootstrap::materialize::vector(meter)?,
                body: def.body,
                public: false,
                span: conformance.span,
            })
        })
    }
}

fn codec_signature(
    meter: &Controlled<'_>,
    written: &RequirementInfo,
    def: &ast::FnDef,
    conformance: &ConformanceInfo,
    substitution: &[Ty],
) -> Result<(Vec<ParamSig>, Ty), CompilerError> {
    let mut params = bootstrap::materialize::vector(meter)?;
    meter.grow(&mut params, &mut 0, written.params.len())?;
    for (wanted, param) in written.params.iter().zip(&def.params) {
        let ty = wanted.ty.instantiate_with(meter, substitution)?;
        let owned = copy_ty_for_world(&ty, meter)?;
        prepare_ty_drop(&ty, meter)?;
        drop(ty);
        let label = match &wanted.label {
            Some(label) => Some(bootstrap::materialize::text(meter, label)?),
            None => None,
        };
        params.push(bootstrap::materialize::record(meter, || {
            Ok(ParamSig {
                label,
                pattern: param.pattern,
                inout: wanted.inout,
                read: wanted.read,
                ty: owned,
                default: None,
                span: conformance.span,
                nonescaping: wanted.nonescaping,
            })
        })?);
    }
    let return_type = written.return_type.instantiate_with(meter, substitution)?;
    let owned_return_type = copy_ty_for_world(&return_type, meter)?;
    prepare_ty_drop(&return_type, meter)?;
    drop(return_type);
    Ok((params, owned_return_type))
}
