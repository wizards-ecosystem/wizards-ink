use wizc::api::{RetainedInputUsage, Session};
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};

use super::answers::{QueryError, request_error};
use super::{OpenProgram, ProgramTarget};

#[derive(Clone, Copy)]
pub(super) struct ServiceLimits {
    pub(super) programs: u64,
    pub(super) program_modules: u64,
    pub(super) program_text_bytes: u64,
    pub(super) buffers: u64,
    pub(super) buffer_text_bytes: u64,
}

impl ServiceLimits {
    pub(super) const V1: Self = Self {
        programs: 128,
        program_modules: 4_096,
        program_text_bytes: 256 * 1_048_576,
        buffers: 4_096,
        buffer_text_bytes: 256 * 1_048_576,
    };

    pub(super) fn admit(
        self,
        request: &CompilerRequest,
        programs: impl IntoIterator<Item = Result<RetainedInputUsage, CompilerError>>,
        target_text_bytes: u64,
        buffers: &[(String, String)],
    ) -> Result<(), QueryError> {
        let usage = ResidentUsage::measure(request, programs, target_text_bytes, buffers)?;
        for (name, used, limit) in [
            ("program targets", usage.programs, self.programs),
            (
                "program modules",
                usage.program_modules,
                self.program_modules,
            ),
            (
                "program text bytes",
                usage.program_text_bytes,
                self.program_text_bytes,
            ),
            ("buffers", usage.buffers, self.buffers),
            (
                "buffer text bytes",
                usage.buffer_text_bytes,
                self.buffer_text_bytes,
            ),
        ] {
            request.work(1)?;
            if used > limit {
                return Err(request_error(
                    request,
                    format_args!(
                        "resident service state exceeds the {limit} {name} limit; close a document or restart the service"
                    ),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) struct ResidentUsage {
    pub(super) programs: u64,
    pub(super) program_modules: u64,
    pub(super) program_text_bytes: u64,
    pub(super) buffers: u64,
    pub(super) buffer_text_bytes: u64,
}

impl ResidentUsage {
    pub(super) fn measure(
        request: &CompilerRequest,
        programs: impl IntoIterator<Item = Result<RetainedInputUsage, CompilerError>>,
        target_text_bytes: u64,
        buffers: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        let mut usage = Self::default();
        for program in programs {
            request.work(1)?;
            let program = program?;
            usage.programs = checked_resident_add(request, usage.programs, 1)?;
            usage.program_modules =
                checked_resident_add(request, usage.program_modules, program.module_occurrences)?;
            usage.program_text_bytes =
                checked_resident_add(request, usage.program_text_bytes, program.text_bytes)?;
        }
        usage.program_text_bytes =
            checked_resident_add(request, usage.program_text_bytes, target_text_bytes)?;
        for (file, source) in buffers {
            request.work(1)?;
            usage.buffers = checked_resident_add(request, usage.buffers, 1)?;
            for text in [file, source] {
                request.work(1)?;
                usage.buffer_text_bytes = checked_resident_add(
                    request,
                    usage.buffer_text_bytes,
                    resident_text_bytes(request, text)?,
                )?;
            }
        }
        request.poll()?;
        Ok(usage)
    }
}

fn resident_text_bytes(request: &CompilerRequest, text: &str) -> Result<u64, CompilerError> {
    u64::try_from(text.len()).map_err(|_| request.fail(CompilerError::AllocationFailed))
}

fn checked_resident_add(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

pub(super) fn resident_target_text_bytes<'targets>(
    request: &CompilerRequest,
    targets: impl IntoIterator<Item = &'targets ProgramTarget>,
) -> Result<u64, CompilerError> {
    let mut bytes = 0;
    for target in targets {
        request.work(1)?;
        let length = match target {
            ProgramTarget::File(path) | ProgramTarget::Project(path) => {
                path.as_os_str().as_encoded_bytes().len()
            }
            ProgramTarget::Virtual(file) => file.len(),
        };
        bytes = checked_resident_add(
            request,
            bytes,
            u64::try_from(length).map_err(|_| request.fail(CompilerError::AllocationFailed))?,
        )?;
    }
    Ok(bytes)
}

pub(super) fn add_retirement_work(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn scalar_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
}

pub(super) fn charge_program_membership_retirement_walk(
    request: &CompilerRequest,
    retained: &[bool],
) -> Result<(), CompilerError> {
    request.work(1)?;
    for _ in retained {
        request.work(1)?;
    }
    Ok(())
}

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
            charge_program_membership_retirement_walk(request, &retained)?;
        }
        drop(retained);
        return Err(error);
    }
    Ok(retained)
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
    let required = target
        .len()
        .checked_add(values.len())
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
    request.reserve_vec(target, capacity, required)?;
    let transfer =
        u64::try_from(values.len()).map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    let source_shell = u64::from(!values.is_empty());
    request.work(
        transfer
            .checked_add(source_shell)
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?,
    )?;
    target.extend(values);
    request.poll()
}

pub(super) fn option_scalar_retirement_work(
    request: &CompilerRequest,
    present: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    if present {
        add_retirement_work(request, 1, scalar_retirement_work(request)?)
    } else {
        Ok(1)
    }
}

pub(super) fn service_base_retirement_work(
    request: &CompilerRequest,
    current: bool,
    confined: bool,
) -> Result<u64, CompilerError> {
    let mut work = 3;
    work = add_retirement_work(request, work, 1 + u64::from(current))?;
    add_retirement_work(request, work, 1 + u64::from(confined))
}

pub(super) fn program_target_retirement_work(
    request: &CompilerRequest,
) -> Result<u64, CompilerError> {
    request.work(2)?;
    Ok(2)
}

pub(super) fn open_program_retirement_work(
    request: &CompilerRequest,
    program: &OpenProgram,
) -> Result<u64, CompilerError> {
    open_program_parts_retirement_work(request, &program.target, &program.session)
}

fn open_program_parts_retirement_work(
    request: &CompilerRequest,
    _target: &ProgramTarget,
    session: &Session,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let work = add_retirement_work(request, 1, program_target_retirement_work(request)?)?;
    add_retirement_work(
        request,
        work,
        session.retirement_work_with_request(request)?,
    )
}

pub(super) fn open_program_after_target_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    add_retirement_work(request, 1, session.retirement_work_with_request(request)?)
}
