use std::sync::Arc;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::db::{Db, SourceFile};
use crate::level::Level;

use super::Lowered;

pub fn lower(source: &str, level: Level) -> Result<Arc<Lowered>, CompilerError> {
    crate::db::single_source(source, level, |request, db, file| {
        lowered_answer(request, db, file)
    })
}

pub fn lower_with_request(
    request: &CompilerRequest,
    source: &str,
    level: Level,
) -> Result<Arc<Lowered>, CompilerError> {
    crate::db::single_source_with_request(request, source, level, |request, db, file| {
        lowered_answer(request, db, file)
    })
}

/// A lowering given as the answer is made as a speculation and charged for the diagnostics it holds, whatever
/// its phases made on the way.
fn lowered_answer(
    request: &CompilerRequest,
    db: &dyn Db,
    file: SourceFile,
) -> Result<Arc<Lowered>, CompilerError> {
    let meter = request.control();
    let lowered = meter.speculate(|| request.lower_source(db, file))?;
    crate::syntax::charge_answer(meter, lowered.diagnostics.len())?;
    Ok(lowered)
}
