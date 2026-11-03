use crate::ast;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerProfile, CompilerRequest, CompilerUsage, ProgramSize,
};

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
    admit(request.control(), modules, prelude.ast())?;
    request.poll()?;
    let ready = check_program_with_prelude(request.control(), modules, entry, prelude.ast())?
        .prepare_publish(request.control(), request.control().poll())?;
    request.try_publish()?;
    Ok(ready.publish())
}

fn admit(
    control: &CompilerControl,
    modules: &[(String, &ast::Module)],
    prelude: &ast::Module,
) -> Result<(), CompilerError> {
    control.charge(CompilerUsage {
        program_targets: 1,
        ..CompilerUsage::default()
    })?;
    let mut size = ProgramSize::default();
    // Supplied AST slots have no source identities and remain distinct by ordinal.
    for module in modules.iter().map(|(_, module)| *module).chain([prelude]) {
        size.count_module(control)?;
        control.charge_work(1)?;
        for item in &module.items {
            control.charge_work(1)?;
            if matches!(item, ast::Item::Import(_)) {
                size.count_import_edges(control, 1)?;
            }
        }
    }
    control.poll()
}

#[cfg(test)]
mod tests;
