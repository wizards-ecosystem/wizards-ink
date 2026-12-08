use std::collections::HashSet;

use crate::compiler_control::{CompilerError, CompilerRequest};

use super::refuse;
use wizir::toml::{Entry, Pos, Value};

#[derive(Clone, Copy)]
pub(super) struct Codes {
    pub unknown: &'static str,
    pub duplicate: &'static str,
    pub invalid: &'static str,
    pub missing: &'static str,
}

pub(super) const PACKAGE_FILE_CODES: Codes = Codes {
    unknown: "unknown-package-field",
    duplicate: "duplicate-package-field",
    invalid: "invalid-package-field",
    missing: "missing-package-field",
};

pub(super) const LOCK_CODES: Codes = Codes {
    unknown: "invalid-lockfile",
    duplicate: "invalid-lockfile",
    invalid: "invalid-lockfile",
    missing: "invalid-lockfile",
};

#[cfg(not(target_family = "wasm"))]
pub(super) const REGISTRY_CODES: Codes = Codes {
    unknown: "invalid-registry",
    duplicate: "invalid-registry",
    invalid: "invalid-registry",
    missing: "invalid-registry",
};

pub(super) struct Fields<'doc> {
    path: &'doc str,
    codes: Codes,
    table: &'doc str,
    at: Pos,
    entries: &'doc [Entry],
}

impl<'doc> Fields<'doc> {
    pub(super) fn new(
        request: &'doc CompilerRequest,
        path: &'doc str,
        codes: Codes,
        table: &'doc str,
        at: Pos,
        entries: &'doc [Entry],
        allowed: &[&str],
    ) -> Result<Self, CompilerError> {
        let mut seen = HashSet::with_capacity(entries.len());
        for entry in entries {
            request.work(1 + entry.key.len() as u64 / 16)?;
            if !allowed.contains(&entry.key.as_str()) {
                return Err(refuse(
                    codes.unknown,
                    path,
                    Some(entry.pos),
                    format_args!(
                        "unknown key `{}` in {table}: the schema is closed and {table} holds {}",
                        entry.key,
                        keys(allowed)
                    ),
                ));
            }
            if !seen.insert(entry.key.as_str()) {
                return Err(refuse(
                    codes.duplicate,
                    path,
                    Some(entry.pos),
                    format_args!("`{}` is set twice in {table}", entry.key),
                ));
            }
        }
        Ok(Self {
            path,
            codes,
            table,
            at,
            entries,
        })
    }

    pub(super) fn invalid(&self, at: Pos, message: std::fmt::Arguments<'_>) -> CompilerError {
        refuse(self.codes.invalid, self.path, Some(at), message)
    }

    /// A `program-limit` refusal in this table's file.
    pub(super) fn limit(&self, at: Option<Pos>, message: std::fmt::Arguments<'_>) -> CompilerError {
        refuse("program-limit", self.path, at, message)
    }

    pub(super) fn entry(&self, key: &str) -> Option<&'doc Entry> {
        self.entries.iter().find(|entry| entry.key == key)
    }

    fn wrong(&self, entry: &Entry, wanted: &str) -> CompilerError {
        self.invalid(
            entry.value_pos,
            format_args!(
                "`{}` in {} is {}, not {wanted}",
                entry.key,
                self.table,
                entry.value.kind()
            ),
        )
    }

    pub(super) fn missing(&self, key: &str) -> CompilerError {
        refuse(
            self.codes.missing,
            self.path,
            Some(self.at),
            format_args!("{} needs `{key}`", self.table),
        )
    }

    pub(super) fn string(&self, key: &str) -> Result<Option<(&'doc str, Pos)>, CompilerError> {
        match self.entry(key) {
            None => Ok(None),
            Some(entry) => match &entry.value {
                Value::Str(text) => Ok(Some((text.as_str(), entry.value_pos))),
                _ => Err(self.wrong(entry, "a string")),
            },
        }
    }

    pub(super) fn require_string(&self, key: &str) -> Result<(&'doc str, Pos), CompilerError> {
        self.string(key)?.ok_or_else(|| self.missing(key))
    }

    pub(super) fn bool(&self, key: &str) -> Result<Option<bool>, CompilerError> {
        match self.entry(key) {
            None => Ok(None),
            Some(entry) => match entry.value {
                Value::Bool(flag) => Ok(Some(flag)),
                _ => Err(self.wrong(entry, "a boolean")),
            },
        }
    }

    pub(super) fn strings(
        &self,
        key: &str,
    ) -> Result<Option<Vec<(&'doc str, Pos)>>, CompilerError> {
        let Some(entry) = self.entry(key) else {
            return Ok(None);
        };
        let Value::Array(items) = &entry.value else {
            return Err(self.wrong(entry, "an array of strings"));
        };
        let mut texts = Vec::with_capacity(items.len());
        for (pos, item) in items {
            let Value::Str(text) = item else {
                return Err(self.invalid(
                    *pos,
                    format_args!(
                        "`{key}` in {} holds {}, not a string",
                        self.table,
                        item.kind()
                    ),
                ));
            };
            texts.push((text.as_str(), *pos));
        }
        Ok(Some(texts))
    }

    pub(super) fn inline(&self, key: &str) -> Result<Option<(&'doc [Entry], Pos)>, CompilerError> {
        match self.entry(key) {
            None => Ok(None),
            Some(entry) => match &entry.value {
                Value::Inline(entries) => Ok(Some((entries.as_slice(), entry.value_pos))),
                _ => Err(self.wrong(entry, "an inline table")),
            },
        }
    }
}

fn keys(allowed: &[&str]) -> String {
    if allowed.is_empty() {
        "no keys".to_string()
    } else {
        allowed
            .iter()
            .map(|key| format!("`{key}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}
