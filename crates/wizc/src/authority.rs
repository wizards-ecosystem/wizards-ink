//! What a program may do: manifests derived from the effect system, and the launch flags that shrink it.
//! A flag is enforced entirely before `main`, since the effects a run can have are the ones its clause proves.

use std::collections::BTreeSet;

use crate::api::{CallableFacts, Location, Session};
use crate::check::Checked;
use crate::check::effects::EffectSet;
use crate::check::world::World;
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};

/// Effects equivalent to holding every authority, so a manifest says so instead of listing them as peers.
const FULL_AUTHORITY: &[&str] = &["proc"];

#[derive(Clone, Debug, serde::Serialize)]
pub struct Requirement {
    pub effect: String,
    pub full_authority: bool,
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

/// What a launch was allowed to do; `None` means every effect the program declares.
#[derive(Clone, Default, Debug)]
pub struct Allowance {
    pub effects: Option<BTreeSet<String>>,
}

impl Allowance {
    /// The allowance `--allow` flags grant; `deny_all` starts from nothing, so any effect is refused.
    pub fn parse(world: &World, allow: &[String], deny_all: bool) -> Result<Self, AllowanceError> {
        if allow.is_empty() && !deny_all {
            return Ok(Self { effects: None });
        }
        let mut effects = BTreeSet::new();
        for grant in allow {
            if grant.contains(':') {
                return Err(AllowanceError::Scoped(grant.clone()));
            }
            if world.effects.lookup(grant).is_none() {
                return Err(AllowanceError::Unknown(grant.clone()));
            }
            effects.insert(grant.clone());
        }
        Ok(Self {
            effects: Some(effects),
        })
    }

    /// Whether an effect is inside what was granted; `--allow fs` covers `fs.read`.
    pub fn permits(&self, world: &World, effect: &str) -> bool {
        let Some(granted) = &self.effects else {
            return true;
        };
        granted.iter().any(|grant| {
            let Some(outer) = world.effects.lookup(grant) else {
                return false;
            };
            let Some(inner) = world.effects.lookup(effect) else {
                return false;
            };
            world.effects.covers(outer, inner)
        })
    }

    /// What a program needs and was not given; empty means it may start.
    pub fn missing(&self, world: &World, needed: &EffectSet) -> Vec<String> {
        if self.effects.is_none() {
            return Vec::new();
        }
        let mut missing: Vec<String> = needed
            .iter()
            .map(|id| world.effects.path(id).to_string())
            .filter(|path| !self.permits(world, path))
            .collect();
        missing.sort();
        missing.dedup();
        missing
    }
}

#[derive(Debug)]
pub enum AllowanceError {
    /// A scoped grant like `net:api.example.com`, which needs capability values to mean anything.
    Scoped(String),
    Unknown(String),
}

/// The ground effects the checked entry needs and the allowance covered, in canonical form ([ADR-0123]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RootGrant {
    effects: Vec<String>,
}

impl RootGrant {
    pub fn effects(&self) -> &[String] {
        &self.effects
    }
}

/// A launch that was authorized, which may mint a root capability.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Launch {
    root: RootGrant,
    #[cfg(not(target_family = "wasm"))]
    components: Option<crate::foreign::component::Sources>,
}

impl Launch {
    /// A program with no entry gets an empty root; whether that is a usage error is the caller's call.
    pub fn authorize(checked: &Checked, allowance: &Allowance) -> Result<Self, LaunchRefusal> {
        let missing = allowance.missing(checked.world(), &required(checked));
        if !missing.is_empty() {
            return Err(LaunchRefusal { withheld: missing });
        }
        Ok(Self::unflagged(checked))
    }

    /// The launch a run with no narrowing flags performs.
    pub fn unflagged(checked: &Checked) -> Self {
        Self {
            root: RootGrant {
                effects: granted(checked),
            },
            #[cfg(not(target_family = "wasm"))]
            components: None,
        }
    }

    /// Where the program's components are read from and the digest the lock holds for each.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn with_components(mut self, sources: crate::foreign::component::Sources) -> Self {
        self.components = Some(sources);
        self
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn components(&self) -> Option<&crate::foreign::component::Sources> {
        self.components.as_ref()
    }

    pub fn root(&self) -> &RootGrant {
        &self.root
    }
}

/// Why a launch was refused, before anything ran.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LaunchRefusal {
    /// Effects the entry needs that the allowance withheld, sorted.
    pub withheld: Vec<String>,
}

pub(super) fn leaves_inference_complete(code: &str) -> bool {
    matches!(
        code,
        "missing-effect" | "dead-effect" | "wrong-effects" | "uncanonical-effects"
    )
}

pub fn unsoundness(session: &Session) -> Result<Option<String>, CompilerError> {
    publish_default(|request| session.authority_unsoundness_with_request(request))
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

pub(super) fn is_full_authority(path: &str) -> bool {
    FULL_AUTHORITY.iter().any(|top| {
        path == *top
            || path
                .strip_prefix(top)
                .is_some_and(|tail| tail.starts_with('.'))
    })
}

fn granted(checked: &Checked) -> Vec<String> {
    let world = checked.world();
    let mut effects: Vec<String> = required(checked)
        .iter()
        .map(|id| world.effects.path(id).to_string())
        .collect();
    effects.sort();
    effects.dedup();
    effects
}

fn required(checked: &Checked) -> EffectSet {
    match checked.main_entry() {
        Some(entry) => checked.effects().fns[entry.function.0 as usize]
            .ground
            .clone(),
        None => EffectSet::new(),
    }
}
