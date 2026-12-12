//! What a program may do: manifests derived from the effect system, and the launches of the programs compiled from it.

use std::collections::BTreeSet;
use wizexec::authority::{Allowance, Launch, LaunchRefusal, RootGrant, audit, within};

use wizir::language;

use crate::api::{CallableFacts, Location, Session};
use crate::check::Checked;
use crate::check::effects::{EffectSet, FnEffects};
use crate::check::world::World;
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};
use crate::interp::ModuleUnit;
use crate::project::ModuleData;

/// A run's audit beside the static manifest of the program it ran.
pub type AuditReport = audit::AuditReport<Manifest>;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Requirement {
    pub effect: String,
    pub full_authority: bool,
    pub ambient: bool,
    /// Public functions that need it.
    pub reached_by: Vec<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Manifest {
    /// What running `fn main()` can do.
    pub program: ManifestCategory,
    /// What a caller of this package's public API can cause: the union of its `pub` functions' ground effects.
    pub package: ManifestCategory,
    /// What `wzi test` can do; a `test` block carries no clause of its own.
    pub tests: ManifestCategory,
    pub full_authority: bool,
    /// Why this manifest might understate: inference reads past a wrong `uses` clause but not an unresolved call ([ADR-0029]).
    pub unsound: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ManifestCategory {
    pub inferred: Vec<Requirement>,
    pub declarations: Vec<ManifestDeclaration>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ManifestDeclaration {
    pub module: String,
    pub name: String,
    pub declared_at: Location,
    pub callable: CallableFacts,
}

/// The launches of a program compiled from checked source, each derived from the compiled code ([ADR-0237]).
pub trait CheckedLaunch: Sized {
    fn authorize(
        checked: &Checked,
        modules: &[ModuleData],
        allowance: &Allowance,
    ) -> Result<Self, LaunchRefusal>;

    fn for_test(
        checked: &Checked,
        units: &[ModuleUnit<'_>],
        index: usize,
        allowance: &Allowance,
    ) -> Self;

    fn unflagged(checked: &Checked, units: &[ModuleUnit<'_>]) -> Self;
}

impl CheckedLaunch for Launch {
    fn authorize(
        checked: &Checked,
        modules: &[ModuleData],
        allowance: &Allowance,
    ) -> Result<Self, LaunchRefusal> {
        let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
        compiled(checked, &units).map_or_else(
            || Ok(nothing()),
            |program| Self::derive(&program, allowance),
        )
    }

    fn for_test(
        checked: &Checked,
        units: &[ModuleUnit<'_>],
        index: usize,
        allowance: &Allowance,
    ) -> Self {
        compiled(checked, units).map_or_else(nothing, |program| {
            Self::derive_test(&program, index, allowance)
        })
    }

    fn unflagged(checked: &Checked, units: &[ModuleUnit<'_>]) -> Self {
        compiled(checked, units).map_or_else(nothing, |program| Self::unflagged_for(&program))
    }
}

fn compiled(checked: &Checked, units: &[ModuleUnit<'_>]) -> Option<wizir::code::Program> {
    crate::vm::compile(checked, units).ok()
}

/// A program that does not compile runs nothing, so its launch grants nothing.
fn nothing() -> Launch {
    Launch::new(
        RootGrant::new(Vec::new(), Vec::new()),
        Vec::new(),
        BTreeSet::new(),
    )
}

pub(super) fn leaves_inference_complete(code: &str) -> bool {
    matches!(
        code,
        "missing-effect" | "dead-effect" | "wrong-effects" | "uncanonical-effects"
    )
}

pub fn manifest(session: &Session) -> Result<Manifest, CompilerError> {
    publish_default(|request| manifest_with_request(session, request))
}

pub fn manifest_with_request(
    session: &Session,
    request: &CompilerRequest,
) -> Result<Manifest, CompilerError> {
    session.authority_manifest_with_request(request)
}

pub(super) fn is_ambient(path: &str) -> bool {
    path == wizir::language::AMBIENT
}

/// Whether holding `path` is holding every authority, so a manifest says so instead of listing it as a peer.
pub(super) fn is_full_authority(path: &str) -> bool {
    language::effects()
        .iter()
        .any(|effect| effect.full_authority && within(path, effect.path))
}

/// The effects the checked entry needs, canonical and sorted: what the image's entry effects record.
pub(crate) fn granted(checked: &Checked) -> Vec<String> {
    required(checked).map_or_else(Vec::new, |needed| {
        canonical(checked.world(), &needed.ground)
    })
}

fn canonical(world: &World, needed: &EffectSet) -> Vec<String> {
    let mut effects: Vec<String> = needed
        .iter()
        .map(|id| world.effects.path(id).to_string())
        .collect();
    effects.sort();
    effects.dedup();
    effects
}

fn required(checked: &Checked) -> Option<&FnEffects> {
    let entry = checked.main_entry()?;
    Some(&checked.effects().fns[entry.function.0 as usize])
}
