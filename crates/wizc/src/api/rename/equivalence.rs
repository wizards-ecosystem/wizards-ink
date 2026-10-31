use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::Path;

use super::edits::apply_edits;
use super::retirement::{charge_collection_retirement_walk, push_slot};
use super::{
    Bucket, FileRename, IDENTITY_KEY_BYTES, Identity, MODULE_KEY_BYTES, RenameError, failure,
    failure_owned, same_path,
};
use crate::api::Session;
#[cfg(test)]
use crate::api::copy_temporary_text;
use crate::ast::{ExprId, PatId};
use crate::check::PatRes;
use crate::check::types::Ty;
#[cfg(test)]
use crate::compiler_control::materialize::reserve_vec;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, copy_owned_text,
    finish_owned, format_owned_text, next_len, reserve_map, retire_collection, retire_owned_text,
    retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::db::AnalysisRole;
use crate::diagnostics::{Severity, TextEdit};
use crate::project;

impl Session {
    #[cfg(test)]
    pub(super) fn collect_virtual_modules(
        &self,
        request: &CompilerRequest,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
        mut analyze: impl FnMut(
            &project::ModuleData,
            &str,
            &str,
            String,
        ) -> Result<project::ModuleData, CompilerError>,
    ) -> Result<Vec<project::ModuleData>, RenameError> {
        project::admit_module_data_collection_owner(request)?;
        let meter = request.control();
        let mut modules = Vec::new();
        let mut modules_capacity = 0;
        let collected = (|| -> Result<(), RenameError> {
            reserve_vec(
                meter,
                &mut modules,
                &mut modules_capacity,
                self.modules.len(),
            )?;
            for (index, module) in self.modules.iter().enumerate() {
                meter.work(1)?;
                meter.lookup(MODULE_KEY_BYTES)?;
                let source = match edits.get(&index) {
                    Some(edits) => {
                        apply_edits(meter, &module.source, &edits.values)?.ok_or_else(|| {
                            failure(meter, "overlapping-renames", "the workspace edits overlap")
                        })?
                    }
                    None => copy_temporary_text(meter, &module.source)?,
                };
                meter.lookup(IDENTITY_KEY_BYTES)?;
                let name = copy_owned_text(
                    meter,
                    changes
                        .get(&Identity::Module(index))
                        .map_or(module.name.as_str(), String::as_str),
                )?;
                let mut path = module.path.as_str();
                for rename in renames {
                    meter.work(1)?;
                    if same_path(request, &rename.old_file, &module.path)? {
                        path = &rename.new_file;
                        break;
                    }
                }
                project::admit_module_data_owner(request)?;
                let analyzed = analyze(module, &name, path, source);
                let analyzed = finish_owned(meter, name, analyzed, |meter, name| {
                    retire_text(meter, name)
                })?;
                crate::compiler_control::materialize::push_prepared(
                    meter,
                    &mut modules,
                    &mut modules_capacity,
                    analyzed,
                )?;
            }
            Ok(())
        })();
        if let Err(error) = collected {
            return finish_owned(meter, modules, Err(error), |_, modules| {
                project::charge_module_data_collection_retirement_walk(request, modules)
            });
        }
        Ok(modules)
    }

    pub(super) fn validate_virtual(
        &self,
        request: &CompilerRequest,
        role: &AnalysisRole,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
    ) -> Result<(), RenameError> {
        let meter = request.control();
        meter.nodes(1)?;
        {
            let mut inputs = Vec::new();
            let mut capacity = 0;
            let collected = (|| -> Result<(), RenameError> {
                for (index, module) in self.modules.iter().enumerate() {
                    meter.lookup(MODULE_KEY_BYTES)?;
                    meter.lookup(IDENTITY_KEY_BYTES)?;
                    let name = changes
                        .get(&Identity::Module(index))
                        .map_or(module.name.as_str(), String::as_str);
                    let mut path = module.path.as_str();
                    for rename in renames {
                        meter.work(1)?;
                        if same_path(request, &rename.old_file, &module.path)? {
                            path = &rename.new_file;
                            break;
                        }
                    }
                    let source_edits = edits.get(&index);
                    let input = if source_edits.is_none()
                        && text_eq(meter, name, &module.name)?
                        && text_eq(meter, path, &module.path)?
                    {
                        None
                    } else {
                        let source = match source_edits {
                            Some(edits) => apply_edits(meter, &module.source, &edits.values)?
                                .ok_or_else(|| {
                                    failure(
                                        meter,
                                        "overlapping-renames",
                                        "the workspace edits overlap",
                                    )
                                })?,
                            None => copy_owned_text(meter, &module.source)?,
                        };
                        Some((
                            copy_owned_text(meter, name)?,
                            copy_owned_text(meter, path)?,
                            source,
                        ))
                    };
                    push_slot(meter, &mut inputs, &mut capacity, input)?;
                }
                Ok(())
            })();
            let validated = (|| -> Result<(), RenameError> {
                collected?;
                let entry =
                    virtual_project_entry(meter, &self.modules, &inputs)?.unwrap_or(self.entry);
                self.with_candidate(request, role, entry, |index, _| Ok(inputs[index].take()), |view| -> Result<(), RenameError> {
                let checked = view.checked();
                let before = error_counts(meter, &self.checked)?;
                let after = error_counts(meter, checked)?;
                let compared = (|| -> Result<(), RenameError> {
                    let mut ordered_after = Vec::new();
                    let mut ordered_after_capacity = 0;
                    let mut code_bytes = 0u64;
                    for (&code, &count) in &after.values {
                        code_bytes = code_bytes
                            .checked_add(u64_len(meter, code.len())?)
                            .ok_or_else(|| meter.overflow_error())?;
                        push_slot(
                            meter,
                            &mut ordered_after,
                            &mut ordered_after_capacity,
                            (code, count),
                        )?;
                    }
                    meter.sort(u64_len(meter, ordered_after.len())?, code_bytes)?;
                    ordered_after.sort_by_key(|(code, _)| *code);
                    charge_collection_retirement_walk(
                        meter,
                        ordered_after_capacity,
                        ordered_after.len(),
                    )?;
                    for (code, count) in ordered_after {
                        meter.work(1)?;
                        meter.lookup(u64_len(meter, code.len())?)?;
                        if count > before.values.get(code).copied().unwrap_or(0) {
                            let mut found = None;
                            for (index, tables) in checked.module_tables.iter().enumerate() {
                                meter.work(1)?;
                                for diagnostic in &tables.diagnostics {
                                    meter.work(1)?;
                                    if text_eq(meter, diagnostic.code, code)? {
                                        found = Some((index, diagnostic));
                                        break;
                                    }
                                }
                                if found.is_some() {
                                    break;
                                }
                            }
                            let detail = if let Some((index, diagnostic)) = found {
                                format_owned_text(
                                    meter,
                                    format_args!(
                                        "{} at byte {} `{}`",
                                        diagnostic.message,
                                        diagnostic.span.start,
                                        diagnostic.span.text(&view.modules[index].source)
                                    ),
                                )?
                            } else {
                                copy_owned_text(
                                    meter,
                                    "the renamed program no longer resolves the same way",
                                )?
                            };
                            let message = format_owned_text(
                                meter,
                                format_args!(
                                    "the rename would introduce `{code}` ({detail}); the project was left unchanged"
                                ),
                            )?;
                            let failure = failure_owned(meter, "rename-collision", message);
                            retire_owned_text(meter, detail)?;
                            return Err(failure);
                        }
                    }
                    if !same_semantics(meter, &self.checked, checked)? {
                        return Err(failure(
                            meter,
                            "rename-collision",
                            "the rename would change what an existing reference means; the project was left unchanged",
                        ));
                    }
                    meter.poll()?;
                    Ok(())
                })();
                let compared = finish_owned(meter, after, compared, |meter, after| {
                    charge_collection_retirement_walk(meter, after.capacity, after.values.len())
                });
                finish_owned(meter, before, compared, |meter, before| {
                    charge_collection_retirement_walk(meter, before.capacity, before.values.len())
                })
                })
            })();
            finish_owned(meter, inputs, validated, |meter, inputs| {
                retire_collection(meter, inputs.iter(), capacity != 0, |meter, input| {
                    if let Some((name, path, source)) = input {
                        retire_text(meter, name)?;
                        retire_text(meter, path)?;
                        retire_text(meter, source)?;
                    }
                    Ok(())
                })
            })
        }
    }
}

#[derive(Default)]
struct ErrorCounts {
    values: HashMap<&'static str, usize>,
    capacity: u64,
}

fn error_counts(
    meter: &dyn Budget,
    checked: &crate::check::Checked,
) -> Result<ErrorCounts, CompilerError> {
    let mut counts = ErrorCounts::default();
    for tables in &checked.module_tables {
        meter.work(1)?;
        for diagnostic in &tables.diagnostics {
            meter.work(1)?;
            if diagnostic.severity != Severity::Error {
                continue;
            }
            let key_bytes = u64_len(meter, diagnostic.code.len())?;
            meter.lookup(key_bytes)?;
            if !counts.values.contains_key(diagnostic.code) {
                let required = next_len(meter, counts.values.len())?;
                admit_collection_growth(meter, counts.capacity, required)?;
                meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                reserve_map(meter, &mut counts.values, &mut counts.capacity, required)?;
                meter.nodes(1)?;
                meter.work(1)?;
                counts.values.insert(diagnostic.code, 0);
            }
            meter.lookup(key_bytes)?;
            let count = counts
                .values
                .get_mut(diagnostic.code)
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            *count = count.checked_add(1).ok_or_else(|| meter.overflow_error())?;
        }
    }
    meter.poll()?;
    Ok(counts)
}

fn virtual_project_entry(
    meter: &dyn Budget,
    modules: &[project::ModuleData],
    inputs: &[Option<(String, String, String)>],
) -> Result<Option<usize>, CompilerError> {
    let mut candidates = Vec::new();
    let mut capacity = 0;
    let selected = (|| -> Result<Option<usize>, CompilerError> {
        let mut key_bytes = 0u64;
        for (index, module) in modules.iter().enumerate() {
            meter.work(1)?;
            if module.is_standard() {
                continue;
            }
            key_bytes = key_bytes
                .checked_add(u64_len(
                    meter,
                    inputs[index]
                        .as_ref()
                        .map_or(module.path.as_str(), |(_, path, _)| path)
                        .len(),
                )?)
                .ok_or_else(|| meter.overflow_error())?;
            push_slot(meter, &mut candidates, &mut capacity, index)?;
        }
        meter.sort(u64_len(meter, candidates.len())?, key_bytes)?;
        candidates.sort_by(|left, right| {
            let left = Path::new(
                inputs[*left]
                    .as_ref()
                    .map_or(modules[*left].path.as_str(), |(_, path, _)| path),
            );
            let right = Path::new(
                inputs[*right]
                    .as_ref()
                    .map_or(modules[*right].path.as_str(), |(_, path, _)| path),
            );
            project_dir_rank(left)
                .cmp(&project_dir_rank(right))
                .then_with(|| left.cmp(right))
        });
        for index in &candidates {
            meter.work(1)?;
            if text_eq(
                meter,
                inputs[*index]
                    .as_ref()
                    .map_or(modules[*index].name.as_str(), |(name, _, _)| name),
                "main",
            )? {
                return Ok(Some(*index));
            }
        }
        meter.poll()?;
        Ok(candidates.first().copied())
    })();
    finish_owned(meter, candidates, selected, |meter, candidates| {
        charge_collection_retirement_walk(meter, capacity, candidates.len())
    })
}

fn project_dir_rank(path: &Path) -> u8 {
    match path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
    {
        Some("src") => 0,
        Some("tests") => 1,
        _ => 2,
    }
}

fn same_semantics(
    meter: &dyn Budget,
    before: &crate::check::Checked,
    after: &crate::check::Checked,
) -> Result<bool, CompilerError> {
    let errored = has_errors(meter, before)?;
    if !same_scalar(meter, before.entry, after.entry)?
        || !same_scalar(meter, before.main_fn(), after.main_fn())?
        || !same_scalar(meter, before.module_tables.len(), after.module_tables.len())?
        || !same_ty_slice(meter, &before.const_tys, &after.const_tys)?
        || !same_scalar(meter, before.world.structs.len(), after.world.structs.len())?
        || !same_scalar(meter, before.world.enums.len(), after.world.enums.len())?
        || !same_scalar(meter, before.world.fns.len(), after.world.fns.len())?
        || !same_scalar(meter, before.world.consts.len(), after.world.consts.len())?
        || !same_scalar(meter, before.world.tests.len(), after.world.tests.len())?
    {
        return Ok(false);
    }
    if !errored
        && (!same_effect_summaries(meter, &before.effects.fns, &after.effects.fns)?
            || !same_effect_summaries(meter, &before.effects.tests, &after.effects.tests)?)
    {
        return Ok(false);
    }
    for (before, after) in before.module_tables.iter().zip(&after.module_tables) {
        meter.work(1)?;
        if !same_map(
            meter,
            4,
            &before.name_res,
            &after.name_res,
            |meter, before, after| same_scalar(meter, before, after),
        )? || !same_calls(meter, &before.call_res, &after.call_res)?
            || !same_map(
                meter,
                4,
                &before.marked_names,
                &after.marked_names,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.call_type_args,
                &after.call_type_args,
                |meter, before, after| same_ty_slice(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.dictionaries,
                &after.dictionaries,
                |meter, before, after| same_iter(meter, before.iter(), after.iter()),
            )?
            || !same_map(
                meter,
                4,
                &before.field_res,
                &after.field_res,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_patterns(meter, &before.pat_res, &after.pat_res)?
            || !same_map(
                meter,
                4,
                &before.index_kind,
                &after.index_kind,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.iter_slots,
                &after.iter_slots,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_map(
                meter,
                4,
                &before.opt_flatten,
                &after.opt_flatten,
                |meter, before, after| same_scalar(meter, before, after),
            )?
            || !same_set(meter, 4, &before.float_exprs, &after.float_exprs)?
            || !same_set(meter, 4, &before.hole_owed, &after.hole_owed)?
            || !same_map(meter, 4, &before.linear_exprs, &after.linear_exprs, same_ty)?
            || !same_map(meter, 4, &before.linear_pats, &after.linear_pats, same_ty)?
            || !same_map(
                meter,
                4,
                &before.fn_flows,
                &after.fn_flows,
                |meter, before, after| {
                    meter.work(before.work() as u64)?;
                    Ok(before == after)
                },
            )?
            || !same_map(meter, 4, &before.expr_tys, &after.expr_tys, same_ty)?
            || !same_map(meter, 4, &before.pat_tys, &after.pat_tys, same_ty)?
            || !same_bodies(meter, &before.bodies, &after.bodies, errored)?
            || !same_closures(meter, &before.closures, &after.closures)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.structs.iter().zip(&after.world.structs) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.generics, after.generics)?
            || !same_trait_bounds(meter, &before.bounds, &after.bounds)?
            || !same_fields(meter, &before.fields, &after.fields)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
            || !same_scalar(meter, before.is_opaque, after.is_opaque)?
            || !same_scalar(meter, before.is_resource, after.is_resource)?
            || !same_scalar(meter, before.close, after.close)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.enums.iter().zip(&after.world.enums) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.generics, after.generics)?
            || !same_trait_bounds(meter, &before.bounds, &after.bounds)?
            || !same_variants(meter, &before.variants, &after.variants)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
            || !same_scalar(meter, before.is_opaque, after.is_opaque)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.fns.iter().zip(&after.world.fns) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.site, after.site)?
            || !same_scalar(meter, before.generics, after.generics)?
            || !same_trait_bounds(meter, &before.bounds, &after.bounds)?
            || !same_params(meter, &before.params, &after.params)?
            || !same_ty(meter, &before.ret, &after.ret)?
            || !same_effect_set(meter, &before.declared_effects, &after.declared_effects)?
            || !same_iter(
                meter,
                before.effect_params.iter(),
                after.effect_params.iter(),
            )?
            || !same_scalar(meter, before.body, after.body)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.tests.iter().zip(&after.world.tests) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_scalar(meter, before.body, after.body)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.consts.iter().zip(&after.world.consts) {
        meter.work(1)?;
        if !same_scalar(meter, before.module, after.module)?
            || !same_optional_ty(meter, before.annotation.as_ref(), after.annotation.as_ref())?
            || !same_scalar(meter, before.value, after.value)?
            || !same_scalar(meter, before.is_pub, after.is_pub)?
        {
            return Ok(false);
        }
    }
    meter.poll()?;
    Ok(true)
}

fn has_errors(meter: &dyn Budget, checked: &crate::check::Checked) -> Result<bool, CompilerError> {
    for tables in &checked.module_tables {
        meter.work(1)?;
        for diagnostic in &tables.diagnostics {
            meter.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(true);
            }
        }
    }
    meter.poll()?;
    Ok(false)
}

fn same_bodies(
    meter: &dyn Budget,
    before: &HashMap<ExprId, crate::check::BodyInfo>,
    after: &HashMap<ExprId, crate::check::BodyInfo>,
    errored: bool,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        let same_slots = if errored {
            if !same_scalar(meter, before.slots <= after.slots, true)?
                || before.slot_tys.len() > after.slot_tys.len()
            {
                false
            } else {
                same_ty_slice(
                    meter,
                    &before.slot_tys,
                    &after.slot_tys[..before.slot_tys.len()],
                )?
            }
        } else {
            same_scalar(meter, before.slots, after.slots)?
                && same_ty_slice(meter, &before.slot_tys, &after.slot_tys)?
        };
        Ok(same_slots && same_set(meter, 4, &before.cells, &after.cells)?)
    })
}

fn same_closures(
    meter: &dyn Budget,
    before: &HashMap<ExprId, crate::check::ClosureInfo>,
    after: &HashMap<ExprId, crate::check::ClosureInfo>,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        Ok(same_scalar(meter, before.escaping, after.escaping)?
            && same_iter(meter, before.captures.iter(), after.captures.iter())?
            && same_set(meter, 4, &before.capture_cells, &after.capture_cells)?)
    })
}

fn same_calls(
    meter: &dyn Budget,
    before: &HashMap<ExprId, crate::check::CallRes>,
    after: &HashMap<ExprId, crate::check::CallRes>,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        Ok(same_scalar(meter, before.target, after.target)?
            && same_iter(meter, before.args.iter(), after.args.iter())?
            && same_iter(
                meter,
                before.inout_sources.iter(),
                after.inout_sources.iter(),
            )?)
    })
}

fn same_patterns(
    meter: &dyn Budget,
    before: &HashMap<PatId, PatRes>,
    after: &HashMap<PatId, PatRes>,
) -> Result<bool, CompilerError> {
    same_map(meter, 4, before, after, |meter, before, after| {
        meter.work(1)?;
        match (before, after) {
            (PatRes::Binding(before), PatRes::Binding(after)) => same_scalar(meter, before, after),
            (
                PatRes::Variant {
                    enm: before_enum,
                    variant: before_variant,
                    fields: before_fields,
                },
                PatRes::Variant {
                    enm: after_enum,
                    variant: after_variant,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(meter, before_enum, after_enum)?
                && same_scalar(meter, before_variant, after_variant)?
                && same_iter(meter, before_fields.iter(), after_fields.iter())?),
            (
                PatRes::Struct {
                    id: before_id,
                    fields: before_fields,
                },
                PatRes::Struct {
                    id: after_id,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(meter, before_id, after_id)?
                && same_iter(meter, before_fields.iter(), after_fields.iter())?),
            _ => Ok(false),
        }
    })
}

fn same_fields(
    meter: &dyn Budget,
    before: &[(String, Ty)],
    after: &[(String, Ty)],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for ((_, before), (_, after)) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_ty(meter, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_variants(
    meter: &dyn Budget,
    before: &[(String, Vec<Ty>)],
    after: &[(String, Vec<Ty>)],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for ((_, before), (_, after)) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_ty_slice(meter, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_params(
    meter: &dyn Budget,
    before: &[crate::check::world::ParamSig],
    after: &[crate::check::world::ParamSig],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_scalar(meter, before.inout, after.inout)?
            || !same_scalar(meter, before.read, after.read)?
            || !same_ty(meter, &before.ty, &after.ty)?
            || !same_scalar(meter, before.default, after.default)?
            || !same_scalar(meter, before.nonescaping, after.nonescaping)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_trait_bounds(
    meter: &dyn Budget,
    before: &[crate::check::traits::TraitSet],
    after: &[crate::check::traits::TraitSet],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_iter(meter, before.iter(), after.iter())? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_effect_summaries(
    meter: &dyn Budget,
    before: &[crate::check::effect_check::FnEffects],
    after: &[crate::check::effect_check::FnEffects],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_effect_set(meter, &before.ground, &after.ground)?
            || !same_iter(meter, before.origins.iter(), after.origins.iter())?
            || !same_iter(meter, before.params.iter(), after.params.iter())?
            || !same_iter(
                meter,
                before.cleanup_params.iter(),
                after.cleanup_params.iter(),
            )?
            || !same_iter(meter, before.facets.iter(), after.facets.iter())?
            || !same_scalar(meter, before.unknown, after.unknown)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_effect_set(
    meter: &dyn Budget,
    before: &crate::check::effects::EffectSet,
    after: &crate::check::effects::EffectSet,
) -> Result<bool, CompilerError> {
    same_iter(meter, before.iter(), after.iter())
}

fn same_optional_ty(
    meter: &dyn Budget,
    before: Option<&Ty>,
    after: Option<&Ty>,
) -> Result<bool, CompilerError> {
    meter.work(1)?;
    match (before, after) {
        (Some(before), Some(after)) => same_ty(meter, before, after),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn same_ty_slice(meter: &dyn Budget, before: &[Ty], after: &[Ty]) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        meter.work(1)?;
        if !same_ty(meter, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_ty(meter: &dyn Budget, before: &Ty, after: &Ty) -> Result<bool, CompilerError> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push_slot(meter, &mut pending, &mut capacity, (before, after))?;
    let compared = (|| -> Result<bool, CompilerError> {
        while !pending.is_empty() {
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            let (before, after) = pending
                .pop()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            meter.work(1)?;
            match (before, after) {
                (Ty::Fixed(before), Ty::Fixed(after)) if before == after => {}
                (Ty::Raw(before), Ty::Raw(after)) if before == after => {}
                (Ty::Int, Ty::Int)
                | (Ty::Float, Ty::Float)
                | (Ty::Bool, Ty::Bool)
                | (Ty::Str, Ty::Str)
                | (Ty::Bytes, Ty::Bytes)
                | (Ty::Never, Ty::Never)
                | (Ty::Error, Ty::Error) => {}
                (Ty::Param(before), Ty::Param(after)) | (Ty::Var(before), Ty::Var(after)) => {
                    if !same_scalar(meter, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Tuple(before), Ty::Tuple(after)) => {
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Struct(before_id, before), Ty::Struct(after_id, after)) => {
                    if !same_scalar(meter, before_id, after_id)? {
                        return Ok(false);
                    }
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Enum(before_id, before), Ty::Enum(after_id, after)) => {
                    if !same_scalar(meter, before_id, after_id)? {
                        return Ok(false);
                    }
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Fn(before, before_ret, before_row), Ty::Fn(after, after_ret, after_row)) => {
                    meter.work(before_row.work() as u64)?;
                    if before_row != after_row {
                        return Ok(false);
                    }
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before_ret.as_ref(), after_ret.as_ref()),
                    )?;
                    if !schedule_ty_pairs(meter, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::List(before), Ty::List(after))
                | (Ty::Set(before), Ty::Set(after))
                | (Ty::Deque(before), Ty::Deque(after))
                | (Ty::Heap(before), Ty::Heap(after))
                | (Ty::Task(before), Ty::Task(after))
                | (Ty::Chan(before), Ty::Chan(after)) => {
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before.as_ref(), after.as_ref()),
                    )?;
                }
                (Ty::Map(before_key, before_value), Ty::Map(after_key, after_value)) => {
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before_value.as_ref(), after_value.as_ref()),
                    )?;
                    push_slot(
                        meter,
                        &mut pending,
                        &mut capacity,
                        (before_key.as_ref(), after_key.as_ref()),
                    )?;
                }
                _ => return Ok(false),
            }
        }
        meter.poll()?;
        Ok(true)
    })();
    finish_owned(meter, pending, compared, |meter, pending| {
        charge_collection_retirement_walk(meter, capacity, pending.len())
    })
}

fn schedule_ty_pairs<'a>(
    meter: &dyn Budget,
    pending: &mut Vec<(&'a Ty, &'a Ty)>,
    capacity: &mut u64,
    before: &'a [Ty],
    after: &'a [Ty],
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after).rev() {
        push_slot(meter, pending, capacity, (before, after))?;
    }
    Ok(true)
}

trait SemanticKey {
    fn semantic_key(&self) -> u32;
}

impl SemanticKey for ExprId {
    fn semantic_key(&self) -> u32 {
        self.0
    }
}

impl SemanticKey for PatId {
    fn semantic_key(&self) -> u32 {
        self.0
    }
}

impl SemanticKey for u32 {
    fn semantic_key(&self) -> u32 {
        *self
    }
}

fn same_map<K: Eq + Hash + SemanticKey, V>(
    meter: &dyn Budget,
    key_bytes: u64,
    before: &HashMap<K, V>,
    after: &HashMap<K, V>,
    mut same_value: impl FnMut(&dyn Budget, &V, &V) -> Result<bool, CompilerError>,
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for entry in before {
        push_slot(meter, &mut ordered, &mut capacity, entry)?;
    }
    meter.sort(
        u64_len(meter, ordered.len())?,
        u64_len(meter, ordered.len())?
            .checked_mul(key_bytes)
            .ok_or_else(|| meter.overflow_error())?,
    )?;
    ordered.sort_by_key(|(key, _)| key.semantic_key());
    charge_collection_retirement_walk(meter, capacity, ordered.len())?;
    for (key, before) in ordered {
        meter.work(1)?;
        meter.lookup(key_bytes)?;
        let Some(after) = after.get(key) else {
            return Ok(false);
        };
        if !same_value(meter, before, after)? {
            return Ok(false);
        }
    }
    meter.poll()?;
    Ok(true)
}

fn same_set<T: Eq + Hash + SemanticKey>(
    meter: &dyn Budget,
    key_bytes: u64,
    before: &HashSet<T>,
    after: &HashSet<T>,
) -> Result<bool, CompilerError> {
    if !same_scalar(meter, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for value in before {
        push_slot(meter, &mut ordered, &mut capacity, value)?;
    }
    meter.sort(
        u64_len(meter, ordered.len())?,
        u64_len(meter, ordered.len())?
            .checked_mul(key_bytes)
            .ok_or_else(|| meter.overflow_error())?,
    )?;
    ordered.sort_by_key(|value| value.semantic_key());
    charge_collection_retirement_walk(meter, capacity, ordered.len())?;
    for value in ordered {
        meter.work(1)?;
        meter.lookup(key_bytes)?;
        if !after.contains(value) {
            return Ok(false);
        }
    }
    meter.poll()?;
    Ok(true)
}

fn same_iter<T: PartialEq>(
    meter: &dyn Budget,
    mut before: impl Iterator<Item = T>,
    mut after: impl Iterator<Item = T>,
) -> Result<bool, CompilerError> {
    loop {
        meter.work(1)?;
        match (before.next(), after.next()) {
            (Some(before), Some(after)) if before == after => {}
            (None, None) => return Ok(true),
            _ => return Ok(false),
        }
    }
}

fn same_scalar<T: PartialEq>(
    meter: &dyn Budget,
    before: T,
    after: T,
) -> Result<bool, CompilerError> {
    meter.work(1)?;
    Ok(before == after)
}
