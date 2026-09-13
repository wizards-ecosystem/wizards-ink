use wizc::compiler_control::{CompilerError, CompilerRequest};

pub(crate) fn admit_scalar_collection_owner(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.work(1)
}

pub(crate) fn admit_scalar_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}

pub(crate) fn retire_scalar_owner(request: &CompilerRequest) -> Result<(), CompilerError> {
    request.work(1)
}
