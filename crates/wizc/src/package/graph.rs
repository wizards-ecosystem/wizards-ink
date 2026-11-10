use std::sync::Arc;

use super::schema::{PackageFile, Version};

/// What one package's modules may import: their own package's modules and the packages they declare.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PackageScope {
    /// The prefix of this package's module names; empty for the root package.
    pub label: String,
    pub dependencies: Vec<String>,
}

impl PackageScope {
    pub fn qualify(&self, module: &str) -> String {
        qualify(&self.label, module)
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
    /// The directory holding this package's `src/`, relative to the project root.
    pub directory: String,
}

#[derive(Clone, Debug)]
pub struct Loaded {
    pub root: Arc<PackageScope>,
    pub root_file: PackageFile,
    pub members: Vec<Member>,
    pub lock_digest: Option<String>,
}
