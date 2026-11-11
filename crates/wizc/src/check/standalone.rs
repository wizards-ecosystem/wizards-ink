use crate::ast;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest, CompilerUsage};
use crate::project::{self, ModuleImports, ProgramModule};

use super::{Checked, check_program_with_prelude};

pub(super) fn check(
    modules: &[(String, &ast::Module)],
    entry: usize,
    profile: CompilerProfile,
) -> Result<Checked, CompilerError> {
    let request = CompilerRequest::new(profile);
    let db = crate::RootDatabase::default();
    let role = crate::db::AnalysisRole {
        root: crate::project::file_key_arc_with_request(&request, "<ast-check>")?,
        purpose: crate::db::AnalysisPurpose::Check,
    };
    let prelude =
        db.with_database(|db| crate::project::prelude_with_request(&request, db, &role))?;
    admit(&request, modules, entry, prelude.ast())?;
    request.poll()?;
    let ready = check_program_with_prelude(request.control(), modules, entry, prelude.ast())?
        .prepare_publish(request.control(), request.control().poll())?;
    request.try_publish()?;
    Ok(ready.publish())
}

fn admit(
    request: &CompilerRequest,
    modules: &[(String, &ast::Module)],
    entry: usize,
    prelude: &ast::Module,
) -> Result<(), CompilerError> {
    let control = request.control();
    control.charge(CompilerUsage {
        program_targets: 1,
        ..CompilerUsage::default()
    })?;
    // Supplied AST slots have no source identities and remain distinct by ordinal.
    project::count_in_program_order(
        request,
        modules.len() + 1,
        entry,
        |index| {
            Ok(match modules.get(index) {
                Some((name, _)) => ProgramModule {
                    name: name.as_str(),
                    standard: false,
                },
                None => ProgramModule {
                    name: project::PRELUDE,
                    standard: true,
                },
            })
        },
        |index| {
            let module = modules.get(index).map_or(prelude, |(_, module)| *module);
            control.charge_work(1)?;
            let mut edges = 0u64;
            for item in &module.items {
                control.charge_work(1)?;
                if matches!(item, ast::Item::Import(_)) {
                    edges = edges
                        .checked_add(1)
                        .ok_or_else(|| control.overflow_error())?;
                }
            }
            let owner = modules
                .get(index)
                .map_or("", |(name, _)| crate::package::owner_of(name));
            ModuleImports::of(request, module, owner, None, edges, index >= modules.len())
        },
    )?;
    control.poll()
}

#[cfg(test)]
mod tests;
