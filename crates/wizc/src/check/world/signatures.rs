use std::collections::HashMap;

use crate::ast;
use crate::check::effects::EffectSet;
use crate::check::infer::TableStorage;
use crate::check::transaction::retire::TransferredVec;
use crate::check::types::materialize::{Controlled, Materializer, Producer};
use crate::check::types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;
use crate::diagnostics::Diagnostic;

use super::conformances::{ConformanceUpdate, InterfaceUpdate};
use super::policy::with_diagnostic_batch;
use super::storage::MapStorage;
use super::type_lowering::{
    BoundRequirement, HashablePosition, HashableRequirement, TypeBoundScope,
    TypeLoweringDiagnostics, TypeLoweringScope,
};
use super::{
    BoundWitness, ConformanceId, ParamSig, Row, SignatureTypeCheck, TypeDef, ValueDef, World,
    bootstrap, declarations, prepare_bounds_drop, prepare_field_vector_drop,
    prepare_param_vector_drop, prepare_texts_drop, prepare_ty_drop, prepare_ty_vector_drop,
    prepare_variant_vector_drop,
};

type EnumSignatureUpdate = (EnumId, Vec<(String, Vec<Ty>)>, Vec<Vec<String>>);
type BareVariantEntry = (String, EnumId, u32);
type BareVariantMap = HashMap<String, Vec<(EnumId, u32)>>;
type PreparedBareVariants = (BareVariantMap, MapStorage);

struct FunctionSignatureUpdate {
    id: FnId,
    witnesses: Vec<BoundWitness>,
    params: Vec<ParamSig>,
    ret: Ty,
    declared_effects: EffectSet,
    effect_params: Vec<u32>,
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
    pub(crate) fn lower_signatures(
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

    pub(crate) fn validate_signature_types_in(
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

    pub(super) fn validate_signature_types_with<M: Producer, D: TypeLoweringDiagnostics<M>>(
        &self,
        meter: &M,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut D,
    ) -> Result<(), M::Error> {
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
                } => diagnostics.require_hashable(
                    meter,
                    self,
                    HashableRequirement {
                        from: module_id,
                        ty: key,
                        bounds,
                        names,
                        span: *span,
                        position: HashablePosition::MapKey,
                    },
                )?,
                SignatureTypeCheck::SetElement {
                    element,
                    bounds,
                    names,
                    span,
                } => diagnostics.require_hashable(
                    meter,
                    self,
                    HashableRequirement {
                        from: module_id,
                        ty: element,
                        bounds,
                        names,
                        span: *span,
                        position: HashablePosition::SetElement,
                    },
                )?,
                SignatureTypeCheck::Bound {
                    arg,
                    wanted,
                    outer,
                    owner,
                    span,
                } => diagnostics.require_bound(
                    meter,
                    self,
                    BoundRequirement {
                        scope: TypeBoundScope {
                            module_id,
                            bounds: outer,
                        },
                        arg,
                        wanted: *wanted,
                        owner,
                        span: *span,
                    },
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
        let mut checks = bootstrap::materialize::vector(meter)?;
        let mut check_capacity = 0;
        let mut bare_variants = bootstrap::materialize::vector(meter)?;
        let mut bare_capacity = 0;
        let mut structs = bootstrap::materialize::vector(meter)?;
        let mut structs_capacity = 0;
        let mut enums = bootstrap::materialize::vector(meter)?;
        let mut enums_capacity = 0;
        let mut interfaces = bootstrap::materialize::vector(meter)?;
        let mut interfaces_capacity = 0;
        let mut conformances: Vec<ConformanceUpdate> = bootstrap::materialize::vector(meter)?;
        let mut conformances_capacity = 0;
        let mut functions = bootstrap::materialize::vector(meter)?;
        let mut functions_capacity = 0;
        let mut consts = bootstrap::materialize::vector(meter)?;
        let mut consts_capacity = 0;
        for (index, item) in module.written_items().iter().enumerate() {
            meter.work(1)?;
            match item {
                ast::Item::Struct(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].types.get(&key) {
                        Some(TypeDef::Struct(id)) => Some(*id),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    if self.structs[id.0 as usize].span != def.span {
                        continue;
                    }
                    let info = &self.structs[id.0 as usize];
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &info.generic_names,
                        bounds: &info.bounds,
                    };
                    let refused = self.interface_bounds(
                        meter,
                        scope,
                        0,
                        &def.generics,
                        false,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.work(1)?;
                    drop(refused);
                    let mut fields = bootstrap::materialize::vector(meter)?;
                    let mut capacity = 0;
                    for field in &def.fields {
                        meter.work(1)?;
                        if fields.iter().any(|(name, _)| name == &field.name.text) {
                            diagnostics.error(
                                meter,
                                "duplicate-field",
                                field.name.span,
                                format_args!("field `{}` appears twice", field.name.text),
                            )?;
                            continue;
                        }
                        let ty = self.lower_signature_type(
                            meter,
                            scope,
                            field.ty,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?;
                        let value = bootstrap::materialize::record(meter, || {
                            Ok((bootstrap::materialize::text(meter, &field.name.text)?, ty))
                        })?;
                        meter.grow(&mut fields, &mut capacity, 1)?;
                        fields.push(value);
                    }
                    let update = bootstrap::materialize::record(meter, || Ok((id, fields)))?;
                    meter.grow(&mut structs, &mut structs_capacity, 1)?;
                    structs.push(update);
                }
                ast::Item::Enum(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].types.get(&key) {
                        Some(TypeDef::Enum(id)) => Some(*id),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    if self.enums[id.0 as usize].span != def.span {
                        continue;
                    }
                    let info = &self.enums[id.0 as usize];
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &info.generic_names,
                        bounds: &info.bounds,
                    };
                    let refused = self.interface_bounds(
                        meter,
                        scope,
                        0,
                        &def.generics,
                        false,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.work(1)?;
                    drop(refused);
                    let mut variants = bootstrap::materialize::vector(meter)?;
                    let mut capacity = 0;
                    let mut labels: Vec<Vec<String>> = bootstrap::materialize::vector(meter)?;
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
                            diagnostics.error(
                                meter,
                                "duplicate-variant",
                                variant.name.span,
                                format_args!("variant `{}` appears twice", variant.name.text),
                            )?;
                            continue;
                        }
                        let mut payload = bootstrap::materialize::vector(meter)?;
                        let mut payload_capacity = 0;
                        for ty in &variant.payload {
                            let ty = self.lower_signature_type(
                                meter,
                                scope,
                                *ty,
                                diagnostics,
                                &mut checks,
                                &mut check_capacity,
                            )?;
                            meter.grow(&mut payload, &mut payload_capacity, 1)?;
                            payload.push(ty);
                        }
                        if labeled {
                            let mut names: Vec<String> = bootstrap::materialize::vector(meter)?;
                            let mut names_capacity = 0;
                            for label in &variant.labels {
                                meter.work(1)?;
                                if names.iter().any(|name| name == &label.text) {
                                    diagnostics.error(
                                        meter,
                                        "duplicate-field",
                                        label.span,
                                        format_args!("field `{}` appears twice", label.text),
                                    )?;
                                    continue;
                                }
                                let name = bootstrap::materialize::text(meter, &label.text)?;
                                meter.grow(&mut names, &mut names_capacity, 1)?;
                                names.push(name);
                            }
                            if names.len() != payload.len() {
                                names.clear();
                            }
                            meter.grow(&mut labels, &mut labels_capacity, 1)?;
                            labels.push(names);
                        }
                        let index = meter.index(variants.len())?;
                        let value = bootstrap::materialize::record(meter, || {
                            Ok((
                                bootstrap::materialize::text(meter, &variant.name.text)?,
                                payload,
                            ))
                        })?;
                        meter.grow(&mut variants, &mut capacity, 1)?;
                        variants.push(value);
                        let bare = bootstrap::materialize::record(meter, || {
                            Ok((
                                bootstrap::materialize::text(meter, &variant.name.text)?,
                                id,
                                index,
                            ))
                        })?;
                        meter.grow(&mut bare_variants, &mut bare_capacity, 1)?;
                        bare_variants.push(bare);
                    }
                    let update =
                        bootstrap::materialize::record(meter, || Ok((id, variants, labels)))?;
                    meter.grow(&mut enums, &mut enums_capacity, 1)?;
                    enums.push(update);
                }
                ast::Item::Fn(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].values.get(&key) {
                        Some(ValueDef::Fns(set)) => set
                            .iter()
                            .copied()
                            .find(|id| self.fns[id.0 as usize].body == def.body),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    // `std.json`'s conformance functions are not module values.
                    let id = match id {
                        None if def.conformance.is_some()
                            && self.json_module == Some(module_id) =>
                        {
                            meter.work(1)?;
                            self.fn_sites.get(&(module_id, def.site)).copied()
                        }
                        id => id,
                    };
                    let Some(id) = id else { continue };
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
                        true,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    let mut declared_in = None;
                    if let Some(conformance) = info.conformance {
                        for (position, update) in conformances.iter().enumerate() {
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
                                &mut conformances[position],
                                id,
                                def,
                                diagnostics,
                            )?;
                            self.leading_witnesses(meter, &conformances[position].witnesses, own)?
                        }
                        None => own,
                    };
                    let nonescaping =
                        crate::check::escape::nonescaping_params_in(meter.0, module, def)?;
                    let mut params = bootstrap::materialize::vector(meter)?;
                    let mut param_capacity = 0;
                    for (index, param) in def.params.iter().enumerate() {
                        meter.work(1)?;
                        let ty = self.lower_parameter_type(
                            meter,
                            scope,
                            param.ty,
                            param.inout,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?;
                        let pattern = module.pat(param.pattern);
                        let label = match &pattern.kind {
                            ast::PatKind::Path {
                                segments,
                                args: None,
                            } if segments.len() == 1 => {
                                Some(bootstrap::materialize::text(meter, &segments[0].text)?)
                            }
                            _ => None,
                        };
                        let value = bootstrap::materialize::record(meter, || {
                            Ok(ParamSig {
                                label,
                                pattern: param.pattern,
                                inout: param.inout,
                                read: param.read,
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
                    let ret = match def.ret {
                        Some(ty) => self.lower_signature_type(
                            meter,
                            scope,
                            ty,
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?,
                        None => bootstrap::materialize::tuple(
                            meter,
                            bootstrap::materialize::vector(meter)?,
                        )?,
                    };
                    let declared_effects =
                        self.resolve_uses_with(meter, module_id, def.uses.as_ref(), diagnostics)?;
                    let mut effect_params = bootstrap::materialize::vector(meter)?;
                    let mut effect_capacity = 0;
                    for (index, param) in params.iter().enumerate() {
                        if !matches!(param.ty, Ty::Fn(_, _, Row::Forwarded)) {
                            continue;
                        }
                        let value = bootstrap::materialize::record(meter, || meter.index(index))?;
                        meter.grow(&mut effect_params, &mut effect_capacity, 1)?;
                        effect_params.push(value);
                    }
                    let update = bootstrap::materialize::record(meter, || {
                        Ok(FunctionSignatureUpdate {
                            id,
                            witnesses,
                            params,
                            ret,
                            declared_effects,
                            effect_params,
                        })
                    })?;
                    meter.grow(&mut functions, &mut functions_capacity, 1)?;
                    functions.push(update);
                }
                ast::Item::Const(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = match self.modules[module_id.0 as usize].values.get(&key) {
                        Some(ValueDef::Const(id)) => Some(*id),
                        _ => None,
                    };
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    if self.consts[id.0 as usize].value != def.value {
                        continue;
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
                            diagnostics,
                            &mut checks,
                            &mut check_capacity,
                        )?),
                        None => None,
                    };
                    let update = bootstrap::materialize::record(meter, || Ok((id, annotation)))?;
                    meter.grow(&mut consts, &mut consts_capacity, 1)?;
                    consts.push(update);
                }
                ast::Item::Interface(def) => {
                    let key = declarations::key_of_with(meter, &def.name)?;
                    let id = self.modules[module_id.0 as usize]
                        .interfaces
                        .get(&key)
                        .copied();
                    meter.work(1)?;
                    drop(key);
                    let Some(id) = id else {
                        continue;
                    };
                    let info = self.interface_info(id);
                    if info.module != module_id || info.span != def.span {
                        continue;
                    }
                    let update = self.interface_signatures(
                        meter,
                        module_id,
                        module,
                        id,
                        def,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.grow(&mut interfaces, &mut interfaces_capacity, 1)?;
                    interfaces.push(update);
                }
                ast::Item::Conform(def) => {
                    let item = meter.index(index)?;
                    let mut found = None;
                    for (position, info) in self.conformances.iter().enumerate() {
                        meter.work(1)?;
                        if info.module == module_id && info.item == item {
                            found = Some(ConformanceId(meter.index(position)?));
                            break;
                        }
                    }
                    let Some(id) = found else {
                        continue;
                    };
                    let update = self.conformance_header(
                        meter,
                        module_id,
                        module,
                        id,
                        def,
                        diagnostics,
                        &mut checks,
                        &mut check_capacity,
                    )?;
                    meter.grow(&mut conformances, &mut conformances_capacity, 1)?;
                    conformances.push(update);
                }
                ast::Item::Import(_) | ast::Item::Effect(_) | ast::Item::Test(_) => {}
            }
        }
        for update in &conformances {
            self.report_missing_implementations(meter, update, diagnostics)?;
        }
        let (variants, variant_storage) = prepare_bare_variants(meter, bare_variants)?;
        for (id, _) in &structs {
            prepare_field_vector_drop(&self.structs[id.0 as usize].fields, meter)?;
        }
        for (id, _, _) in &enums {
            let info = &self.enums[id.0 as usize];
            prepare_variant_vector_drop(&info.variants, meter)?;
            for labels in &info.labels {
                prepare_texts_drop(labels, meter)?;
            }
        }
        for update in &functions {
            let info = &self.fns[update.id.0 as usize];
            meter.work(1)?;
            for witness in &info.witnesses {
                witness.prepare_drop(meter)?;
            }
            prepare_param_vector_drop(&info.params, meter)?;
            prepare_ty_drop(&info.ret, meter)?;
            info.declared_effects.prepare_drop(meter)?;
            meter.work(1)?;
            meter.work(info.effect_params.len())?;
        }
        for update in &interfaces {
            for requirement in &self.interface_info(update.id).requirements {
                prepare_param_vector_drop(&requirement.params, meter)?;
                prepare_ty_drop(&requirement.ret, meter)?;
                requirement.declared_effects.prepare_drop(meter)?;
                meter.work(1)?;
                meter.work(requirement.effect_params.len())?;
            }
        }
        for update in &conformances {
            let info = self.conformance_info(update.id);
            meter.work(1)?;
            for witness in &info.witnesses {
                witness.prepare_drop(meter)?;
            }
            prepare_ty_vector_drop(&info.args, meter)?;
            meter.work(1)?;
            meter.work(info.implementations.len())?;
        }
        for (id, _) in &consts {
            if let Some(old) = &self.consts[id.0 as usize].annotation {
                prepare_ty_drop(old, meter)?;
            }
        }
        let module_info = &self.modules[module_id.0 as usize];
        module_info
            .storage
            .variants
            .prepare_drop(meter, &module_info.variants)?;
        meter.poll()?;
        bootstrap::materialize::record(meter, || {
            Ok(SignaturePlan {
                structs,
                enums,
                interfaces,
                conformances,
                functions,
                consts,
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
        for (id, variants, labels) in enums {
            let info = &mut self.enums[id.0 as usize];
            info.variants = variants;
            info.labels = labels;
        }
        for update in interfaces {
            let info = &mut self.interfaces[update.id.0 as usize];
            for (requirement, signature) in info.requirements.iter_mut().zip(update.requirements) {
                requirement.params = signature.params;
                requirement.ret = signature.ret;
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
            info.ret = update.ret;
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
                arg, outer, owner, ..
            } => {
                prepare_ty_drop(arg, meter)?;
                prepare_bounds_drop(outer, meter)?;
                let _ = owner;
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
    for (name, _, _) in &entries {
        key_bytes = meter.add(key_bytes, name.len())?;
    }
    meter.sort(entries.len(), key_bytes)?;
    entries.sort_unstable_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.0.cmp(&right.1.0))
            .then_with(|| left.2.cmp(&right.2))
    });
    let mut output = bootstrap::materialize::dictionary(meter)?;
    let mut storage = MapStorage::default();
    let mut start = 0;
    while start < entries.len() {
        let mut end = start + 1;
        while end < entries.len() && entries[end].0 == entries[start].0 {
            end += 1;
        }
        let mut values = bootstrap::materialize::vector(meter)?;
        meter.grow(&mut values, &mut 0, end - start)?;
        for (_, id, index) in &entries[start..end] {
            values.push(bootstrap::materialize::record(meter, || Ok((*id, *index)))?);
        }
        storage.insert(meter, &mut output, &entries[start].0, || Ok(values))?;
        start = end;
    }
    meter.work(1)?;
    for _ in &entries {
        meter.work(2)?;
    }
    meter.poll()?;
    drop(entries);
    Ok((output, storage))
}
