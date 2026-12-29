use crate::api::retirement::RetireWithRequest;
use crate::api::{CallableFacts, FnEffects};
use crate::check::effects::EffectSet;
use crate::check::world::{ValueDef, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, format_prepaid_text, push_admitting_shell,
    retire_aggregate_owner, retire_text, text_eq, u64_len,
};
use wizir::foreign::evidence::EvidenceClass;
use wizir::ids::FnId;

use super::texts::add_len;
use super::{Projection, push_node};

const INCOMPLETE_SUMMARY: &str = "the capture summary is incomplete (a hole or unresolved call), so code past it may reach an effect that is not listed here";

#[derive(Clone, Copy)]
enum ManifestKind {
    Program,
    Package,
    Tests,
}

impl Projection<'_, '_> {
    pub(super) fn authority_unsoundness(&self) -> Result<Option<String>, CompilerError> {
        let meter = self.meter();
        let diagnostics = self.view.diagnostics_with_request(self.request)?;
        let mut first = None;
        let mut count = 0u64;
        for entry in &diagnostics {
            meter.work(1)?;
            if entry.diagnostic.severity == crate::diagnostics::Severity::Error
                && !crate::authority::leaves_inference_complete(entry.diagnostic.code)
            {
                first.get_or_insert(entry.diagnostic.code);
                count = count.checked_add(1).ok_or_else(|| meter.overflow_error())?;
            }
        }
        diagnostics.retire_with_request(self.request)?;
        if let Some(first) = first {
            let tail = if count > 1 {
                format_prepaid_text(meter, format_args!(" and {} more", count - 1))?
            } else {
                copy_prepaid_text(meter, "")?
            };
            let reason = format_prepaid_text(
                meter,
                format_args!(
                    "this program does not check ({first}{tail}), so a call the compiler could not resolve may reach an effect that is not listed here"
                ),
            )?;
            retire_text(meter, &tail)?;
            return Ok(Some(reason));
        }
        let world = &self.view.checked.world;
        let main = world
            .module(self.view.checked.entry)
            .values
            .get("main")
            .and_then(ValueDef::sole_fn);
        for index in 0..world.fns.len() {
            meter.work(1)?;
            if self.in_public_api(index)? || main.is_some_and(|id| id.0 as usize == index) {
                let found = self
                    .view
                    .checked
                    .effects
                    .fns
                    .get(index)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                if found.unknown {
                    return copy_prepaid_text(meter, INCOMPLETE_SUMMARY).map(Some);
                }
            }
        }
        for found in &self.view.checked.effects.tests {
            meter.work(1)?;
            if found.unknown {
                return copy_prepaid_text(meter, INCOMPLETE_SUMMARY).map(Some);
            }
        }
        Ok(None)
    }

    pub(super) fn authority_manifest(
        &mut self,
    ) -> Result<crate::authority::Manifest, CompilerError> {
        let unsound = self.authority_unsoundness()?;
        let (program, program_opaque) = self.authority_category(ManifestKind::Program)?;
        let (package, package_opaque) = self.authority_category(ManifestKind::Package)?;
        let (tests, tests_opaque) = self.authority_category(ManifestKind::Tests)?;
        let mut full_authority = program_opaque || package_opaque || tests_opaque;
        for row in program
            .inferred
            .iter()
            .chain(&package.inferred)
            .chain(&tests.inferred)
        {
            self.meter().work(1)?;
            full_authority |= row.full_authority;
        }
        admit_aggregate_owner(self.meter())?;
        Ok(crate::authority::Manifest {
            program,
            package,
            tests,
            full_authority,
            unsound,
        })
    }

    pub(super) fn effects(&mut self) -> Result<Vec<FnEffects>, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        if world.fns.len() > self.view.checked.effects.fns.len() {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let mut rows = Vec::new();
        let mut rows_capacity = 0;
        for (index, info) in world.fns.iter().enumerate() {
            meter.work(1)?;
            let id = FnId(u32::try_from(index).map_err(|_| meter.overflow_error())?);
            if !is_program_fn(world, id) {
                continue;
            }
            let CallableFacts {
                inferred,
                declared,
                behavior,
                unknown,
                origins,
                sources,
                reserved,
                forwards,
                cleanup_forwards,
                evidence,
                row: _,
            } = self.function_facts(id)?;
            let summary = &self.view.checked.effects.fns[index];
            let fip = summary.is_fip();
            retire_aggregate_owner(meter)?;
            admit_aggregate_owner(meter)?;
            let row = FnEffects {
                module: copy_prepaid_text(meter, &world.module(info.module).name)?,
                function: copy_prepaid_text(meter, &info.name)?,
                public: info.public,
                inferred,
                declared,
                behavior,
                unknown,
                origins,
                sources,
                reserved,
                forwards,
                cleanup_forwards,
                evidence,
                fip,
            };
            push_admitting_shell(meter, &mut rows, &mut rows_capacity, row)?;
        }
        let mut key_bytes = 0u64;
        for row in &rows {
            meter.work(1)?;
            add_len(meter, &mut key_bytes, row.module.len())?;
            add_len(meter, &mut key_bytes, row.function.len())?;
        }
        meter.sort(u64_len(meter, rows.len())?, key_bytes)?;
        rows.sort_by(|left, right| {
            (&left.module, &left.function, left.inferred.len()).cmp(&(
                &right.module,
                &right.function,
                right.inferred.len(),
            ))
        });
        meter.poll()?;
        Ok(rows)
    }

    /// The category and whether any declaration in it reaches opaque native code.
    fn authority_category(
        &mut self,
        kind: ManifestKind,
    ) -> Result<(crate::authority::ManifestCategory, bool), CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let main = world
            .module(self.view.checked.entry)
            .values
            .get("main")
            .and_then(ValueDef::sole_fn);
        let mut ground = EffectSet::new_in(meter)?;
        let mut opaque = false;
        let mut declarations = Vec::new();
        let mut capacity = 0;
        if matches!(kind, ManifestKind::Tests) {
            for (index, info) in world.tests.iter().enumerate() {
                meter.work(1)?;
                let summary = self
                    .view
                    .checked
                    .effects
                    .tests
                    .get(index)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                ground.extend_in(meter, &summary.ground)?;
                opaque |= reaches_opaque(summary);
                let source = self
                    .view
                    .index_of_module(info.module)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let declared_at = self.locate(source, info.span)?;
                let callable = self.test_facts(index, summary, info.module)?;
                admit_aggregate_owner(meter)?;
                let row = crate::authority::ManifestDeclaration {
                    module: copy_prepaid_text(meter, &world.module(info.module).name)?,
                    name: copy_prepaid_text(meter, &info.name)?,
                    declared_at,
                    callable,
                };
                push_admitting_shell(meter, &mut declarations, &mut capacity, row)?;
            }
        } else {
            for index in 0..world.fns.len() {
                meter.work(1)?;
                let selected = if matches!(kind, ManifestKind::Program) {
                    main.is_some_and(|id| id.0 as usize == index)
                } else {
                    self.in_public_api(index)?
                };
                if !selected {
                    continue;
                }
                let summary = self
                    .view
                    .checked
                    .effects
                    .fns
                    .get(index)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                ground.extend_in(meter, &summary.ground)?;
                opaque |= reaches_opaque(summary);
                let row = self.authority_declaration(FnId(
                    u32::try_from(index).map_err(|_| meter.overflow_error())?,
                ))?;
                push_admitting_shell(meter, &mut declarations, &mut capacity, row)?;
            }
        }
        let inferred = self.authority_requirements(&ground, matches!(kind, ManifestKind::Tests))?;
        ground.retire_in(meter)?;
        let mut bytes = 0;
        for row in &declarations {
            meter.work(1)?;
            for text in [&row.module, &row.name, &row.declared_at.file] {
                add_len(meter, &mut bytes, text.len())?;
            }
            add_len(meter, &mut bytes, 8)?;
        }
        meter.sort(u64_len(meter, declarations.len())?, bytes)?;
        declarations.sort_by(|left, right| {
            (
                &left.module,
                &left.declared_at.file,
                left.declared_at.span.start,
                left.declared_at.span.end,
                &left.name,
            )
                .cmp(&(
                    &right.module,
                    &right.declared_at.file,
                    right.declared_at.span.start,
                    right.declared_at.span.end,
                    &right.name,
                ))
        });
        admit_aggregate_owner(meter)?;
        let category = crate::authority::ManifestCategory {
            inferred,
            declarations,
        };
        Ok((category, opaque))
    }

    fn test_facts(
        &mut self,
        index: usize,
        summary: &crate::check::effects::FnEffects,
        module: wizir::ids::ModuleId,
    ) -> Result<CallableFacts, CompilerError> {
        let mut facts = self.summary_facts(summary, None)?;
        let sources = self
            .view
            .checked
            .effects
            .test_sources
            .get(index)
            .ok_or_else(|| {
                self.request
                    .control()
                    .stop_error(CompilerError::Invalidated)
            })?;
        facts.sources = self.source_facts(sources.iter(), module)?;
        Ok(facts)
    }

    fn authority_declaration(
        &mut self,
        id: FnId,
    ) -> Result<crate::authority::ManifestDeclaration, CompilerError> {
        let meter = self.request.control();
        let info = self
            .view
            .checked
            .world
            .fns
            .get(id.0 as usize)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let index = self
            .view
            .index_of_module(info.module)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let declared_at = self.locate(index, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(crate::authority::ManifestDeclaration {
            module: copy_prepaid_text(meter, &self.view.checked.world.module(info.module).name)?,
            name: copy_prepaid_text(meter, &info.name)?,
            declared_at,
            callable: self.function_facts(id)?,
        })
    }

    fn in_public_api(&self, index: usize) -> Result<bool, CompilerError> {
        let world = &self.view.checked.world;
        let id = FnId(u32::try_from(index).map_err(|_| self.meter().overflow_error())?);
        Ok(world.exported_function(id) && is_program_fn(world, id))
    }

    fn authority_requirements(
        &self,
        ground: &EffectSet,
        tests: bool,
    ) -> Result<Vec<crate::authority::Requirement>, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        let canonical = world.effects.canonical_in(meter, ground)?;
        let mut rows = Vec::new();
        let mut capacity = 0;
        for id in canonical.iter() {
            meter.work(1)?;
            let mut reached_by: Vec<String> = Vec::new();
            let mut reached_capacity = 0;
            let count = if tests {
                world.tests.len()
            } else {
                world.fns.len()
            };
            for index in 0..count {
                meter.work(1)?;
                if !tests && !self.in_public_api(index)? {
                    continue;
                }
                let found = if tests {
                    self.view.checked.effects.tests.get(index)
                } else {
                    self.view.checked.effects.fns.get(index)
                }
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let mut reached = false;
                for effect in found.ground.iter() {
                    meter.work(1)?;
                    if world.effects.covers_in(meter, id, effect)? {
                        reached = true;
                        break;
                    }
                }
                if !reached {
                    continue;
                }
                let name = if tests {
                    format_prepaid_text(
                        meter,
                        format_args!("test \"{}\"", world.tests[index].name),
                    )?
                } else {
                    let info = &world.fns[index];
                    format_prepaid_text(
                        meter,
                        format_args!("{}.{}", world.module(info.module).name, info.name),
                    )?
                };
                let mut duplicate = false;
                for existing in &reached_by {
                    meter.work(1)?;
                    if text_eq(meter, existing, &name)? {
                        duplicate = true;
                        break;
                    }
                }
                if duplicate {
                    retire_text(meter, &name)?;
                } else {
                    push_node(meter, &mut reached_by, &mut reached_capacity, name)?;
                }
            }
            let mut key_bytes = 0;
            for name in &reached_by {
                meter.work(1)?;
                add_len(meter, &mut key_bytes, name.len())?;
            }
            meter.sort(u64_len(meter, reached_by.len())?, key_bytes)?;
            reached_by.sort();
            let path = world.effects.path(id);
            meter.work(u64_len(meter, path.len())?)?;
            admit_aggregate_owner(meter)?;
            let row = crate::authority::Requirement {
                effect: copy_prepaid_text(meter, path)?,
                full_authority: crate::authority::is_full_authority(path),
                ambient: crate::authority::is_ambient(path),
                reached_by,
            };
            push_admitting_shell(meter, &mut rows, &mut capacity, row)?;
        }
        canonical.retire_in(meter)?;
        let mut bytes = 0;
        for row in &rows {
            meter.work(1)?;
            add_len(meter, &mut bytes, row.effect.len())?;
        }
        meter.sort(u64_len(meter, rows.len())?, bytes)?;
        rows.sort_by(|left, right| left.effect.cmp(&right.effect));
        Ok(rows)
    }
}

fn is_program_fn(world: &World, id: FnId) -> bool {
    !world.is_standard_module(world.fn_info(id).module) && !world.is_derived(id)
}

fn reaches_opaque(summary: &crate::check::effects::FnEffects) -> bool {
    summary
        .evidence
        .iter()
        .any(|entry| entry.class == EvidenceClass::OpaqueNative)
}
