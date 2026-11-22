use std::sync::Arc;

use super::schema::{PackageFile, Version};
use crate::level::Level;

/// What one package's modules may import: their own package's modules and the packages they declare.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct PackageScope {
    /// The prefix of this package's module names; empty for the root package.
    pub label: String,
    /// Each declared dependency's key and the prefix of its modules' names, sorted by key.
    pub dependencies: Vec<(String, String)>,
}

impl PackageScope {
    pub fn qualify(&self, module: &str) -> String {
        qualify(&self.label, module)
    }

    pub fn dependency(&self, key: &str) -> Option<&str> {
        self.dependencies
            .iter()
            .find(|(held, _)| held == key)
            .map(|(_, label)| label.as_str())
    }
}

/// The scopes of the packages one program holds, by label.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Packages(Vec<Arc<PackageScope>>);

impl Packages {
    pub fn of(scopes: impl IntoIterator<Item = Arc<PackageScope>>) -> Self {
        let mut scopes: Vec<_> = scopes.into_iter().collect();
        scopes.sort_by(|left, right| left.label.cmp(&right.label));
        scopes.dedup_by(|left, right| left.label == right.label);
        Self(scopes)
    }

    pub fn scope(&self, label: &str) -> Option<&Arc<PackageScope>> {
        self.0
            .binary_search_by(|scope| scope.label.as_str().cmp(label))
            .ok()
            .map(|index| &self.0[index])
    }
}

pub(crate) fn qualify(label: &str, module: &str) -> String {
    if label.is_empty() {
        module.to_string()
    } else {
        format!("{label}.{module}")
    }
}

/// The package a module name belongs to: the part before its last `.`, empty for the root's modules.
pub(crate) fn owner_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(package, _)| package)
}

#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub version: Version,
    pub tree: String,
    pub source: String,
    pub scope: Arc<PackageScope>,
    pub level: Level,
    /// The directory holding this package's `src/`, relative to the project root.
    pub directory: String,
    /// The `.wzi` files of this package's `src/` as they were hashed: file name and text.
    pub sources: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Loaded {
    pub root: Arc<PackageScope>,
    pub root_file: PackageFile,
    pub members: Vec<Member>,
    pub lock_digest: Option<String>,
}
