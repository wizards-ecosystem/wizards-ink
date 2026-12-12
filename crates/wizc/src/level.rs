use std::fmt;

use crate::diagnostics::TextEdit;
use crate::syntax::lexer::{Lexed, after_selector};
use crate::syntax::token::TokenKind;
use wizir::span::Span;

/// The language level a package's source is read at (ADR-0217); at most two are supported at once.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, serde::Serialize)]
#[serde(into = "&'static str")]
pub enum Level {
    #[default]
    Foundation,
    /// A test-only level above the current one, which never ships in a default build.
    #[cfg(feature = "rehearsal-level")]
    Rehearsal,
}

/// What a level changes from the one below it: each switch is read by the lexer, the parser or the checker.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Switches {
    /// A mutable binding is written `cell`, and `var` is reserved.
    pub(crate) cell_binding: bool,
    /// The prelude's `byte_count` is a targeted error naming `len()` and `encode_utf8().len()`.
    pub(crate) byte_count_is_targeted: bool,
}

impl Level {
    /// What `wzi new` writes and what source with no package file is read at.
    pub const CURRENT: Self = Self::Foundation;

    pub const SUPPORTED: &'static [Self] = &[
        Self::Foundation,
        #[cfg(feature = "rehearsal-level")]
        Self::Rehearsal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Foundation => "2026",
            #[cfg(feature = "rehearsal-level")]
            Self::Rehearsal => "rehearsal",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::SUPPORTED
            .iter()
            .copied()
            .find(|level| level.name() == text)
    }

    /// The supported level just above this one, which `wzi fix --to` migrates to.
    pub fn next(self) -> Option<Self> {
        Self::SUPPORTED.iter().copied().find(|level| *level > self)
    }

    /// The supported level just below this one, which a release names beside the current one.
    pub fn previous(self) -> Option<Self> {
        Self::SUPPORTED
            .iter()
            .copied()
            .rev()
            .find(|level| *level < self)
    }

    /// The supported identifiers as a diagnostic lists them.
    pub fn listed() -> String {
        Self::SUPPORTED
            .iter()
            .map(|level| format!("`{level}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(crate) fn switches(self) -> Switches {
        match self {
            Self::Foundation => Switches {
                cell_binding: false,
                byte_count_is_targeted: false,
            },
            #[cfg(feature = "rehearsal-level")]
            Self::Rehearsal => Switches {
                cell_binding: true,
                byte_count_is_targeted: true,
            },
        }
    }
}

impl From<Level> for &'static str {
    fn from(level: Level) -> Self {
        level.name()
    }
}

impl fmt::Display for Level {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// The edits that carry a module read at `from` to `to`, computed on its tokens at `from`, or the first
/// place no edit can carry and why.
pub(crate) fn migration_edits(
    from: Level,
    to: Level,
    lexed: &Lexed,
    source: &str,
) -> Result<Vec<TextEdit>, (Span, String)> {
    let mut edits = Vec::new();
    if !from.switches().cell_binding && to.switches().cell_binding {
        for (index, token) in lexed.tokens.iter().enumerate() {
            let replacement = match (token.kind, token.span.text(source)) {
                (TokenKind::Var, _) if !after_selector(&lexed.tokens[..index]) => "cell",
                (TokenKind::Ident, "cell") => "cell_value",
                (TokenKind::Ident, "cell_value") => {
                    return Err((
                        token.span,
                        format!(
                            "level `{to}` renames `cell` to `cell_value`, which this module already names: rename it at level `{from}` first"
                        ),
                    ));
                }
                _ => continue,
            };
            edits.push(TextEdit {
                span: token.span,
                replacement: replacement.to_string(),
            });
        }
    }
    Ok(edits)
}
