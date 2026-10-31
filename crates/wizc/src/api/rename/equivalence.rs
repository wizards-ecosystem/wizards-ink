use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::Path;

use crate::api::Session;
use crate::ast::{ExprId, PatId};
use crate::check::PatRes;
use crate::check::types::Ty;
use crate::compiler_control::materialize::{
    Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, admit_collection_growth, copy_owned_text,
    finish_owned, format_owned_text, next_len, reserve_map, retire_collection, retire_owned_text,
    retire_text, text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::db::AnalysisRole;
use crate::diagnostics::{Severity, TextEdit};
use crate::project;

use super::edits::apply_edits;
use super::retirement::{charge_collection_retirement_walk, push_slot};
use super::{
    Bucket, FileRename, IDENTITY_KEY_BYTES, Identity, MODULE_KEY_BYTES, RenameError, failure,
    failure_owned, same_path,
};

#[derive(Default)]
struct ErrorCounts {
    values: HashMap<&'static str, usize>,
    capacity: u64,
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
            crate::compiler_control::materialize::reserve_vec(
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
                    None => crate::api::copy_temporary_text(meter, &module.source)?,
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

fn virtual_project_entry(
    budget: &dyn Budget,
    modules: &[project::ModuleData],
    inputs: &[Option<(String, String, String)>],
) -> Result<Option<usize>, CompilerError> {
    let mut candidates = Vec::new();
    let mut capacity = 0;
    let selected = (|| -> Result<Option<usize>, CompilerError> {
        let mut key_bytes = 0u64;
        for (index, module) in modules.iter().enumerate() {
            budget.work(1)?;
            if module.is_standard() {
                continue;
            }
            key_bytes = key_bytes
                .checked_add(u64_len(
                    budget,
                    inputs[index]
                        .as_ref()
                        .map_or(module.path.as_str(), |(_, path, _)| path)
                        .len(),
                )?)
                .ok_or_else(|| budget.overflow_error())?;
            push_slot(budget, &mut candidates, &mut capacity, index)?;
        }
        budget.sort(u64_len(budget, candidates.len())?, key_bytes)?;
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
            budget.work(1)?;
            if text_eq(
                budget,
                inputs[*index]
                    .as_ref()
                    .map_or(modules[*index].name.as_str(), |(name, _, _)| name),
                "main",
            )? {
                return Ok(Some(*index));
            }
        }
        budget.poll()?;
        Ok(candidates.first().copied())
    })();
    finish_owned(budget, candidates, selected, |budget, candidates| {
        charge_collection_retirement_walk(budget, capacity, candidates.len())
    })
}

fn error_counts(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
) -> Result<ErrorCounts, CompilerError> {
    let mut counts = ErrorCounts::default();
    for tables in &checked.module_tables {
        budget.work(1)?;
        for diagnostic in &tables.diagnostics {
            budget.work(1)?;
            if diagnostic.severity != Severity::Error {
                continue;
            }
            let key_bytes = u64_len(budget, diagnostic.code.len())?;
            budget.lookup(key_bytes)?;
            if !counts.values.contains_key(diagnostic.code) {
                let required = next_len(budget, counts.values.len())?;
                admit_collection_growth(budget, counts.capacity, required)?;
                budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                reserve_map(budget, &mut counts.values, &mut counts.capacity, required)?;
                budget.nodes(1)?;
                budget.work(1)?;
                counts.values.insert(diagnostic.code, 0);
            }
            budget.lookup(key_bytes)?;
            let count = counts
                .values
                .get_mut(diagnostic.code)
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            *count = count
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
        }
    }
    budget.poll()?;
    Ok(counts)
}

fn same_semantics(
    budget: &dyn Budget,
    before: &crate::check::Checked,
    after: &crate::check::Checked,
) -> Result<bool, CompilerError> {
    let errored = has_errors(budget, before)?;
    if !same_scalar(budget, before.entry, after.entry)?
        || !same_scalar(budget, before.main_fn(), after.main_fn())?
        || !same_scalar(
            budget,
            before.module_tables.len(),
            after.module_tables.len(),
        )?
        || !same_ty_slice(budget, &before.const_tys, &after.const_tys)?
        || !same_scalar(
            budget,
            before.world.structs.len(),
            after.world.structs.len(),
        )?
        || !same_scalar(budget, before.world.enums.len(), after.world.enums.len())?
        || !same_scalar(budget, before.world.fns.len(), after.world.fns.len())?
        || !same_scalar(budget, before.world.consts.len(), after.world.consts.len())?
        || !same_scalar(budget, before.world.tests.len(), after.world.tests.len())?
    {
        return Ok(false);
    }
    if !errored
        && (!same_effect_summaries(budget, &before.effects.fns, &after.effects.fns)?
            || !same_effect_summaries(budget, &before.effects.tests, &after.effects.tests)?)
    {
        return Ok(false);
    }
    for (before, after) in before.module_tables.iter().zip(&after.module_tables) {
        budget.work(1)?;
        if !same_map(
            budget,
            4,
            &before.name_res,
            &after.name_res,
            |budget, before, after| same_scalar(budget, before, after),
        )? || !same_calls(budget, &before.call_res, &after.call_res)?
            || !same_map(
                budget,
                4,
                &before.marked_names,
                &after.marked_names,
                |budget, before, after| same_scalar(budget, before, after),
            )?
            || !same_map(
                budget,
                4,
                &before.call_type_args,
                &after.call_type_args,
                |budget, before, after| same_ty_slice(budget, before, after),
            )?
            || !same_map(
                budget,
                4,
                &before.dictionaries,
                &after.dictionaries,
                |budget, before, after| same_iter(budget, before.iter(), after.iter()),
            )?
            || !same_map(
                budget,
                4,
                &before.field_res,
                &after.field_res,
                |budget, before, after| same_scalar(budget, before, after),
            )?
            || !same_patterns(budget, &before.pat_res, &after.pat_res)?
            || !same_map(
                budget,
                4,
                &before.index_kind,
                &after.index_kind,
                |budget, before, after| same_scalar(budget, before, after),
            )?
            || !same_map(
                budget,
                4,
                &before.iter_slots,
                &after.iter_slots,
                |budget, before, after| same_scalar(budget, before, after),
            )?
            || !same_map(
                budget,
                4,
                &before.opt_flatten,
                &after.opt_flatten,
                |budget, before, after| same_scalar(budget, before, after),
            )?
            || !same_set(budget, 4, &before.float_exprs, &after.float_exprs)?
            || !same_set(budget, 4, &before.hole_owed, &after.hole_owed)?
            || !same_map(
                budget,
                4,
                &before.linear_exprs,
                &after.linear_exprs,
                same_ty,
            )?
            || !same_map(budget, 4, &before.linear_pats, &after.linear_pats, same_ty)?
            || !same_map(
                budget,
                4,
                &before.fn_flows,
                &after.fn_flows,
                |budget, before, after| {
                    budget.work(before.work() as u64)?;
                    Ok(before == after)
                },
            )?
            || !same_map(budget, 4, &before.expr_tys, &after.expr_tys, same_ty)?
            || !same_map(budget, 4, &before.pat_tys, &after.pat_tys, same_ty)?
            || !same_bodies(budget, &before.bodies, &after.bodies, errored)?
            || !same_closures(budget, &before.closures, &after.closures)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.structs.iter().zip(&after.world.structs) {
        budget.work(1)?;
        if !same_scalar(budget, before.module, after.module)?
            || !same_scalar(budget, before.generics, after.generics)?
            || !same_trait_bounds(budget, &before.bounds, &after.bounds)?
            || !same_fields(budget, &before.fields, &after.fields)?
            || !same_scalar(budget, before.is_pub, after.is_pub)?
            || !same_scalar(budget, before.is_opaque, after.is_opaque)?
            || !same_scalar(budget, before.is_resource, after.is_resource)?
            || !same_scalar(budget, before.close, after.close)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.enums.iter().zip(&after.world.enums) {
        budget.work(1)?;
        if !same_scalar(budget, before.module, after.module)?
            || !same_scalar(budget, before.generics, after.generics)?
            || !same_trait_bounds(budget, &before.bounds, &after.bounds)?
            || !same_variants(budget, &before.variants, &after.variants)?
            || !same_scalar(budget, before.is_pub, after.is_pub)?
            || !same_scalar(budget, before.is_opaque, after.is_opaque)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.fns.iter().zip(&after.world.fns) {
        budget.work(1)?;
        if !same_scalar(budget, before.module, after.module)?
            || !same_scalar(budget, before.site, after.site)?
            || !same_scalar(budget, before.generics, after.generics)?
            || !same_trait_bounds(budget, &before.bounds, &after.bounds)?
            || !same_params(budget, &before.params, &after.params)?
            || !same_ty(budget, &before.ret, &after.ret)?
            || !same_effect_set(budget, &before.declared_effects, &after.declared_effects)?
            || !same_iter(
                budget,
                before.effect_params.iter(),
                after.effect_params.iter(),
            )?
            || !same_scalar(budget, before.body, after.body)?
            || !same_scalar(budget, before.is_pub, after.is_pub)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.tests.iter().zip(&after.world.tests) {
        budget.work(1)?;
        if !same_scalar(budget, before.module, after.module)?
            || !same_scalar(budget, before.body, after.body)?
        {
            return Ok(false);
        }
    }
    for (before, after) in before.world.consts.iter().zip(&after.world.consts) {
        budget.work(1)?;
        if !same_scalar(budget, before.module, after.module)?
            || !same_optional_ty(
                budget,
                before.annotation.as_ref(),
                after.annotation.as_ref(),
            )?
            || !same_scalar(budget, before.value, after.value)?
            || !same_scalar(budget, before.is_pub, after.is_pub)?
        {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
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

fn has_errors(budget: &dyn Budget, checked: &crate::check::Checked) -> Result<bool, CompilerError> {
    for tables in &checked.module_tables {
        budget.work(1)?;
        for diagnostic in &tables.diagnostics {
            budget.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(true);
            }
        }
    }
    budget.poll()?;
    Ok(false)
}

fn same_scalar<T: PartialEq>(
    budget: &dyn Budget,
    before: T,
    after: T,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    Ok(before == after)
}

fn same_ty_slice(budget: &dyn Budget, before: &[Ty], after: &[Ty]) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_ty(budget, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_effect_summaries(
    budget: &dyn Budget,
    before: &[crate::check::effect_check::FnEffects],
    after: &[crate::check::effect_check::FnEffects],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_effect_set(budget, &before.ground, &after.ground)?
            || !same_iter(budget, before.origins.iter(), after.origins.iter())?
            || !same_iter(budget, before.params.iter(), after.params.iter())?
            || !same_iter(
                budget,
                before.cleanup_params.iter(),
                after.cleanup_params.iter(),
            )?
            || !same_iter(budget, before.facets.iter(), after.facets.iter())?
            || !same_scalar(budget, before.unknown, after.unknown)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_map<K: Eq + Hash + SemanticKey, V>(
    budget: &dyn Budget,
    key_bytes: u64,
    before: &HashMap<K, V>,
    after: &HashMap<K, V>,
    mut same_value: impl FnMut(&dyn Budget, &V, &V) -> Result<bool, CompilerError>,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for entry in before {
        push_slot(budget, &mut ordered, &mut capacity, entry)?;
    }
    budget.sort(
        u64_len(budget, ordered.len())?,
        u64_len(budget, ordered.len())?
            .checked_mul(key_bytes)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    ordered.sort_by_key(|(key, _)| key.semantic_key());
    charge_collection_retirement_walk(budget, capacity, ordered.len())?;
    for (key, before) in ordered {
        budget.work(1)?;
        budget.lookup(key_bytes)?;
        let Some(after) = after.get(key) else {
            return Ok(false);
        };
        if !same_value(budget, before, after)? {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn same_calls(
    budget: &dyn Budget,
    before: &HashMap<ExprId, crate::check::CallRes>,
    after: &HashMap<ExprId, crate::check::CallRes>,
) -> Result<bool, CompilerError> {
    same_map(budget, 4, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.target, after.target)?
            && same_iter(budget, before.args.iter(), after.args.iter())?
            && same_iter(
                budget,
                before.inout_sources.iter(),
                after.inout_sources.iter(),
            )?)
    })
}

fn same_iter<T: PartialEq>(
    budget: &dyn Budget,
    mut before: impl Iterator<Item = T>,
    mut after: impl Iterator<Item = T>,
) -> Result<bool, CompilerError> {
    loop {
        budget.work(1)?;
        match (before.next(), after.next()) {
            (Some(before), Some(after)) if before == after => {}
            (None, None) => return Ok(true),
            _ => return Ok(false),
        }
    }
}

fn same_patterns(
    budget: &dyn Budget,
    before: &HashMap<PatId, PatRes>,
    after: &HashMap<PatId, PatRes>,
) -> Result<bool, CompilerError> {
    same_map(budget, 4, before, after, |budget, before, after| {
        budget.work(1)?;
        match (before, after) {
            (PatRes::Binding(before), PatRes::Binding(after)) => same_scalar(budget, before, after),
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
            ) => Ok(same_scalar(budget, before_enum, after_enum)?
                && same_scalar(budget, before_variant, after_variant)?
                && same_iter(budget, before_fields.iter(), after_fields.iter())?),
            (
                PatRes::Struct {
                    id: before_id,
                    fields: before_fields,
                },
                PatRes::Struct {
                    id: after_id,
                    fields: after_fields,
                },
            ) => Ok(same_scalar(budget, before_id, after_id)?
                && same_iter(budget, before_fields.iter(), after_fields.iter())?),
            _ => Ok(false),
        }
    })
}

fn same_set<T: Eq + Hash + SemanticKey>(
    budget: &dyn Budget,
    key_bytes: u64,
    before: &HashSet<T>,
    after: &HashSet<T>,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    let mut ordered = Vec::new();
    let mut capacity = 0;
    for value in before {
        push_slot(budget, &mut ordered, &mut capacity, value)?;
    }
    budget.sort(
        u64_len(budget, ordered.len())?,
        u64_len(budget, ordered.len())?
            .checked_mul(key_bytes)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    ordered.sort_by_key(|value| value.semantic_key());
    charge_collection_retirement_walk(budget, capacity, ordered.len())?;
    for value in ordered {
        budget.work(1)?;
        budget.lookup(key_bytes)?;
        if !after.contains(value) {
            return Ok(false);
        }
    }
    budget.poll()?;
    Ok(true)
}

fn same_ty(budget: &dyn Budget, before: &Ty, after: &Ty) -> Result<bool, CompilerError> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push_slot(budget, &mut pending, &mut capacity, (before, after))?;
    let compared = (|| -> Result<bool, CompilerError> {
        while !pending.is_empty() {
            budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            let (before, after) = pending
                .pop()
                .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
            budget.work(1)?;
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
                    if !same_scalar(budget, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Tuple(before), Ty::Tuple(after)) => {
                    if !schedule_ty_pairs(budget, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Struct(before_id, before), Ty::Struct(after_id, after)) => {
                    if !same_scalar(budget, before_id, after_id)? {
                        return Ok(false);
                    }
                    if !schedule_ty_pairs(budget, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Enum(before_id, before), Ty::Enum(after_id, after)) => {
                    if !same_scalar(budget, before_id, after_id)? {
                        return Ok(false);
                    }
                    if !schedule_ty_pairs(budget, &mut pending, &mut capacity, before, after)? {
                        return Ok(false);
                    }
                }
                (Ty::Fn(before, before_ret, before_row), Ty::Fn(after, after_ret, after_row)) => {
                    budget.work(before_row.work() as u64)?;
                    if before_row != after_row {
                        return Ok(false);
                    }
                    push_slot(
                        budget,
                        &mut pending,
                        &mut capacity,
                        (before_ret.as_ref(), after_ret.as_ref()),
                    )?;
                    if !schedule_ty_pairs(budget, &mut pending, &mut capacity, before, after)? {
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
                        budget,
                        &mut pending,
                        &mut capacity,
                        (before.as_ref(), after.as_ref()),
                    )?;
                }
                (Ty::Map(before_key, before_value), Ty::Map(after_key, after_value)) => {
                    push_slot(
                        budget,
                        &mut pending,
                        &mut capacity,
                        (before_value.as_ref(), after_value.as_ref()),
                    )?;
                    push_slot(
                        budget,
                        &mut pending,
                        &mut capacity,
                        (before_key.as_ref(), after_key.as_ref()),
                    )?;
                }
                _ => return Ok(false),
            }
        }
        budget.poll()?;
        Ok(true)
    })();
    finish_owned(budget, pending, compared, |budget, pending| {
        charge_collection_retirement_walk(budget, capacity, pending.len())
    })
}

fn same_bodies(
    budget: &dyn Budget,
    before: &HashMap<ExprId, crate::check::BodyInfo>,
    after: &HashMap<ExprId, crate::check::BodyInfo>,
    errored: bool,
) -> Result<bool, CompilerError> {
    same_map(budget, 4, before, after, |budget, before, after| {
        let same_slots = if errored {
            if !same_scalar(budget, before.slots <= after.slots, true)?
                || before.slot_tys.len() > after.slot_tys.len()
            {
                false
            } else {
                same_ty_slice(
                    budget,
                    &before.slot_tys,
                    &after.slot_tys[..before.slot_tys.len()],
                )?
            }
        } else {
            same_scalar(budget, before.slots, after.slots)?
                && same_ty_slice(budget, &before.slot_tys, &after.slot_tys)?
        };
        Ok(same_slots && same_set(budget, 4, &before.cells, &after.cells)?)
    })
}

fn same_closures(
    budget: &dyn Budget,
    before: &HashMap<ExprId, crate::check::ClosureInfo>,
    after: &HashMap<ExprId, crate::check::ClosureInfo>,
) -> Result<bool, CompilerError> {
    same_map(budget, 4, before, after, |budget, before, after| {
        Ok(same_scalar(budget, before.escaping, after.escaping)?
            && same_iter(budget, before.captures.iter(), after.captures.iter())?
            && same_set(budget, 4, &before.capture_cells, &after.capture_cells)?)
    })
}

fn same_trait_bounds(
    budget: &dyn Budget,
    before: &[crate::check::traits::TraitSet],
    after: &[crate::check::traits::TraitSet],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_iter(budget, before.iter(), after.iter())? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_fields(
    budget: &dyn Budget,
    before: &[(String, Ty)],
    after: &[(String, Ty)],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for ((_, before), (_, after)) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_ty(budget, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_variants(
    budget: &dyn Budget,
    before: &[(String, Vec<Ty>)],
    after: &[(String, Vec<Ty>)],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for ((_, before), (_, after)) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_ty_slice(budget, before, after)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_params(
    budget: &dyn Budget,
    before: &[crate::check::world::ParamSig],
    after: &[crate::check::world::ParamSig],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after) {
        budget.work(1)?;
        if !same_scalar(budget, before.inout, after.inout)?
            || !same_scalar(budget, before.read, after.read)?
            || !same_ty(budget, &before.ty, &after.ty)?
            || !same_scalar(budget, before.default, after.default)?
            || !same_scalar(budget, before.nonescaping, after.nonescaping)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_effect_set(
    budget: &dyn Budget,
    before: &crate::check::effects::EffectSet,
    after: &crate::check::effects::EffectSet,
) -> Result<bool, CompilerError> {
    same_iter(budget, before.iter(), after.iter())
}

fn same_optional_ty(
    budget: &dyn Budget,
    before: Option<&Ty>,
    after: Option<&Ty>,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    match (before, after) {
        (Some(before), Some(after)) => same_ty(budget, before, after),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn schedule_ty_pairs<'pending>(
    budget: &dyn Budget,
    pending: &mut Vec<(&'pending Ty, &'pending Ty)>,
    capacity: &mut u64,
    before: &'pending [Ty],
    after: &'pending [Ty],
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, before.len(), after.len())? {
        return Ok(false);
    }
    for (before, after) in before.iter().zip(after).rev() {
        push_slot(budget, pending, capacity, (before, after))?;
    }
    Ok(true)
}
