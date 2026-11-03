use crate::ast;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerProfile, CompilerRequest, CompilerUsage,
};

use super::{Checked, check_program_with_prelude};

pub(super) fn check(
    modules: &[(String, &ast::Module)],
    entry: usize,
    profile: CompilerProfile,
) -> Result<Checked, CompilerError> {
    let request = CompilerRequest::new(profile);
    admit(request.control(), modules)?;
    let db = crate::RootDatabase::default();
    let role = crate::db::AnalysisRole {
        root: crate::project::file_key_arc_with_request(&request, "<ast-check>")?,
        purpose: crate::db::AnalysisPurpose::Check,
    };
    let prelude =
        db.with_database(|db| crate::project::prelude_with_request(&request, db, &role))?;
    request.poll()?;
    let ready = check_program_with_prelude(request.control(), modules, entry, prelude.ast())?
        .prepare_publish(request.control(), request.control().poll())?;
    request.try_publish()?;
    Ok(ready.publish())
}

fn admit(
    control: &CompilerControl,
    modules: &[(String, &ast::Module)],
) -> Result<(), CompilerError> {
    control.charge(CompilerUsage {
        program_targets: 1,
        ..CompilerUsage::default()
    })?;
    let mut import_edges = 0u64;
    // Supplied AST slots have no source identities and remain distinct by ordinal.
    for (_, module) in modules {
        control.charge(CompilerUsage {
            modules: 1,
            work: 1,
            ..CompilerUsage::default()
        })?;
        for item in &module.items {
            control.charge_work(1)?;
            if matches!(item, ast::Item::Import(_)) {
                import_edges = import_edges
                    .checked_add(1)
                    .ok_or_else(|| control.overflow_error())?;
                control.check_import_edges(import_edges)?;
            }
        }
    }
    control.poll()
}

#[cfg(test)]
mod tests;
