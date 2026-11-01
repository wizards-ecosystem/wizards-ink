use wizc::api::Session;
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{
    admit_scalar_collection_owner, admit_scalar_owner, charge_collection_retirement_walk,
    checked_capacity, checked_sum, request_size, scalar_retirement_work,
};

use super::OpenProgram;

pub(super) fn collect_program_membership_with_request(
    request: &CompilerRequest,
    count: usize,
    mut keep: impl FnMut(usize) -> Result<bool, CompilerError>,
) -> Result<Vec<bool>, CompilerError> {
    admit_scalar_collection_owner(request)?;
    let mut retained = Vec::new();
    let mut capacity = 0;
    let collected = (|| -> Result<(), CompilerError> {
        for index in 0..count {
            request.work(1)?;
            let keep = keep(index)?;
            admit_scalar_owner(request)?;
            request.push_vec(&mut retained, &mut capacity, keep)?;
        }
        Ok(())
    })();
    if let Err(error) = collected {
        if request.poll().is_ok() {
            charge_collection_retirement_walk(request, retained.len())?;
        }
        drop(retained);
        return Err(error);
    }
    Ok(retained)
}

pub(super) fn dropped_programs_retirement_work(
    request: &CompilerRequest,
    programs: &[OpenProgram],
    retained: &[bool],
) -> Result<u64, CompilerError> {
    let mut work = 0;
    for (program, keep) in programs.iter().zip(retained) {
        request.work(1)?;
        if !keep {
            work = checked_sum(
                request,
                work,
                open_program_retirement_work(request, program)?,
            )?;
        }
    }
    Ok(work)
}

pub(super) fn append_transferred_values<T>(
    request: &CompilerRequest,
    target: &mut Vec<T>,
    capacity: &mut u64,
    values: Vec<T>,
) -> Result<(), CompilerError> {
    if target.is_empty() && !values.is_empty() {
        admit_scalar_collection_owner(request)?;
    }
    let required = checked_capacity(request, target.len(), values.len())?;
    request.reserve_vec(target, capacity, required)?;
    let transfer = request_size(request, values.len())?;
    let source_shell = u64::from(!values.is_empty());
    request.work(checked_sum(request, transfer, source_shell)?)?;
    target.extend(values);
    request.poll()
}

pub(super) fn charge_option_scalar_retirement(
    request: &CompilerRequest,
    present: bool,
) -> Result<(), CompilerError> {
    request.work(1)?;
    if present {
        scalar_retirement_work(request)?;
    }
    Ok(())
}

pub(super) fn service_base_retirement_work(
    request: &CompilerRequest,
    current: bool,
    confined: bool,
) -> Result<u64, CompilerError> {
    let mut work = 3;
    work = checked_sum(request, work, 1 + u64::from(current))?;
    checked_sum(request, work, 1 + u64::from(confined))
}

pub(super) fn open_program_retirement_work(
    request: &CompilerRequest,
    program: &OpenProgram,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let work = checked_sum(request, 1, program_target_retirement_work(request)?)?;
    checked_sum(
        request,
        work,
        program.session.retirement_work_with_request(request)?,
    )
}

pub(super) fn program_target_retirement_work(
    request: &CompilerRequest,
) -> Result<u64, CompilerError> {
    request.work(2)?;
    Ok(2)
}

pub(super) fn open_program_after_target_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    checked_sum(request, 1, session.retirement_work_with_request(request)?)
}
