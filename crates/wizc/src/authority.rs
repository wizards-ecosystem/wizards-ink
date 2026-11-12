//! What a program may do: manifests derived from the effect system, and the launch flags that shrink it.
//! A flag is enforced entirely before `main`, since the effects a run can have are the ones its clause proves.

use std::collections::BTreeSet;

use crate::api::{CallableFacts, Location, Session};
use crate::check::Checked;
use crate::check::effects::{EffectSet, FnEffects};
use crate::check::world::World;
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};

pub mod audit;
pub use audit::{AuditDriver, AuditLog, AuditReport, Enforcer};

/// Effects equivalent to holding every authority, so a manifest says so instead of listing them as peers.
const FULL_AUTHORITY: &[&str] = &["process"];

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
    #[cfg(not(target_family = "wasm"))]
    components: Option<crate::foreign::component::Sources>,
}

const NO_TARGET: &[&str] = &["io", "time", "random", "proc", "secrets"];

impl Allowance {
    /// Where the program's locked libraries and components are read from; a test launch hands them on.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn with_locked(mut self, sources: Option<crate::foreign::component::Sources>) -> Self {
        self.components = sources;
        self
    }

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
            #[cfg(not(target_family = "wasm"))]
            components: None,
            effects: Some(effects),
            scoped,
        })
    }

    /// Open when no flag narrowed the launch; restricted when any `--allow` or `--deny-all` did ([ADR-0187]).
    pub fn mode(&self) -> audit::Mode {
        if self.effects.is_none() {
            audit::Mode::Open
        } else {
            audit::Mode::Restricted
        }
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
    /// A scoped grant bounds a capability, so it never covers an ambient use of its effect.
    pub fn missing(&self, world: &World, needed: &FnEffects) -> Withheld {
        let Some(granted) = &self.effects else {
            return Withheld::default();
        };
        let mut effects: Vec<String> = needed
            .ground
            .iter()
            .map(|id| world.effects.path(id).to_string())
            .filter(|path| !self.permits(world, path))
            .collect();
        effects.sort();
        effects.dedup();
        let covers = |grant: &str, inner| {
            world
                .effects
                .lookup(grant)
                .is_some_and(|outer| world.effects.covers(outer, inner))
        };
        let mut ambient = Vec::new();
        for id in needed.ambient.iter() {
            if granted.iter().any(|grant| covers(grant, id)) {
                continue;
            }
            if let Some((grant, target)) = self.scoped.iter().find(|(grant, _)| covers(grant, id)) {
                ambient.push(AmbientUse {
                    effect: world.effects.path(id).to_string(),
                    grant: format!("{grant}:{target}"),
                });
            }
        }
        ambient.sort();
        ambient.dedup();
        Withheld { effects, ambient }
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

/// What a launch was refused: effects no flag covers, and ambient uses that only a scoped flag covers.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Withheld {
    pub effects: Vec<String>,
    pub ambient: Vec<AmbientUse>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct AmbientUse {
    pub effect: String,
    pub grant: String,
}

impl Withheld {
    pub fn is_empty(&self) -> bool {
        self.effects.is_empty() && self.ambient.is_empty()
    }

    pub fn absorb(&mut self, other: Self) {
        self.effects.extend(other.effects);
        self.effects.sort();
        self.effects.dedup();
        self.ambient.extend(other.ambient);
        self.ambient.sort();
        self.ambient.dedup();
    }

    /// The refusal in the words every frontend uses, for a `subject` such as "this program" that `verb`s.
    pub fn explain(&self, subject: &str, verb: &str) -> String {
        let mut lines = Vec::new();
        if !self.effects.is_empty() {
            let flags = self
                .effects
                .iter()
                .map(|effect| format!("--allow {effect}"))
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!(
                "error: {subject} {verb} {}, which you did not allow
  = help: add {flags}, or drop the flags to grant everything it declares",
                self.effects.join(", ")
            ));
        }
        for used in &self.ambient {
            lines.push(format!(
                "error: {subject} {verb} {} ambiently, and `--allow {}` bounds only a capability
  = help: pass a capability to the code that needs {}, or allow `{}` without a target",
                used.effect, used.grant, used.effect, used.effect
            ));
        }
        lines.join(
            "
",
        )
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
        "process" if target.contains(' ') => Err(refuse("an executable cannot contain NUL")),
        "fs" | "fs.read" | "fs.write" | "process" => Ok(()),
        "net" | "net.connect" | "net.listen" => match net_target(target) {
            None => Err(refuse(
                "`net` takes a host, `host:port` or `[address]:port`",
            )),
            Some((_, None)) if effect == "net.listen" => {
                Err(refuse("`net.listen` takes a host and a port"))
            }
            Some(_) => Ok(()),
        },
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

/// The host and optional port a `net` grant names: `host`, `host:port`, `address` or `[address]:port`.
pub fn net_target(target: &str) -> Option<(String, Option<u16>)> {
    use crate::runtime::network::{canonical_host, literal, valid_host};
    if let Some(bracketed) = target.strip_prefix('[') {
        let (host, rest) = bracketed.split_once(']')?;
        let port = match rest {
            "" => None,
            rest => Some(rest.strip_prefix(':')?.parse().ok()?),
        };
        literal(host)?;
        return Some((canonical_host(host), port));
    }
    if literal(target).is_some() {
        return Some((canonical_host(target), None));
    }
    let (host, port) = match target.split_once(':') {
        Some((host, port)) => (host, Some(port.parse().ok()?)),
        None => (target, None),
    };
    valid_host(host).then(|| (canonical_host(host), port))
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
    #[cfg(not(target_family = "wasm"))]
    components: Option<crate::foreign::component::Sources>,
}

impl Launch {
    /// A program with no entry gets an empty root; whether that is a usage error is the caller's call.
    pub fn authorize(checked: &Checked, allowance: &Allowance) -> Result<Self, LaunchRefusal> {
        let withheld = required(checked)
            .map(|needed| allowance.missing(checked.world(), needed))
            .unwrap_or_default();
        if !withheld.is_empty() {
            return Err(LaunchRefusal { withheld });
        }
        let effects = granted(checked);
        let bounds = allowance.bounds(checked.world(), &effects);
        Ok(Self {
            root: RootGrant { effects, bounds },
            #[cfg(not(target_family = "wasm"))]
            components: None,
        })
    }

    /// The root a `test` block receives: its own canonical ground effects, bounded by the flags.
    pub fn for_test(checked: &Checked, index: usize, allowance: &Allowance) -> Self {
        let world = checked.world();
        let effects = canonical(world, &checked.effects().tests[index].ground);
        let bounds = allowance.bounds(world, &effects);
        Self {
            root: RootGrant { effects, bounds },
            #[cfg(not(target_family = "wasm"))]
            components: allowance.components.clone(),
        }
    }

    /// The launch a run with no narrowing flags performs.
    pub fn unflagged(checked: &Checked) -> Self {
        Self {
            root: RootGrant {
                effects: granted(checked),
                bounds: Vec::new(),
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

    /// Whether the root holds `effect` or one nested under it.
    pub fn grants(&self, effect: &str) -> bool {
        self.root.effects.iter().any(|granted| {
            granted == effect
                || granted
                    .strip_prefix(effect)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
    }
}

/// Why a launch was refused, before anything ran.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LaunchRefusal {
    pub withheld: Withheld,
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
