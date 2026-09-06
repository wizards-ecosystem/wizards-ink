use std::sync::Mutex;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::PRELUDE;

use super::{Db, SourceFile, operation};

const PRELUDE_SOURCE: &str = include_str!("../prelude.wzi");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct ModuleOrigin {
    prelude: bool,
}

#[salsa::input]
pub struct ModuleFile {
    #[returns(copy)]
    pub source: SourceFile,
    #[returns(ref)]
    pub name: String,
    #[default]
    #[returns(copy)]
    origin: ModuleOrigin,
}

pub(super) struct ModuleView<'db> {
    pub(super) name: &'db str,
    pub(super) path: &'db str,
    pub(super) text: &'db str,
    pub(super) is_prelude: bool,
}

pub(super) fn module_view<'db>(
    request: &CompilerRequest,
    db: &'db dyn Db,
    module: ModuleFile,
) -> Result<ModuleView<'db>, CompilerError> {
    let source = module.source(db);
    let name = module.name(db);
    let origin = module.origin(db);
    let path = source.path(db);
    let text = source.text(db);
    request.poll()?;
    if origin.prelude && (name != PRELUDE || path != PRELUDE || text != PRELUDE_SOURCE) {
        return Err(request.control().stop_error(CompilerError::Invalidated));
    }
    request.poll()?;
    Ok(ModuleView {
        name,
        path,
        text,
        is_prelude: origin.prelude,
    })
}

#[derive(Default)]
#[doc(hidden)]
pub struct ImplicitPrelude {
    input: Mutex<Option<ModuleFile>>,
}

impl ImplicitPrelude {
    pub(crate) fn get(
        &self,
        request: &CompilerRequest,
        db: &dyn Db,
    ) -> Result<ModuleFile, CompilerError> {
        operation::require_detached(request)?;
        let source = PRELUDE_SOURCE;
        request.admit_module(PRELUDE, source, PRELUDE, true)?;
        let mut input = self.input.lock().expect("implicit prelude input poisoned");
        if let Some(input) = *input {
            module_view(request, db, input)?;
            return Ok(input);
        }
        let path = registered_text(request, PRELUDE)?;
        let name = registered_text(request, PRELUDE)?;
        let text = registered_text(request, source)?;
        request.poll()?;
        let file = SourceFile::new(db, path, text);
        let module = ModuleFile::builder(file, name)
            .origin(ModuleOrigin { prelude: true })
            .new(db);
        *input = Some(module);
        request.poll()?;
        Ok(module)
    }
}

#[cfg(test)]
mod tests;

fn registered_text(request: &CompilerRequest, text: &str) -> Result<String, CompilerError> {
    request.poll()?;
    let mut value = String::new();
    value.try_reserve_exact(text.len()).map_err(|_| {
        request
            .control()
            .stop_error(CompilerError::AllocationFailed)
    })?;
    value.push_str(text);
    request.poll()?;
    Ok(value)
}
