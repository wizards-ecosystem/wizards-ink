//! A word the compiler splices into source it generates and parses back.

use std::fmt;

use crate::level::Level;

/// An identifier that reads back as itself at a language level: an ASCII letter or `_` first, then letters, digits
/// and `_`, with a letter or digit somewhere, and no keyword. It is built only by [`Word::read`] and from other
/// words, so generated source that names items with words cannot change shape.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Word(String);

/// What the compiler writes after a type it names after a foreign declaration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Suffix {
    Instance,
    Callback,
    Import,
}

impl Suffix {
    fn text(self) -> &'static str {
        match self {
            Self::Instance => "Instance",
            Self::Callback => "Callback",
            Self::Import => "Import",
        }
    }
}

impl Word {
    pub fn read(text: &str, level: Level) -> Option<Self> {
        let mut chars = text.chars();
        let first = matches!(chars.next(), Some('a'..='z' | 'A'..='Z' | '_'));
        let rest = chars.all(|character| character.is_ascii_alphanumeric() || character == '_');
        let named = text
            .chars()
            .any(|character| character.is_ascii_alphanumeric());
        (first && rest && named && super::token::keyword_at(text, level).is_none())
            .then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `snake_name` as `SnakeName`, the type the compiler names after it, when that is a word too.
    pub fn camel(&self, level: Level) -> Option<Self> {
        Self::read(&self.camel_text(), level)
    }

    fn camel_text(&self) -> String {
        self.0
            .split('_')
            .map(|part| {
                let mut characters = part.chars();
                characters
                    .next()
                    .map(|first| first.to_ascii_uppercase().to_string() + characters.as_str())
                    .unwrap_or_default()
            })
            .collect()
    }

    /// This word, the camel form of `member` when there is one, and `suffix`: a word, since no keyword has a capital.
    #[must_use]
    pub fn suffixed(&self, member: Option<&Self>, suffix: Suffix) -> Self {
        let mut joined = self.0.clone();
        if let Some(member) = member {
            joined.push_str(&member.camel_text());
        }
        joined.push_str(suffix.text());
        Self(joined)
    }
}

impl fmt::Display for Word {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
