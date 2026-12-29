use std::collections::HashMap;

use crate::ast;
use crate::check::effects::EffectSet;
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::TransferredVec;
use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer, Producer};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;
use wizir::ids::{ConstId, EnumId, FnId, ModuleId, StructId};

use super::conformances::{ConformanceUpdate, InterfaceBounds, InterfaceUpdate};
use super::materialize;
use super::policy::with_diagnostic_batch;
use super::storage::MapStorage;
use super::type_lowering::{
    BoundRequirement, HashablePosition, HashableRequirement, TypeBoundScope, TypeCheckMode,
    TypeLoweringOutput, TypeLoweringScope, report_error,
};
use super::{
    BoundWitness, ConformanceId, ParamSig, Row, SignatureTypeCheck, TypeDef, ValueDef, World,
    declarations, prepare_bounds_drop, prepare_field_vector_drop, prepare_param_vector_drop,
    prepare_texts_drop, prepare_ty_drop, prepare_ty_vector_drop, prepare_variant_vector_drop,
};

type BareVariantMap = HashMap<String, Vec<(EnumId, u32)>>;
type PreparedBareVariants = (BareVariantMap, MapStorage);

struct EnumSignatureUpdate {
    id: EnumId,
    variants: Vec<(String, Vec<Ty>)>,
    labels: Vec<Vec<String>>,
}

struct BareVariantEntry {
    name: String,
    id: EnumId,
    index: u32,
}

struct FunctionSignatureUpdate {
    id: FnId,
    witnesses: Vec<BoundWitness>,
    params: Vec<ParamSig>,
    return_type: Ty,
    declared_effects: EffectSet,
    effect_params: Vec<u32>,
}

struct SignatureDrafts {
    consts: Vec<(ConstId, Option<Ty>)>,
    consts_capacity: u64,
    functions: Vec<FunctionSignatureUpdate>,
    functions_capacity: u64,
    conformances: Vec<ConformanceUpdate>,
    conformances_capacity: u64,
    interfaces: Vec<InterfaceUpdate>,
    interfaces_capacity: u64,
    enums: Vec<EnumSignatureUpdate>,
    enums_capacity: u64,
    structs: Vec<(StructId, Vec<(String, Ty)>)>,
    structs_capacity: u64,
    bare_variants: Vec<BareVariantEntry>,
    bare_capacity: u64,
}

struct SignaturePlan {
    structs: Vec<(StructId, Vec<(String, Ty)>)>,
    enums: Vec<EnumSignatureUpdate>,
    interfaces: Vec<InterfaceUpdate>,
    conformances: Vec<ConformanceUpdate>,
    functions: Vec<FunctionSignatureUpdate>,
    consts: Vec<(ConstId, Option<Ty>)>,
    variants: BareVariantMap,
    variant_storage: MapStorage,
    checks: Vec<SignatureTypeCheck>,
}

impl World {
    pub(in crate::check) fn lower_signatures_in(
        &mut self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<Vec<SignatureTypeCheck>, CompilerError> {
        let meter = Controlled(budget);
        let (plan, prepared_trait_tables) =
            with_diagnostic_batch(&meter, diagnostics, storage, |staged| {
                let plan = self.prepare_signature_plan(&meter, module_id, module, staged)?;
                let prepared_trait_tables = self.prepare_unsettle_trait_tables_with(&meter)?;
                Ok((plan, prepared_trait_tables))
            })?;
        self.commit_unsettle_trait_tables(prepared_trait_tables);
        Ok(self.commit_signature_plan(module_id, plan))
    }

    pub(in crate::check) fn validate_signature_types_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        let meter = Controlled(budget);
        with_diagnostic_batch(&meter, diagnostics, storage, |staged| {
            self.validate_signature_types_with(&meter, module_id, checks, staged)
        })
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "validation retires the checks, whose drop it prepays"
    )]
    pub(super) fn validate_signature_types_with(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        prepare_signature_checks_drop(&checks, meter)?;
        meter.poll()?;
        for check in &checks {
            meter.work(1)?;
            match check {
                SignatureTypeCheck::MapKey {
                    key,
                    bounds,
                    names,
                    span,
                } => self.report_unhashable(
                    meter,
                    HashableRequirement {
                        from: module_id,
                        ty: key,
                        bounds,
                        names,
                        span: *span,
                        position: HashablePosition::MapKey,
                    },
                    diagnostics,
                )?,
                SignatureTypeCheck::SetElement {
                    element,
                    bounds,
                    names,
                    span,
                } => self.report_unhashable(
                    meter,
                    HashableRequirement {
                        from: module_id,
                        ty: element,
                        bounds,
                        names,
                        span: *span,
                        position: HashablePosition::SetElement,
                    },
                    diagnostics,
                )?,
                SignatureTypeCheck::Bound {
                    arg,
                    wanted,
                    outer,
                    names,
                    owner,
                    span,
                } => self.report_missing_bound(
                    meter,
                    BoundRequirement {
                        scope: TypeBoundScope {
                            module_id,
                            bounds: outer,
                            generics: names,
                        },
                        arg,
                        wanted: *wanted,
                        owner,
                        span: *span,
                    },
                    diagnostics,
                )?,
            }
        }
        meter.poll()
    }

    fn prepare_signature_plan(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<SignaturePlan, CompilerError> {
        let mut checks = materialize::vector(meter)?;
        let mut check_capacity = 0;
        let mut drafts = SignatureDrafts {
            bare_variants: materialize::vector(meter)?,
            bare_capacity: 0,
            structs: materialize::vector(meter)?,
            structs_capacity: 0,
            enums: materialize::vector(meter)?,
            enums_capacity: 0,
            interfaces: materialize::vector(meter)?,
            interfaces_capacity: 0,
            conformances: materialize::vector(meter)?,
            conformances_capacity: 0,
            functions: materialize::vector(meter)?,
            functions_capacity: 0,
            consts: materialize::vector(meter)?,
            consts_capacity: 0,
        };
        let mut output = TypeLoweringOutput {
            diagnostics,
            checks: TypeCheckMode::Deferred {
                checks: &mut checks,
                capacity: &mut check_capacity,
            },
            arity_code: "type-arity",
        };
        for (index, item) in module.registered_items().iter().enumerate() {
            meter.work(1)?;
            match item {
                ast::Item::Struct(def) => {
                    self.draft_struct(meter, module_id, module, def, &mut output, &mut drafts)?;
                }
                ast::Item::Enum(def) => {
                    self.draft_enum(meter, module_id, module, def, &mut output, &mut drafts)?;
                }
                ast::Item::Fn(def) => {
                    self.draft_function(meter, module_id, module, def, &mut output, &mut drafts)?;
                }
                ast::Item::Const(def) => {
                    self.draft_const(meter, module_id, module, def, &mut output, &mut drafts)?;
                }
                ast::Item::Interface(def) => {
                    self.draft_interface(meter, module_id, module, def, &mut output, &mut drafts)?;
                }
                ast::Item::Conform(def) => {
                    let Some(id) = self.conformance_at(meter, module_id, index)? else {
                        continue;
                    };
                    let update =
                        self.conformance_header(meter, module_id, module, id, def, &mut output)?;
                    meter.grow(
                        &mut drafts.conformances,
                        &mut drafts.conformances_capacity,
                        1,
                    )?;
                    drafts.conformances.push(update);
                }
                ast::Item::Foreign(def) => {
                    self.check_foreign_uses(meter, module_id, &def.members, output.diagnostics)?;
                }
                ast::Item::Import(_) | ast::Item::Effect(_) | ast::Item::Test(_) => {}
            }
        }
        for update in &drafts.conformances {
            self.report_missing_implementations(meter, update, output.diagnostics)?;
        }
        let bare_variants = std::mem::take(&mut drafts.bare_variants);
        let (variants, variant_storage) = prepare_bare_variants(meter, bare_variants)?;
        self.prepare_replaced_signatures_drop(meter, module_id, &drafts)?;
        meter.poll()?;
        materialize::record(meter, || {
            Ok(SignaturePlan {
                structs: drafts.structs,
                enums: drafts.enums,
                interfaces: drafts.interfaces,
                conformances: drafts.conformances,
                functions: drafts.functions,
                consts: drafts.consts,
                variants,
                variant_storage,
                checks,
            })
        })
    }

    fn commit_signature_plan(
        &mut self,
        module_id: ModuleId,
        plan: SignaturePlan,
    ) -> Vec<SignatureTypeCheck> {
        let SignaturePlan {
            structs,
            enums,
            interfaces,
            conformances,
            functions,
            consts,
            mut variants,
            mut variant_storage,
            checks,
        } = plan;
        for (id, fields) in structs {
            self.structs[id.0 as usize].fields = fields;
        }
        for update in enums {
            let info = &mut self.enums[update.id.0 as usize];
            info.variants = update.variants;
            info.labels = update.labels;
        }
        for update in interfaces {
            let info = &mut self.interfaces[update.id.0 as usize];
            for (requirement, signature) in info.requirements.iter_mut().zip(update.requirements) {
                requirement.params = signature.params;
                requirement.return_type = signature.return_type;
                requirement.declared_effects = signature.declared_effects;
                requirement.effect_params = signature.effect_params;
            }
        }
        for update in conformances {
            let info = &mut self.conformances[update.id.0 as usize];
            info.head = update.head;
            info.interface = update.interface;
            info.args = update.args;
            info.witnesses = update.witnesses;
            info.implementations = update.implementations;
        }
        for update in functions {
            let info = &mut self.fns[update.id.0 as usize];
            info.witnesses = update.witnesses;
            info.params = update.params;
            info.return_type = update.return_type;
            info.declared_effects = update.declared_effects;
            info.effect_params = update.effect_params;
        }
        for (id, annotation) in consts {
            self.consts[id.0 as usize].annotation = annotation;
        }
        let info = &mut self.modules[module_id.0 as usize];
        std::mem::swap(&mut info.variants, &mut variants);
        std::mem::swap(&mut info.storage.variants, &mut variant_storage);
        checks
    }

    fn draft_struct(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        def: &ast::StructDef,
        output: &mut TypeLoweringOutput<'_>,
        drafts: &mut SignatureDrafts,
    ) -> Result<(), CompilerError> {
        let id = declared_under(meter, &def.name, |key| {
            match self.modules[module_id.0 as usize].types.get(key) {
                Some(TypeDef::Struct(id)) => Some(*id),
                _ => None,
            }
        })?;
        let Some(id) = id else {
            return Ok(());
        };
        if self.structs[id.0 as usize].span != def.span {
            return Ok(());
        }
        let info = &self.structs[id.0 as usize];
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &info.generic_names,
            bounds: &info.bounds,
        };
        self.reject_interface_bounds(meter, scope, &def.generics, output)?;
        let mut fields = materialize::vector(meter)?;
        let mut capacity = 0;
        for field in &def.fields {
            meter.work(1)?;
            if fields.iter().any(|(name, _)| name == &field.name.text) {
                report_error(
                    meter,
                    output.diagnostics,
                    "duplicate-field",
                    field.name.span,
                    format_args!("field `{}` appears twice", field.name.text),
                )?;
                continue;
            }
            let ty = self.lower_signature_type(meter, scope, field.ty, output)?;
            let value = materialize::record(meter, || {
                Ok((materialize::text(meter, &field.name.text)?, ty))
            })?;
            meter.grow(&mut fields, &mut capacity, 1)?;
            fields.push(value);
        }
        let update = materialize::record(meter, || Ok((id, fields)))?;
        meter.grow(&mut drafts.structs, &mut drafts.structs_capacity, 1)?;
        drafts.structs.push(update);
        Ok(())
    }

    fn draft_enum(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        def: &ast::EnumDef,
        output: &mut TypeLoweringOutput<'_>,
        drafts: &mut SignatureDrafts,
    ) -> Result<(), CompilerError> {
        let id = declared_under(meter, &def.name, |key| {
            match self.modules[module_id.0 as usize].types.get(key) {
                Some(TypeDef::Enum(id)) => Some(*id),
                _ => None,
            }
        })?;
        let Some(id) = id else {
            return Ok(());
        };
        if self.enums[id.0 as usize].span != def.span {
            return Ok(());
        }
        let info = &self.enums[id.0 as usize];
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &info.generic_names,
            bounds: &info.bounds,
        };
        self.reject_interface_bounds(meter, scope, &def.generics, output)?;
        let mut variants = materialize::vector(meter)?;
        let mut capacity = 0;
        let mut labels: Vec<Vec<String>> = materialize::vector(meter)?;
        let mut labels_capacity = 0;
        let labeled = def
            .variants
            .iter()
            .any(|variant| !variant.labels.is_empty());
        for variant in &def.variants {
            meter.work(1)?;
            if variants
                .iter()
                .any(|(name, _): &(String, Vec<Ty>)| name == &variant.name.text)
            {
                report_error(
                    meter,
                    output.diagnostics,
                    "duplicate-variant",
                    variant.name.span,
                    format_args!("variant `{}` appears twice", variant.name.text),
                )?;
                continue;
            }
            meter.work(meter.add(variant.name.text.len(), 1)?)?;
            if self.is_prelude_builtin(&variant.name.text) {
                let name = &variant.name.text;
                report_error(
                    meter,
                    output.diagnostics,
                    "reserved-variant-name",
                    variant.name.span,
                    format_args!(
                        "variant `{}.{name}` would take `{name}(...)` from the built-in `{name}`",
                        def.name.text
                    ),
                )?;
            }
            let mut payload = materialize::vector(meter)?;
            let mut payload_capacity = 0;
            for ty in &variant.payload {
                let ty = self.lower_signature_type(meter, scope, *ty, output)?;
                meter.grow(&mut payload, &mut payload_capacity, 1)?;
                payload.push(ty);
            }
            if labeled {
                let mut names = variant_labels(meter, variant, output.diagnostics)?;
                if names.len() != payload.len() {
                    names.clear();
                }
                meter.grow(&mut labels, &mut labels_capacity, 1)?;
                labels.push(names);
            }
            let index = meter.index(variants.len())?;
            let value = materialize::record(meter, || {
                Ok((materialize::text(meter, &variant.name.text)?, payload))
            })?;
            meter.grow(&mut variants, &mut capacity, 1)?;
            variants.push(value);
            let bare = materialize::record(meter, || {
                Ok(BareVariantEntry {
                    name: materialize::text(meter, &variant.name.text)?,
                    id,
                    index,
                })
            })?;
            meter.grow(&mut drafts.bare_variants, &mut drafts.bare_capacity, 1)?;
            drafts.bare_variants.push(bare);
        }
        let update = materialize::record(meter, || {
            Ok(EnumSignatureUpdate {
                id,
                variants,
                labels,
            })
        })?;
        meter.grow(&mut drafts.enums, &mut drafts.enums_capacity, 1)?;
        drafts.enums.push(update);
        Ok(())
    }

    fn draft_function(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        def: &ast::FnDef,
        output: &mut TypeLoweringOutput<'_>,
        drafts: &mut SignatureDrafts,
    ) -> Result<(), CompilerError> {
        let id = declared_under(meter, &def.name, |key| {
            match self.modules[module_id.0 as usize].values.get(key) {
                Some(ValueDef::Fns(set)) => set
                    .iter()
                    .copied()
                    .find(|id| self.fns[id.0 as usize].body == def.body),
                _ => None,
            }
        })?;
        // `std.json`'s conformance functions are not module values.
        let id = match id {
            None if def.conformance.is_some() && self.json_module == Some(module_id) => {
                meter.work(1)?;
                self.fn_sites.get(&(module_id, def.site)).copied()
            }
            id => id,
        };
        let Some(id) = id else {
            return Ok(());
        };
        let info = &self.fns[id.0 as usize];
        let scope = TypeLoweringScope {
            module_id,
            module,
            generics: &info.generic_names,
            bounds: &info.bounds,
        };
        let leading = info.generics - meter.index(def.generics.len())?;
        let own = self.interface_bounds(
            meter,
            scope,
            leading,
            &def.generics,
            InterfaceBounds::Allowed,
            output,
        )?;
        let mut declared_in = None;
        if let Some(conformance) = info.conformance {
            for (position, update) in drafts.conformances.iter().enumerate() {
                meter.work(1)?;
                if update.id == conformance {
                    declared_in = Some(position);
                    break;
                }
            }
        }
        let witnesses = match declared_in {
            Some(position) => {
                self.match_implementation(
                    meter,
                    &mut drafts.conformances[position],
                    id,
                    def,
                    output.diagnostics,
                )?;
                Self::leading_witnesses(meter, &drafts.conformances[position].witnesses, own)?
            }
            None => own,
        };
        let params = self.function_params(meter, scope, def, output)?;
        let return_type = self.lower_return_type(meter, scope, def.return_type, output)?;
        let declared_effects =
            self.resolve_uses_with(meter, module_id, def.uses.as_ref(), output.diagnostics)?;
        let effect_params = forwarded_effect_params(meter, &params)?;
        let update = materialize::record(meter, || {
            Ok(FunctionSignatureUpdate {
                id,
                witnesses,
                params,
                return_type,
                declared_effects,
                effect_params,
            })
        })?;
        meter.grow(&mut drafts.functions, &mut drafts.functions_capacity, 1)?;
        drafts.functions.push(update);
        Ok(())
    }

    fn draft_const(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        def: &ast::ConstDef,
        output: &mut TypeLoweringOutput<'_>,
        drafts: &mut SignatureDrafts,
    ) -> Result<(), CompilerError> {
        let id = declared_under(meter, &def.name, |key| {
            match self.modules[module_id.0 as usize].values.get(key) {
                Some(ValueDef::Const(id)) => Some(*id),
                _ => None,
            }
        })?;
        let Some(id) = id else {
            return Ok(());
        };
        if self.consts[id.0 as usize].value != def.value {
            return Ok(());
        }
        let annotation = match def.ty {
            Some(ty) => Some(self.lower_signature_type(
                meter,
                TypeLoweringScope {
                    module_id,
                    module,
                    generics: &[],
                    bounds: &[],
                },
                ty,
                output,
            )?),
            None => None,
        };
        let update = materialize::record(meter, || Ok((id, annotation)))?;
        meter.grow(&mut drafts.consts, &mut drafts.consts_capacity, 1)?;
        drafts.consts.push(update);
        Ok(())
    }

    fn draft_interface(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        module: &ast::Module,
        def: &ast::InterfaceDef,
        output: &mut TypeLoweringOutput<'_>,
        drafts: &mut SignatureDrafts,
    ) -> Result<(), CompilerError> {
        let id = declared_under(meter, &def.name, |key| {
            self.modules[module_id.0 as usize]
                .interfaces
                .get(key)
                .copied()
        })?;
        let Some(id) = id else {
            return Ok(());
        };
        let info = self.interface_info(id);
        if info.module != module_id || info.span != def.span {
            return Ok(());
        }
        let update = self.interface_signatures(meter, module_id, module, id, def, output)?;
        meter.grow(&mut drafts.interfaces, &mut drafts.interfaces_capacity, 1)?;
        drafts.interfaces.push(update);
        Ok(())
    }

    fn conformance_at(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        index: usize,
    ) -> Result<Option<ConformanceId>, CompilerError> {
        let item = meter.index(index)?;
        for (position, info) in self.conformances.iter().enumerate() {
            meter.work(1)?;
            if info.module == module_id && info.item == item {
                return Ok(Some(ConformanceId(meter.index(position)?)));
            }
        }
        Ok(None)
    }

    fn prepare_replaced_signatures_drop(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        drafts: &SignatureDrafts,
    ) -> Result<(), CompilerError> {
        for (id, _) in &drafts.structs {
            prepare_field_vector_drop(&self.structs[id.0 as usize].fields, meter)?;
        }
        for update in &drafts.enums {
            let info = &self.enums[update.id.0 as usize];
            prepare_variant_vector_drop(&info.variants, meter)?;
            for labels in &info.labels {
                prepare_texts_drop(labels, meter)?;
            }
        }
        for update in &drafts.functions {
            let info = &self.fns[update.id.0 as usize];
            meter.work(1)?;
            for witness in &info.witnesses {
                witness.prepare_drop(meter)?;
            }
            prepare_param_vector_drop(&info.params, meter)?;
            prepare_ty_drop(&info.return_type, meter)?;
            info.declared_effects.prepare_drop(meter)?;
            meter.work(1)?;
            meter.work(info.effect_params.len())?;
        }
        for update in &drafts.interfaces {
            for requirement in &self.interface_info(update.id).requirements {
                prepare_param_vector_drop(&requirement.params, meter)?;
                prepare_ty_drop(&requirement.return_type, meter)?;
                requirement.declared_effects.prepare_drop(meter)?;
                meter.work(1)?;
                meter.work(requirement.effect_params.len())?;
            }
        }
        for update in &drafts.conformances {
            let info = self.conformance_info(update.id);
            meter.work(1)?;
            for witness in &info.witnesses {
                witness.prepare_drop(meter)?;
            }
            prepare_ty_vector_drop(&info.args, meter)?;
            meter.work(1)?;
            meter.work(info.implementations.len())?;
        }
        for (id, _) in &drafts.consts {
            if let Some(old) = &self.consts[id.0 as usize].annotation {
                prepare_ty_drop(old, meter)?;
            }
        }
        let module_info = &self.modules[module_id.0 as usize];
        MapStorage::prepare_drop(meter, &module_info.variants)?;
        Ok(())
    }

    fn function_params(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        def: &ast::FnDef,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Vec<ParamSig>, CompilerError> {
        let nonescaping = crate::check::escape::nonescaping_params_in(meter.0, scope.module, def)?;
        let mut params = materialize::vector(meter)?;
        let mut param_capacity = 0;
        for (index, param) in def.params.iter().enumerate() {
            meter.work(1)?;
            let ty = self.lower_parameter_type(meter, scope, param.ty, param.inout, output)?;
            let pattern = scope.module.pat(param.pat);
            if param.transfer && !matches!(ty, Ty::Fn(..)) {
                report_error(
                    meter,
                    output.diagnostics,
                    "transfer-needs-fn",
                    pattern.span,
                    format_args!("`transfer` is a contract for a function parameter"),
                )?;
            }
            if param.transfer && param.default.is_some() {
                report_error(
                    meter,
                    output.diagnostics,
                    "transfer-default",
                    pattern.span,
                    format_args!(
                        "a `transfer fn` parameter needs an explicit argument to prove its captures"
                    ),
                )?;
            }
            let label = param_label(meter, pattern)?;
            let value = materialize::record(meter, || {
                Ok(ParamSig {
                    label,
                    pattern: param.pat,
                    inout: param.inout,
                    read: param.read,
                    transfer: param.transfer,
                    ty,
                    default: param.default,
                    span: pattern.span,
                    nonescaping: nonescaping.as_ref()[index],
                })
            })?;
            meter.grow(&mut params, &mut param_capacity, 1)?;
            params.push(value);
        }
        nonescaping.retire_in(meter.0)?;
        Ok(params)
    }
}

pub(super) fn param_label(
    meter: &Controlled<'_>,
    pattern: &ast::Pat,
) -> Result<Option<String>, CompilerError> {
    match &pattern.kind {
        ast::PatKind::Path {
            segments,
            args: None,
        } if segments.len() == 1 => Ok(Some(materialize::text(meter, &segments[0].text)?)),
        _ => Ok(None),
    }
}

pub(super) fn forwarded_effect_params(
    meter: &Controlled<'_>,
    params: &[ParamSig],
) -> Result<Vec<u32>, CompilerError> {
    let mut effect_params = materialize::vector(meter)?;
    let mut effect_capacity = 0;
    for (index, param) in params.iter().enumerate() {
        if !matches!(param.ty, Ty::Fn(_, _, Row::Forwarded)) {
            continue;
        }
        let value = materialize::record(meter, || meter.index(index))?;
        meter.grow(&mut effect_params, &mut effect_capacity, 1)?;
        effect_params.push(value);
    }
    Ok(effect_params)
}

fn prepare_signature_checks_drop<M: Materializer>(
    checks: &[SignatureTypeCheck],
    meter: &M,
) -> Result<(), M::Error> {
    meter.work(1)?;
    for check in checks {
        meter.work(1)?;
        match check {
            SignatureTypeCheck::MapKey {
                key, bounds, names, ..
            } => {
                prepare_ty_drop(key, meter)?;
                prepare_bounds_drop(bounds, meter)?;
                prepare_texts_drop(names, meter)?;
            }
            SignatureTypeCheck::SetElement {
                element,
                bounds,
                names,
                ..
            } => {
                prepare_ty_drop(element, meter)?;
                prepare_bounds_drop(bounds, meter)?;
                prepare_texts_drop(names, meter)?;
            }
            SignatureTypeCheck::Bound {
                arg, outer, names, ..
            } => {
                prepare_ty_drop(arg, meter)?;
                prepare_bounds_drop(outer, meter)?;
                prepare_texts_drop(names, meter)?;
                meter.work(1)?;
            }
        }
    }
    Ok(())
}

fn prepare_bare_variants<M: Producer>(
    meter: &M,
    mut entries: Vec<BareVariantEntry>,
) -> Result<PreparedBareVariants, M::Error> {
    let mut key_bytes = 0;
    for entry in &entries {
        key_bytes = meter.add(key_bytes, entry.name.len())?;
    }
    meter.sort(entries.len(), key_bytes)?;
    entries.sort_unstable_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.id.0.cmp(&right.id.0))
            .then_with(|| left.index.cmp(&right.index))
    });
    let mut by_name = materialize::dictionary(meter)?;
    let mut storage = MapStorage::default();
    let mut start = 0;
    while start < entries.len() {
        let mut end = start + 1;
        while end < entries.len() && entries[end].name == entries[start].name {
            end += 1;
        }
        let mut values = materialize::vector(meter)?;
        meter.grow(&mut values, &mut 0, end - start)?;
        for entry in &entries[start..end] {
            values.push(materialize::record(meter, || Ok((entry.id, entry.index)))?);
        }
        storage.insert(meter, &mut by_name, &entries[start].name, || Ok(values))?;
        start = end;
    }
    meter.work(1)?;
    for _ in &entries {
        meter.work(2)?;
    }
    meter.poll()?;
    drop(entries);
    Ok((by_name, storage))
}

fn declared_under<T>(
    meter: &Controlled<'_>,
    name: &ast::Name,
    lookup: impl FnOnce(&str) -> T,
) -> Result<T, CompilerError> {
    let key = declarations::key_of_with(meter, name)?;
    let found = lookup(&key);
    meter.work(1)?;
    drop(key);
    Ok(found)
}

fn variant_labels(
    meter: &Controlled<'_>,
    variant: &ast::Variant,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<Vec<String>, CompilerError> {
    let mut names: Vec<String> = materialize::vector(meter)?;
    let mut names_capacity = 0;
    for label in &variant.labels {
        meter.work(1)?;
        if names.iter().any(|name| name == &label.text) {
            report_error(
                meter,
                diagnostics,
                "duplicate-field",
                label.span,
                format_args!("field `{}` appears twice", label.text),
            )?;
            continue;
        }
        let name = materialize::text(meter, &label.text)?;
        meter.grow(&mut names, &mut names_capacity, 1)?;
        names.push(name);
    }
    Ok(names)
}
