use crate::check::infer::TableStorage;
use crate::check::traits::{Trait, TraitSet};
use crate::check::types::materialize::{Controlled, Ordinary, Producer, ordinary};
use crate::check::types::{EnumId, ModuleId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;

use super::materialize;
use super::policy::{DeclarationPolicy, with_diagnostic_batch};
use super::{
    EnumInfo, FnInfo, STD_MODULES, StructInfo, TypeDef, ValueDef, World, joined_text,
    prepare_bounds_drop,
};

impl World {
    /// An ordinary opaque type publicly promises `Copy`, so that promise is checked where the representation is known.
    pub fn validate_opaque_copy_contracts(&self, diagnostics: &mut [Vec<Diagnostic>]) {
        for (slot, diagnostics) in diagnostics.iter_mut().enumerate() {
            let module_id = ModuleId((slot + STD_MODULES) as u32);
            ordinary(self.validate_opaque_copy_contracts_with(
                &Ordinary,
                module_id,
                diagnostics,
                &(),
            ));
        }
    }

    pub(in crate::check) fn validate_opaque_copy_contracts_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.validate_opaque_copy_contracts_with(
            &Controlled(budget),
            module_id,
            diagnostics,
            storage,
        )
    }

    /// A `pub` item may not name a private type in its signature.
    pub fn check_public_signatures(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        ordinary(self.check_public_signatures_with(&Ordinary, module_id, diagnostics, &()));
    }

    pub(in crate::check) fn check_public_signatures_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        self.check_public_signatures_with(&Controlled(budget), module_id, diagnostics, storage)
    }

    #[cfg(test)]
    pub(super) fn private_types_in(&self, module_id: ModuleId, ty: &Ty, names: &mut Vec<String>) {
        names.extend(ordinary(
            self.private_types_in_with(&Ordinary, module_id, ty),
        ));
    }

    fn validate_opaque_copy_contracts_with<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            for (index, info) in self.structs.iter().enumerate() {
                meter.work(1)?;
                if info.module != module_id || !info.public || !info.opaque || info.resource {
                    continue;
                }
                let ty =
                    generic_nominal_type(meter, info.generics, StructId(index as u32), Ty::Struct)?;
                let bounds = all_copyable(meter, info.generics)?;
                let holds = meter.holds_trait(self, module_id, &ty, Trait::Copy, &bounds)?;
                prepare_bounds_drop(&bounds, meter)?;
                if !holds {
                    report_opaque_copy_contract(meter, staged, &info.name, info.name_span)?;
                }
            }
            for (index, info) in self.enums.iter().enumerate() {
                meter.work(1)?;
                if info.module != module_id || !info.public || !info.opaque {
                    continue;
                }
                let ty =
                    generic_nominal_type(meter, info.generics, EnumId(index as u32), Ty::Enum)?;
                let bounds = all_copyable(meter, info.generics)?;
                let holds = meter.holds_trait(self, module_id, &ty, Trait::Copy, &bounds)?;
                prepare_bounds_drop(&bounds, meter)?;
                if !holds {
                    report_opaque_copy_contract(meter, staged, &info.name, info.name_span)?;
                }
            }
            meter.poll()
        })
    }

    fn check_public_signatures_with<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &M::Diagnostics,
    ) -> Result<(), M::Error> {
        with_diagnostic_batch(meter, diagnostics, storage, |staged| {
            self.check_public_values(meter, module_id, staged)?;
            self.check_public_interfaces(meter, module_id, staged)?;
            self.check_public_types(meter, module_id, staged)?;
            meter.poll()
        })
    }

    fn private_types_in_with<M: Producer>(
        &self,
        meter: &M,
        module_id: ModuleId,
        ty: &Ty,
    ) -> Result<Vec<String>, M::Error> {
        let mut names: Vec<String> = materialize::vector(meter)?;
        let mut names_capacity = 0;
        let mut pending = materialize::vector(meter)?;
        let mut pending_capacity = 0;
        meter.grow(&mut pending, &mut pending_capacity, 1)?;
        pending.push(ty);
        while !pending.is_empty() {
            meter.work(1)?;
            meter.poll()?;
            let ty = pending.pop().expect("a pending public signature type");
            let info = match ty {
                Ty::Struct(id, _) => {
                    let info = self.struct_info(*id);
                    Some((info.module, info.public, &info.name))
                }
                Ty::Enum(id, _) => {
                    let info = self.enum_info(*id);
                    Some((info.module, info.public, &info.name))
                }
                _ => None,
            };
            if let Some((module, public, name)) = info
                && module == module_id
                && !public
            {
                let mut present = false;
                for found in &names {
                    if meter.text_eq(found, name)? {
                        present = true;
                        break;
                    }
                }
                if !present {
                    let name = materialize::text_record(meter, name)?;
                    meter.grow(&mut names, &mut names_capacity, 1)?;
                    names.push(name);
                }
            }
            for child in ty.children().rev() {
                meter.work(1)?;
                meter.grow(&mut pending, &mut pending_capacity, 1)?;
                pending.push(child);
            }
        }
        meter.poll()?;
        Ok(names)
    }

    fn check_public_values<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        staged: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let module = self.module(module_id);
        for def in module.values.values() {
            meter.work(1)?;
            match def {
                ValueDef::Fns(ids) => {
                    for &id in ids {
                        meter.work(1)?;
                        self.check_public_function(meter, module_id, staged, self.fn_info(id))?;
                    }
                }
                ValueDef::Const(id) => {
                    let info = self.const_info(*id);
                    if let (true, Some(ty)) = (info.public, info.annotation.as_ref()) {
                        let what = public_surface_text(meter, "the type of `pub let ", &info.name)?;
                        self.report_private_types_with(
                            meter, staged, module_id, ty, info.span, &what,
                        )?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn check_public_interfaces<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        staged: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let module = self.module(module_id);
        for id in module.interfaces.values() {
            meter.work(1)?;
            let info = self.interface_info(*id);
            if info.module != module_id || !info.public {
                continue;
            }
            let what =
                public_surface_text(meter, "the requirements of `pub interface ", &info.name)?;
            for requirement in &info.requirements {
                meter.work(1)?;
                for param in &requirement.params {
                    meter.work(1)?;
                    self.report_private_types_with(
                        meter, staged, module_id, &param.ty, param.span, &what,
                    )?;
                }
                self.report_private_types_with(
                    meter,
                    staged,
                    module_id,
                    &requirement.return_type,
                    requirement.span,
                    &what,
                )?;
            }
        }
        Ok(())
    }

    fn check_public_types<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        staged: &mut M::DiagnosticStaging,
    ) -> Result<(), M::Error> {
        let module = self.module(module_id);
        for def in module.types.values() {
            meter.work(1)?;
            match *def {
                TypeDef::Struct(id) => {
                    self.check_public_struct(meter, module_id, staged, self.struct_info(id))?;
                }
                TypeDef::Enum(id) => {
                    self.check_public_enum(meter, module_id, staged, self.enum_info(id))?;
                }
            }
        }
        Ok(())
    }

    fn check_public_function<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        staged: &mut M::DiagnosticStaging,
        info: &FnInfo,
    ) -> Result<(), M::Error> {
        if !info.public {
            return Ok(());
        }
        let what = public_surface_text(meter, "the signature of `pub fn ", &info.name)?;
        for param in &info.params {
            meter.work(1)?;
            self.report_private_types_with(meter, staged, module_id, &param.ty, param.span, &what)?;
        }
        self.report_private_types_with(
            meter,
            staged,
            module_id,
            &info.return_type,
            info.span,
            &what,
        )
    }

    fn report_private_types_with<M: DeclarationPolicy>(
        &self,
        meter: &M,
        diagnostics: &mut M::DiagnosticStaging,
        module_id: ModuleId,
        ty: &Ty,
        span: Span,
        what: &str,
    ) -> Result<(), M::Error> {
        for name in self.private_types_in_with(meter, module_id, ty)? {
            meter.staged_diagnostic(
                diagnostics,
                "private-in-public",
                span,
                format_args!(
                    "`{name}` is private to this module, so it cannot appear in {what}: \
                     mark `{name}` `pub`, or keep this out of the module's surface"
                ),
            )?;
        }
        Ok(())
    }

    fn check_public_struct<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        staged: &mut M::DiagnosticStaging,
        info: &StructInfo,
    ) -> Result<(), M::Error> {
        if !info.public || info.opaque {
            return Ok(());
        }
        let what = public_surface_text(meter, "the fields of `pub struct ", &info.name)?;
        for (_, ty) in &info.fields {
            meter.work(1)?;
            self.report_private_types_with(meter, staged, module_id, ty, info.span, &what)?;
        }
        Ok(())
    }

    fn check_public_enum<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        staged: &mut M::DiagnosticStaging,
        info: &EnumInfo,
    ) -> Result<(), M::Error> {
        if !info.public || info.opaque {
            return Ok(());
        }
        let what = public_surface_text(meter, "the payloads of `pub enum ", &info.name)?;
        for (_, payload) in &info.variants {
            meter.work(1)?;
            for ty in payload {
                meter.work(1)?;
                self.report_private_types_with(meter, staged, module_id, ty, info.span, &what)?;
            }
        }
        Ok(())
    }
}

/// The contract's assumption: outside its module an opaque type is copyable exactly when its arguments are.
fn all_copyable<M: DeclarationPolicy>(meter: &M, generics: u32) -> Result<Vec<TraitSet>, M::Error> {
    let mut bounds = materialize::vector(meter)?;
    meter.grow(&mut bounds, &mut 0, generics as usize)?;
    for _ in 0..generics {
        bounds.push(meter.close_traits(&[Trait::Copy])?);
    }
    Ok(bounds)
}

fn generic_nominal_type<M: Producer, Id: Copy>(
    meter: &M,
    generics: u32,
    id: Id,
    make: impl FnOnce(Id, Vec<Ty>) -> Ty,
) -> Result<Ty, M::Error> {
    let mut args = materialize::vector(meter)?;
    let mut capacity = 0;
    meter.grow(&mut args, &mut capacity, generics as usize)?;
    for index in 0..generics {
        args.push(materialize::leaf(meter, || Ty::Param(index))?);
    }
    materialize::nominal(meter, id, args, make)
}

fn report_opaque_copy_contract<M: DeclarationPolicy>(
    meter: &M,
    staged: &mut M::DiagnosticStaging,
    name: &str,
    name_span: Span,
) -> Result<(), M::Error> {
    meter.staged_diagnostic_with_fixit(
        staged,
        "opaque-copy-contract",
        name_span,
        format_args!(
            "ordinary opaque type `{name}` promises `Copy`, but its hidden representation is not copyable"
        ),
        format_args!("represent linear state with an `opaque resource` and public operations"),
        Applicability::MaybeIncorrect,
    )
}

fn public_surface_text<M: Producer>(
    meter: &M,
    prefix: &str,
    name: &str,
) -> Result<String, M::Error> {
    joined_text(meter, &[prefix, name, "`"])
}
