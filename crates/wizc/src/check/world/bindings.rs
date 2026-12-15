use crate::ast::{self, ClauseWord, ForeignDef, ForeignKind};
use crate::check::infer::TableStorage;
use crate::check::types::Ty;
use crate::check::types::materialize::{Controlled, Materializer};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::diagnostics::Diagnostic;
use wizir::ids::{EnumId, ModuleId};

use super::policy::{DeclarationPolicy, with_diagnostic_batch};
use super::{TypeDef, ValueDef, World};

const CODE: &str = "foreign-clause-name";

impl World {
    /// The `twin` and `error` words of each binding a module declares, whose contract holds, name what its
    /// wrappers reach, whether or not a function of the binding reaches it yet.
    pub(in crate::check) fn check_binding_names_in(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        let meter = Controlled(budget);
        with_diagnostic_batch(&meter, diagnostics, storage, |staged| {
            for wrapper in &module.wrappers {
                meter.work(1)?;
                let ast::Item::Foreign(def) = &module.items[wrapper.declaration as usize] else {
                    continue;
                };
                if def.kind != ForeignKind::Binding {
                    continue;
                }
                if let Some(twin) = header_word(def, "twin")
                    && twin.text != "none"
                {
                    self.check_twin(&meter, staged, module_id, twin)?;
                }
                if let Some(error) = header_word(def, "error") {
                    self.check_error(&meter, staged, (module_id, module, def), error)?;
                }
            }
            meter.poll()
        })
    }

    fn check_twin<M: DeclarationPolicy>(
        &self,
        meter: &M,
        staged: &mut M::DiagnosticStaging,
        module_id: ModuleId,
        twin: &ClauseWord,
    ) -> Result<(), M::Error> {
        meter.work(twin.text.len())?;
        let here = self.module(module_id);
        if here.imports.contains_key(&twin.text) || here.marked_imports.contains(&twin.text) {
            return Ok(());
        }
        meter.staged_diagnostic(
            staged,
            CODE,
            twin.span,
            format_args!(
                "`{}` names no module this module imports, and the `twin` clause names the module that answers for the library under simulation, or is `none`",
                twin.text
            ),
        )
    }

    fn check_error<M: DeclarationPolicy>(
        &self,
        meter: &M,
        staged: &mut M::DiagnosticStaging,
        (module_id, module, def): (ModuleId, &ast::Module, &ForeignDef),
        error: &ClauseWord,
    ) -> Result<(), M::Error> {
        meter.work(error.text.len())?;
        let here = self.module(module_id);
        let name = &error.text;
        if here.marked_imports.contains(name) {
            return Ok(());
        }
        let id = match here.types.get(name) {
            None => {
                return meter.staged_diagnostic(
                    staged,
                    CODE,
                    error.span,
                    format_args!(
                        "`{name}` names no enum this module declares or imports, and the `error` clause names the enum a native error code becomes"
                    ),
                );
            }
            Some(TypeDef::Struct(id)) => {
                let kind = if self.struct_info(*id).resource {
                    "resource"
                } else {
                    "struct"
                };
                return meter.staged_diagnostic(
                    staged,
                    CODE,
                    error.span,
                    format_args!(
                        "`{name}` is a {kind}, not an enum, and the `error` clause names the enum a native error code becomes"
                    ),
                );
            }
            Some(TypeDef::Enum(id)) if self.enum_info(*id).generics > 0 => {
                return meter.staged_diagnostic(
                    staged,
                    CODE,
                    error.span,
                    format_args!(
                        "`{name}` takes type parameters, and the `error` clause names one enum a native error code becomes"
                    ),
                );
            }
            Some(TypeDef::Enum(id)) => *id,
        };
        for item in module.written_items() {
            meter.work(2)?;
            if let ast::Item::Import(import) = item {
                meter.work(import.path.len())?;
            }
        }
        let path = crate::foreign::binding::from_code(module, def);
        meter.work(path.len())?;
        if self.makes(meter, module_id, &path, id)? {
            return Ok(());
        }
        meter.staged_diagnostic(
            staged,
            CODE,
            error.span,
            format_args!(
                "`{name}` needs `{}(code: Int64) -> {name}` to make one from a native error code, and this module reaches no such function",
                path.join(".")
            ),
        )
    }

    /// Whether the function the wrappers call at `path` from `module_id` takes an `Int64` and returns the enum.
    fn makes<M: DeclarationPolicy>(
        &self,
        meter: &M,
        module_id: ModuleId,
        path: &[String],
        error: EnumId,
    ) -> Result<bool, M::Error> {
        let (owner, name) = match path {
            [name] => (module_id, name),
            [qualifier, name] => {
                meter.work(qualifier.len())?;
                let Some(owner) = self.module(module_id).imports.get(qualifier) else {
                    return Ok(false);
                };
                (*owner, name)
            }
            _ => return Ok(false),
        };
        if owner != self.enum_info(error).module {
            return Ok(false);
        }
        meter.work(name.len())?;
        let candidates = self
            .module(owner)
            .values
            .get(name)
            .map(ValueDef::fns)
            .unwrap_or_default();
        for &id in candidates {
            meter.work(1)?;
            let info = self.fn_info(id);
            if info.public
                && info.generics == 0
                && matches!(info.params.as_slice(), [param] if !param.inout && !param.read && matches!(param.ty, Ty::Int))
                && matches!(&info.return_type, Ty::Enum(found, args) if *found == error && args.is_empty())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The word of a header clause written as one word; any other shape is the contract's to refuse.
fn header_word<'def>(def: &'def ForeignDef, key: &str) -> Option<&'def ClauseWord> {
    match def
        .clauses
        .iter()
        .find(|clause| clause.key.text == key)?
        .words
        .as_slice()
    {
        [word] if !word.string && !word.text.is_empty() => Some(word),
        _ => None,
    }
}
