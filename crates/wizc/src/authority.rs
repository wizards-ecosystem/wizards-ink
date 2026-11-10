//! What a program may do: manifests derived from the effect system, and the launch flags that shrink it.
//! A flag is enforced entirely before `main`, since the effects a run can have are the ones its clause proves.

use std::collections::BTreeSet;

use crate::api::{CallableFacts, Location, Session};
use crate::check::Checked;
use crate::check::effects::EffectSet;
use crate::check::world::World;
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};

/// Effects equivalent to holding every authority, so a manifest says so instead of listing them as peers.
const FULL_AUTHORITY: &[&str] = &["unsafe", "ffi", "proc"];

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
    scoped: Vec<(String, String)>,
}

const NO_TARGET: &[&str] = &["io", "time", "random", "proc", "secrets"];

impl Allowance {
    /// The allowance `--allow` flags grant; `deny_all` starts from nothing, so any effect is refused.
    /// `effect:target` narrows the grant to one target, enforced when a capability is narrowed ([ADR-0187]).
    pub fn parse(world: &World, allow: &[String], deny_all: bool) -> Result<Self, AllowanceError> {
        if allow.is_empty() && !deny_all {
            return Ok(Self::default());
        }
        let mut effects = BTreeSet::new();
        let mut scoped = Vec::new();
        for grant in allow {
            let Some((effect, target)) = grant.split_once(':') else {
                if world.effects.lookup(grant).is_none() {
                    return Err(AllowanceError::Unknown(grant.clone()));
                }
                effects.insert(grant.clone());
                continue;
            };
            if NO_TARGET.contains(&effect) {
                return Err(AllowanceError::NoTarget(effect.to_string()));
            }
            if world.effects.lookup(effect).is_none() {
                return Err(AllowanceError::Unknown(effect.to_string()));
            }
            check_target(grant, effect, target)?;
            let entry = (effect.to_string(), target.to_string());
            if !scoped.contains(&entry) {
                scoped.push(entry);
            }
        }
        scoped.sort();
        Ok(Self {
            effects: Some(effects),
            scoped,
        })
    }

    /// Whether an effect is inside what was granted; `--allow fs` covers `fs.read`.
    pub fn permits(&self, world: &World, effect: &str) -> bool {
        let Some(granted) = &self.effects else {
            return true;
        };
        let Some(inner) = world.effects.lookup(effect) else {
            return false;
        };
        let covers = |grant: &str| {
            world
                .effects
                .lookup(grant)
                .is_some_and(|outer| world.effects.covers(outer, inner))
        };
        granted.iter().any(|grant| covers(grant))
            || self.scoped.iter().any(|(grant, _)| covers(grant))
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

    /// The bound each needed effect carries: none when an unscoped grant covers it, else the union of the scoped targets that do.
    fn bounds(&self, world: &World, needed: &[String]) -> Vec<Bound> {
        let Some(granted) = &self.effects else {
            return Vec::new();
        };
        let covers = |grant: &str, effect: &str| match (
            world.effects.lookup(grant),
            world.effects.lookup(effect),
        ) {
            (Some(outer), Some(inner)) => world.effects.covers(outer, inner),
            _ => false,
        };
        let mut bounds = Vec::new();
        for effect in needed {
            if granted.iter().any(|grant| covers(grant, effect)) {
                continue;
            }
            for (grant, target) in &self.scoped {
                if covers(grant, effect) {
                    bounds.push(Bound {
                        effect: effect.clone(),
                        target: target.clone(),
                    });
                }
            }
        }
        bounds.sort();
        bounds.dedup();
        bounds
    }
}

fn check_target(grant: &str, effect: &str, target: &str) -> Result<(), AllowanceError> {
    let refuse = |reason: &str| AllowanceError::Target {
        grant: grant.to_string(),
        reason: reason.to_string(),
    };
    if target.is_empty() {
        return Err(refuse("the target is empty"));
    }
    match effect {
        "fs" | "fs.read" | "fs.write" => Ok(()),
        "env" => {
            for name in target.split(',') {
                let mut chars = name.chars();
                let leads = chars
                    .next()
                    .is_some_and(|first| first == '_' || first.is_ascii_alphabetic());
                if !leads || !chars.all(|c| c == '_' || c.is_ascii_alphanumeric()) {
                    return Err(refuse("`env` takes variable names separated by commas"));
                }
            }
            Ok(())
        }
        _ => Err(refuse("this effect has no target form yet")),
    }
}

#[derive(Debug)]
pub enum AllowanceError {
    Unknown(String),
    /// `time:x`: the effect names a capability with nothing to narrow.
    NoTarget(String),
    Target {
        grant: String,
        reason: String,
    },
}

impl std::fmt::Display for AllowanceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(grant) => write!(formatter, "no effect named `{grant}`"),
            Self::NoTarget(effect) => write!(formatter, "`{effect}` takes no target"),
            Self::Target { grant, reason } => write!(formatter, "`--allow {grant}`: {reason}"),
        }
    }
}

/// One scoped entry of the root: the effect and the target the launch narrowed it to.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Bound {
    pub effect: String,
    pub target: String,
}

/// The ground effects the checked entry needs and the allowance covered, in canonical form ([ADR-0123]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RootGrant {
    effects: Vec<String>,
    bounds: Vec<Bound>,
}

impl RootGrant {
    pub fn effects(&self) -> &[String] {
        &self.effects
    }

    pub fn bounds(&self) -> &[Bound] {
        &self.bounds
    }
}

/// A launch that was authorized, which may mint a root capability.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Launch {
    root: RootGrant,
}

impl Launch {
    /// A program with no entry gets an empty root; whether that is a usage error is the caller's call.
    pub fn authorize(checked: &Checked, allowance: &Allowance) -> Result<Self, LaunchRefusal> {
        let missing = allowance.missing(checked.world(), &required(checked));
        if !missing.is_empty() {
            return Err(LaunchRefusal { withheld: missing });
        }
        let effects = granted(checked);
        let bounds = allowance.bounds(checked.world(), &effects);
        Ok(Self {
            root: RootGrant { effects, bounds },
        })
    }

    /// The root a `test` block receives: its own canonical ground effects, bounded by the flags.
    pub fn for_test(checked: &Checked, index: usize, allowance: &Allowance) -> Self {
        let world = checked.world();
        let effects = canonical(world, &checked.effects().tests[index].ground);
        let bounds = allowance.bounds(world, &effects);
        Self {
            root: RootGrant { effects, bounds },
        }
    }

    /// The launch a run with no narrowing flags performs.
    pub fn unflagged(checked: &Checked) -> Self {
        Self {
            root: RootGrant {
                effects: granted(checked),
                bounds: Vec::new(),
            },
        }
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
    canonical(checked.world(), &required(checked))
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

fn required(checked: &Checked) -> EffectSet {
    match checked.main_entry() {
        Some(entry) => checked.effects().fns[entry.function.0 as usize]
            .ground
            .clone(),
        None => EffectSet::new(),
    }
}
