use wizhost::portable::{self, BuildError};
use wizir::code::Program;
use wizir::ids::MainAbi;
use wizrt::Image;

use crate::check::Checked;
use crate::check::types::Ty;
use crate::check::world::FnInfo;
use crate::interp::ModuleUnit;

pub fn build(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Vec<u8>, BuildError> {
    wizrt::encode(&lower(checked, units)?).map_err(BuildError::Encoding)
}

pub fn lower(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Image, BuildError> {
    let entry_fn = checked.main_entry().ok_or(BuildError::MissingMain)?;
    if entry_fn.abi == MainAbi::RootCaps {
        return Err(BuildError::UnsupportedEntryCapability);
    }
    let program = crate::vm::compile(checked, units).map_err(BuildError::Preparation)?;
    let (_, reachable) = portable::entry(&program)?;
    refuse_domains(checked, units, &program, &reachable)?;
    portable::lower(&program)
}

/// The refusal by name of a function computing outside portable v1's domains, before lowering narrows it.
fn refuse_domains(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    program: &Program,
    reachable: &[usize],
) -> Result<(), BuildError> {
    for (function, body) in program.fns.iter().enumerate() {
        if !reachable.contains(&(body.0 as usize)) {
            continue;
        }
        let info = checked_function(checked, program, function)?;
        let Some(unit) = (info.module.0 as usize)
            .checked_sub(wizir::language::std_modules())
            .and_then(|index| units.get(index))
        else {
            continue;
        };
        let tables = checked.tables(info.module);
        let roots = info.params.iter().filter_map(|param| param.default);
        let mut found = None;
        for expr in unit.ast.expressions_under(roots.chain([info.body])) {
            let Some(ty) = tables.expr_tys.get(&expr) else {
                continue;
            };
            let span = unit.ast.expr(expr).span;
            let Some(domain) = uncarried_domain(ty) else {
                continue;
            };
            let position = (span.start, span.end, expr.0);
            if found.is_none_or(|(earliest, _)| position < earliest) {
                found = Some((position, domain));
            }
        }
        if let Some((_, domain)) = found {
            let name = &program.bodies[body.0 as usize].name;
            return Err(BuildError::UnsupportedDomain {
                body: name.clone(),
                domain,
            });
        }
    }
    Ok(())
}

fn uncarried_domain(ty: &Ty) -> Option<&'static str> {
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Fixed(kind) => return Some(kind.name()),
            Ty::Raw(kind) => return Some(kind.name()),
            Ty::Bytes => return Some("Bytes"),
            _ => pending.extend(ty.children()),
        }
    }
    None
}

/// The checked function a program's function was lowered from.
fn checked_function<'checked>(
    checked: &'checked Checked,
    program: &Program,
    function: usize,
) -> Result<&'checked FnInfo, BuildError> {
    let lowered = program
        .world
        .fns
        .get(function)
        .ok_or(BuildError::InvalidCompilerProgram(
            "function signature is out of bounds",
        ))?;
    let world = checked.world();
    Ok(world.fn_info(world.fn_id(lowered.module, lowered.site)))
}
