use crate::ast;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{admit_collection_shell, finish_collection};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest, CompilerUsage};
use crate::project::{self, ProgramModule};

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
    admit_collection_shell(control)?;
    let mut program = Vec::new();
    let mut capacity = 0;
    // Supplied AST slots have no source identities and remain distinct by ordinal.
    let counted = (|| {
        control.reserve_vec(&mut program, &mut capacity, modules.len() + 1)?;
        for (name, _) in modules {
            control.charge_work(1)?;
            program.push(ProgramModule {
                name: name.as_str(),
                standard: false,
            });
        }
        program.push(ProgramModule {
            name: project::PRELUDE,
            standard: true,
        });
        project::count_in_program_order(request, &program, entry, |index| {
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
            let imports = if index < modules.len() {
                project::local_imports(request, module)?
            } else {
                Vec::new()
            };
            Ok((edges, imports))
        })
    })();
    let counted = finish_collection(control, program, capacity != 0, counted, |meter, _| {
        meter.work(1)
    });
    counted?;
    control.poll()
}

#[cfg(test)]
mod tests;
