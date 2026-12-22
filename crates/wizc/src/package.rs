//! Packages: the package file, lockfile, resolver, registry, cache and package graph (ADR-0189).

#[cfg(not(target_family = "wasm"))]
mod activation;
#[cfg(not(target_family = "wasm"))]
mod assess;
mod build;
#[cfg(not(target_family = "wasm"))]
mod compare;
mod diff;
mod digest;
mod fields;
mod file;
mod graph;
mod lock;
#[cfg(not(target_family = "wasm"))]
mod operations;
mod policy;
#[cfg(not(target_family = "wasm"))]
mod registry;
#[cfg(not(target_family = "wasm"))]
mod resolution;
mod resolve;
mod schema;
mod sign;
#[cfg(not(target_family = "wasm"))]
mod store;

use std::fmt;

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::LoadError;

pub use build::{BuildStep, Determinism, PluginDecl};
#[cfg(not(target_family = "wasm"))]
pub use build::{executable_digests, run_image_plugin};
#[cfg(not(target_family = "wasm"))]
pub use compare::judge;
pub use diff::{Change, Delta, Report, fact_digest, package_diff};
pub use digest::{is_digest, tree_digest};
pub use file::{Doc, Section, emit};
pub(crate) use graph::qualify;
pub use graph::{Loaded, Member, PackageScope, Packages};
pub use lock::{
    Acknowledgment, Lock, LockSource, LockedPackage, Provenance, Trust, TrustedLibrary,
};
#[cfg(not(target_family = "wasm"))]
pub use operations::{
    Audited, Description, Launched, Locks, Outcome, Published, TrustedStep, acknowledge, add,
    audit, describe, launch_sources, level_at, load_graph, prepare, program_identity, publish,
    publish_judged, raise, trust, update, with_level, yank,
};
pub use policy::{Disposition, Fact, Policy};
#[cfg(not(target_family = "wasm"))]
pub use registry::{Judged, Keys, Predecessor};
pub use resolve::{Disagreement, Identity, Need, reachable, select, verify};
pub use schema::{
    DEFAULT_REGISTRY, Dependency, OpaqueAcknowledgment, PackageFile, Registry, Requirement, Target,
    Version, confusable_key, near_name, parse_package_file, toolchain_release, valid_name,
};
#[cfg(not(target_family = "wasm"))]
pub use sign::{Signer, seed_text};
#[cfg(not(target_family = "wasm"))]
pub use store::{Project, cache_artifact};
use wizir::toml::Pos;

pub const PACKAGE_FILE: &str = "wzi.toml";
pub const LOCK_FILE: &str = "wzi.lock";

pub(crate) fn refuse(
    code: &'static str,
    path: &str,
    at: Option<Pos>,
    message: fmt::Arguments<'_>,
) -> CompilerError {
    CompilerError::Load(refuse_load(code, path, at, message))
}

pub(crate) fn refuse_load(
    code: &'static str,
    path: &str,
    at: Option<Pos>,
    message: fmt::Arguments<'_>,
) -> LoadError {
    let message = match at {
        Some(Pos { line, col }) => format!("{code}: {path}:{line}:{col}: {message}"),
        None => format!("{code}: {path}: {message}"),
    };
    LoadError {
        code,
        path: path.to_string(),
        message,
    }
}

pub fn parse_doc(request: &CompilerRequest, path: &str, text: &str) -> Result<Doc, CompilerError> {
    file::parse(request, text).map_err(|failure| match failure {
        file::Failure::Compiler(error) => error,
        file::Failure::Syntax(syntax) => refuse(
            "invalid-package-file",
            path,
            Some(syntax.pos),
            format_args!("{}", syntax.message),
        ),
    })
}
