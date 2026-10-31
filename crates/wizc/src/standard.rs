//! The standard sources compiled into the compiler: the prelude and the
//! standard modules written in Wizzy. Each one is loaded through the ordinary
//! source boundary, so it is analyzed, budgeted, cancelled and checked like a
//! file ([docs/design/compiler-architecture.md]).

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, text_eq};
use crate::project::PRELUDE;

pub(crate) static PRELUDE_SOURCE: StandardSource = StandardSource {
    name: PRELUDE,
    path: PRELUDE,
    text: include_str!("prelude.wzi"),
};

pub(crate) static JSON: StandardSource = StandardSource {
    name: "std.json",
    path: "<std.json>",
    text: include_str!("standard/json.wzi"),
};

static SOURCES: [&StandardSource; 2] = [&PRELUDE_SOURCE, &JSON];

#[derive(Debug)]
pub(crate) struct StandardSource {
    /// The module's name, which an import writes after `std.` for a standard
    /// module: `std.json`.
    pub(crate) name: &'static str,
    /// The path its diagnostics name.
    pub(crate) path: &'static str,
    pub(crate) text: &'static str,
}

/// The standard source named `name`.
pub(crate) fn named(
    budget: &(impl Budget + ?Sized),
    name: &str,
) -> Result<Option<&'static StandardSource>, CompilerError> {
    for source in &SOURCES {
        if text_eq(budget, source.name, name)? {
            return Ok(Some(source));
        }
    }
    Ok(None)
}

/// The standard module `import std.<module>` names, when it is written in
/// Wizzy rather than built into the compiler.
pub(crate) fn imported(
    budget: &(impl Budget + ?Sized),
    module: &str,
) -> Result<Option<&'static StandardSource>, CompilerError> {
    for source in &SOURCES {
        let Some(own) = source.name.strip_prefix("std.") else {
            continue;
        };
        if text_eq(budget, own, module)? {
            return Ok(Some(source));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
