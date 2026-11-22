//! The standard sources compiled into the compiler: the prelude and the standard modules written in Wizzy.
//! Each is loaded through the ordinary source boundary, and so checked like a file ([docs/design/compiler-architecture.md]).

use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::text_eq;
use crate::project::PRELUDE;

pub(super) static PRELUDE_SOURCE: StandardSource = StandardSource {
    name: PRELUDE,
    path: PRELUDE,
    text: include_str!("prelude.wzi"),
};

pub(super) static JSON: StandardSource = StandardSource {
    name: "std.json",
    path: "<std.json>",
    text: include_str!("standard/json.wzi"),
};

pub(super) static CRYPTO: StandardSource = StandardSource {
    name: "std.crypto",
    path: "<std.crypto>",
    text: include_str!("standard/crypto.wzi"),
};

pub(super) static HTTP: StandardSource = StandardSource {
    name: "std.http",
    path: "<std.http>",
    text: include_str!("standard/http.wzi"),
};

pub(super) static DATE: StandardSource = StandardSource {
    name: "std.date",
    path: "<std.date>",
    text: include_str!("standard/date.wzi"),
};

pub(super) static UNICODE: StandardSource = StandardSource {
    name: "std.unicode",
    path: "<std.unicode>",
    text: include_str!("standard/unicode.wzi"),
};

pub(super) static MATH: StandardSource = StandardSource {
    name: "std.math",
    path: "<std.math>",
    text: include_str!("standard/math.wzi"),
};

pub(super) const MODULE_COUNT: usize = 6;

/// The standard modules written in Wizzy, in the order every per-module table follows.
pub(super) static MODULES: [&StandardSource; MODULE_COUNT] =
    [&JSON, &CRYPTO, &HTTP, &DATE, &UNICODE, &MATH];

#[derive(Debug)]
pub(super) struct StandardSource {
    /// The module's name, which an import writes after `std.` for a standard module: `std.json`.
    pub(super) name: &'static str,
    /// The path its diagnostics name.
    pub(super) path: &'static str,
    pub(super) text: &'static str,
}

impl StandardSource {
    /// What an import writes after `std.` to name the module.
    pub(super) fn imported_name(&self) -> &'static str {
        self.name.strip_prefix("std.").unwrap_or(self.name)
    }
}

pub(super) fn named(
    budget: &(impl Budget + ?Sized),
    name: &str,
) -> Result<Option<&'static StandardSource>, CompilerError> {
    for source in std::iter::once(&PRELUDE_SOURCE).chain(MODULES) {
        if text_eq(budget, source.name, name)? {
            return Ok(Some(source));
        }
    }
    Ok(None)
}

/// The standard module `import std.<module>` names, when it is written in Wizzy.
pub(super) fn imported(
    budget: &(impl Budget + ?Sized),
    module: &str,
) -> Result<Option<&'static StandardSource>, CompilerError> {
    for source in MODULES {
        if text_eq(budget, source.imported_name(), module)? {
            return Ok(Some(source));
        }
    }
    Ok(None)
}
