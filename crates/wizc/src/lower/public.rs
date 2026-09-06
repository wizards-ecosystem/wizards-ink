use std::sync::Arc;

use crate::compiler_control::CompilerError;

use super::Lowered;

pub fn lower(source: &str) -> Result<Arc<Lowered>, CompilerError> {
    crate::db::single_source(source, |request, db, file| request.lower_source(db, file))
}
