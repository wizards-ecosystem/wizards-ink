//! Authority: what a program may do, computed rather than promised.
//!
//! Layer 4 of [docs/design/authority.md]: a manifest is **derived from the
//! effect system**, so it cannot lie. Layer 3 is the launch flags below, which
//! shrink what a program is permitted before it starts.
//!
//! A flag is enforced entirely before `main`: a program that would exceed it
//! does not start. Nothing traps at runtime, and nothing needs to: the
//! effects a run can have are the ones the clause proves it has. What that
//! check admits it now also materializes, as the [`Launch`] carrying the root
//! capability. Attenuating that root is still Layer 2 work and unbuilt.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::api::{CallableFacts, Location, Session};
use crate::check::Checked;
use crate::check::effects::EffectSet;
use crate::check::world::World;
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

/// Effects that are not peers of `fs.read`: reaching one is equivalent to
/// holding every authority there is, so a manifest says so rather than listing
/// it beside the others (the hole the NDSS Deno study found).
const FULL_AUTHORITY: &[&str] = &["unsafe", "ffi", "proc"];

#[derive(Clone, Serialize)]
pub struct Requirement {
    pub effect: String,
    /// Whether reaching it is equivalent to full authority.
    pub full_authority: bool,
    /// Public functions that need it, so a reader can see where it comes from.
    pub reached_by: Vec<String>,
}

#[derive(Clone, Serialize)]
pub struct Manifest {
    /// What running `fn main()` can do.
    pub program: ManifestCategory,
    /// What a caller of this package's public API can cause, which is the
    /// union of its `pub` functions' ground effects.
    pub package: ManifestCategory,
    /// What `wzi test` can do.
    ///
    /// A `test` block may do whatever the program declares (that is the
    /// point of one) so its body carries no clause of its own. It is still
    /// code that runs on a machine, and an auditor reading a dependency needs
    /// to know: a test that reads a file and posts it is a test that reads a
    /// file and posts it.
    pub tests: ManifestCategory,
    /// True when anything here is full-authority-equivalent.
    pub full_authority: bool,
    /// Why this manifest might understate, when it might.
    ///
    /// A manifest is derived from *inferred* effects, so a wrong `uses` clause
    /// does not weaken it: the clause is what is wrong, and the inference is
    /// what the manifest reads. An unresolved call is different: its effects
    /// are unknown, so anything downstream of it is missing.
    /// ([ADR-0029](../../../docs/decisions/0029-marked-core.md))
    pub unsound: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct ManifestCategory {
    pub inferred: Vec<Requirement>,
    pub declarations: Vec<ManifestDeclaration>,
}

#[derive(Clone, Serialize)]
pub struct ManifestDeclaration {
    pub module: String,
    pub name: String,
    pub declared_at: Location,
    pub callable: CallableFacts,
}

pub(crate) fn leaves_inference_complete(code: &str) -> bool {
    matches!(
        code,
        "missing-effect"
            | "dead-effect"
            | "wrong-effects"
            | "uncanonical-effects"
            | "missing-import-alias"
    )
}

pub fn unsoundness(session: &Session) -> Result<Option<String>, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let result = session.authority_unsoundness_with_request(&request)?;
    request.try_publish()?;
    Ok(result)
}

pub fn manifest(session: &Session) -> Result<Manifest, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let result = manifest_with_request(session, &request)?;
    request.try_publish()?;
    Ok(result)
}

pub fn manifest_with_request(
    session: &Session,
    request: &CompilerRequest,
) -> Result<Manifest, CompilerError> {
    session.authority_manifest_with_request(request)
}

pub(crate) fn is_full_authority(path: &str) -> bool {
    FULL_AUTHORITY.iter().any(|top| {
        path == *top
            || path
                .strip_prefix(top)
                .is_some_and(|tail| tail.starts_with('.'))
    })
}

/// What a launch was allowed to do. `None` means every effect the program
/// declares: no flag, no attenuation.
#[derive(Clone, Debug, Default)]
pub struct Allowance {
    pub effects: Option<BTreeSet<String>>,
}

#[derive(Debug)]
pub enum AllowanceError {
    /// A scoped grant like `net:api.example.com`, which needs capability
    /// values to mean anything.
    Scoped(String),
    Unknown(String),
}

impl Allowance {
    /// Reads `--allow` flags. `deny_all` starts from nothing, so a program with
    /// any effect at all is refused.
    pub fn parse(world: &World, allow: &[String], deny_all: bool) -> Result<Self, AllowanceError> {
        if allow.is_empty() && !deny_all {
            return Ok(Allowance { effects: None });
        }
        let mut effects = BTreeSet::new();
        for grant in allow {
            if let Some((path, scope)) = grant.split_once(':') {
                return Err(AllowanceError::Scoped(format!("{path}:{scope}")));
            }
            if world.effects.lookup(grant).is_none() {
                return Err(AllowanceError::Unknown(grant.clone()));
            }
            effects.insert(grant.clone());
        }
        Ok(Allowance {
            effects: Some(effects),
        })
    }

    /// Whether an effect is inside what was granted. `--allow fs` covers
    /// `fs.read`, because a grant is a namespace and not a leaf.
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

    /// What a program needs and was not given. Empty means it may start.
    pub fn missing(&self, world: &World, needed: &EffectSet) -> Vec<String> {
        if self.effects.is_none() {
            return Vec::new();
        }
        let mut out: Vec<String> = needed
            .iter()
            .map(|id| world.effects.path(id).to_string())
            .filter(|path| !self.permits(world, path))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// The ground effects the checked entry needs and the allowance covered,
/// canonical: least authority, not the command line's spelling ([ADR-0123]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootGrant {
    effects: Vec<String>,
}

impl RootGrant {
    pub fn effects(&self) -> &[String] {
        &self.effects
    }
}

/// A launch that was authorized, and therefore may mint a root capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    root: RootGrant,
}

/// Why a launch was refused, before anything ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchRefusal {
    /// Effects the entry needs that the allowance withheld, sorted.
    Withheld(Vec<String>),
}

impl Launch {
    /// A program with no entry to check gets an empty root; whether that is a
    /// usage error belongs to whoever asked to run it.
    pub fn authorize(checked: &Checked, allowance: &Allowance) -> Result<Launch, LaunchRefusal> {
        let missing = allowance.missing(checked.world(), &required(checked));
        if !missing.is_empty() {
            return Err(LaunchRefusal::Withheld(missing));
        }
        Ok(Launch {
            root: RootGrant {
                effects: granted(checked),
            },
        })
    }

    /// The launch a run with no narrowing flags performs.
    pub fn unflagged(checked: &Checked) -> Launch {
        Launch {
            root: RootGrant {
                effects: granted(checked),
            },
        }
    }

    pub fn root(&self) -> &RootGrant {
        &self.root
    }
}

fn required(checked: &Checked) -> EffectSet {
    match checked.main_entry() {
        Some(entry) => checked.effects().fns[entry.function.0 as usize]
            .ground
            .clone(),
        None => EffectSet::new(),
    }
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
