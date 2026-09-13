use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::Lowered;

pub fn lower(source: &str) -> Result<Arc<Lowered>, CompilerError> {
    crate::db::single_source(source, |request, db, file| request.lower_source(db, file))
}

pub fn lower_with_request(
    request: &CompilerRequest,
    source: &str,
) -> Result<Arc<Lowered>, CompilerError> {
    crate::db::single_source_with_request(request, source, |request, db, file| {
        request.lower_source(db, file)
    })
}
