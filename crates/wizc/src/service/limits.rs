use crate::api::RetainedInputUsage;
use crate::compiler_control::{CompilerError, CompilerRequest};

use crate::admission::{checked_sum, request_size};

use super::ProgramTarget;
use super::answers::{QueryError, request_error};

#[derive(Clone, Copy, Debug)]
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
            usage.programs = checked_sum(request, usage.programs, 1)?;
            usage.program_modules =
                checked_sum(request, usage.program_modules, program.module_occurrences)?;
            usage.program_text_bytes =
                checked_sum(request, usage.program_text_bytes, program.text_bytes)?;
        }
        usage.program_text_bytes =
            checked_sum(request, usage.program_text_bytes, target_text_bytes)?;
        for (file, source) in buffers {
            request.work(1)?;
            usage.buffers = checked_sum(request, usage.buffers, 1)?;
            for text in [file, source] {
                request.work(1)?;
                usage.buffer_text_bytes = checked_sum(
                    request,
                    usage.buffer_text_bytes,
                    request_size(request, text.len())?,
                )?;
            }
        }
        request.poll()?;
        Ok(usage)
    }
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
        bytes = checked_sum(request, bytes, request_size(request, length)?)?;
    }
    Ok(bytes)
}
