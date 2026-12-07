//! What a program may do: manifests derived from the effect system, and the launch flags that shrink it.
//! A flag is enforced entirely before `main`, since the effects a run can have are the ones its clause proves.

use std::collections::BTreeSet;

use wizir::language::{self, Target};

use crate::api::{CallableFacts, Location, Session};
use crate::check::Checked;
use crate::check::effects::{EffectSet, FnEffects};
use crate::check::types::ModuleId;
use crate::check::world::{STD_MODULES, World};
use crate::compiler_control::{CompilerError, CompilerRequest, publish_default};
use crate::foreign::evidence::{EvidenceClass, ForeignId};
use crate::project::ModuleData;

pub mod audit;
pub use audit::{AuditDriver, AuditLog, AuditReport, Enforcer};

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

/// What a launch was allowed to do; `None` means every effect the program declares.
#[derive(Clone, Default, Debug)]
pub struct Allowance {
    pub effects: Option<BTreeSet<String>>,
    scoped: Vec<(String, String)>,
    /// The native bindings `--allow native:<module>.<binding>` names, which nothing else grants.
    natives: Vec<String>,
    #[cfg(not(target_family = "wasm"))]
    components: Option<crate::foreign::sources::Sources>,
}

/// The grant form of a native binding, which is no effect: no grant confines native code ([ADR-0208], [ADR-0212]).
const NATIVE: &str = "native";

impl Allowance {
    /// Where the program's locked libraries and components are read from; a test launch hands them on.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn with_locked(mut self, sources: Option<crate::foreign::sources::Sources>) -> Self {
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
        let mut natives = Vec::new();
        for grant in allow {
            let Some((effect, target)) = grant.split_once(':') else {
                if grant == NATIVE {
                    return Err(AllowanceError::Target {
                        grant: grant.clone(),
                        reason: "`native` names one binding: write `native:<module>.<binding>`"
                            .to_string(),
                    });
                }
                if world.effects.lookup(grant).is_none() {
                    return Err(AllowanceError::Unknown(grant.clone()));
                }
                effects.insert(grant.clone());
                continue;
            };
            if effect == NATIVE {
                native_target(grant, target)?;
                if !natives.iter().any(|held| held == target) {
                    natives.push(target.to_string());
                }
                continue;
            }
            let forms: Vec<Target> = language::effects()
                .iter()
                .filter(|standard| within(standard.path, effect))
                .map(|standard| standard.target)
                .collect();
            if !forms.is_empty() && forms.iter().all(|form| *form == Target::None) {
                return Err(AllowanceError::NoTarget(effect.to_string()));
            }
            if world.effects.lookup(effect).is_none() {
                return Err(AllowanceError::Unknown(effect.to_string()));
            }
            check_target(grant, effect, &forms, target)?;
            let entry = (effect.to_string(), target.to_string());
            if !scoped.contains(&entry) {
                scoped.push(entry);
            }
        }
        scoped.sort();
        natives.sort();
        Ok(Self {
            #[cfg(not(target_family = "wasm"))]
            components: None,
            effects: Some(effects),
            scoped,
            natives,
        })
    }

    /// The bindings the `native:` grants name that `needed` reaches, and the grants that name none of them.
    pub fn native_grants<'needed>(
        &self,
        world: &World,
        modules: &[ModuleData],
        needed: impl IntoIterator<Item = &'needed FnEffects>,
    ) -> (Vec<NativeReach>, Vec<String>) {
        let mut reached = native_reaches(world, modules, needed);
        reached.retain(|reach| self.natives.contains(&reach.binding));
        let unmatched = self
            .natives
            .iter()
            .filter(|grant| !reached.iter().any(|reach| &reach.binding == *grant))
            .cloned()
            .collect();
        (reached, unmatched)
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
    /// A scoped grant bounds a capability, so it never covers an ambient use of its effect,
    /// and a restricted launch runs a native reach of either class only when a flag names its binding.
    pub fn missing(&self, world: &World, modules: &[ModuleData], needed: &FnEffects) -> Withheld {
        let Some(granted) = &self.effects else {
            return Withheld::default();
        };
        let mut native = native_reaches(world, modules, [needed]);
        native.retain(|reach| !self.natives.contains(&reach.binding));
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
        Withheld {
            effects,
            ambient,
            native,
            unmatched: Vec::new(),
            unknown: needed.unknown,
        }
    }

    /// The bindings `needed` reaches that a `native:` grant names, and the declarations, by module and item, a launch for it opens:
    /// each one it reaches when open, only the granted ones when restricted, so no other library is loaded ([ADR-0223]).
    fn opens<'module, 'needed>(
        &self,
        world: &World,
        ast: impl Fn(usize) -> Option<&'module crate::ast::Module>,
        needed: impl IntoIterator<Item = &'needed FnEffects>,
    ) -> (Vec<NativeReach>, BTreeSet<(u32, u32)>) {
        let sites = native_sites(world, ast, needed);
        let opens = sites
            .iter()
            .filter(|(reach, _)| self.effects.is_none() || self.natives.contains(&reach.binding))
            .map(|(_, item)| *item)
            .collect();
        let mut granted: Vec<NativeReach> = sites
            .into_iter()
            .map(|(reach, _)| reach)
            .filter(|reach| self.natives.contains(&reach.binding))
            .collect();
        granted.dedup();
        (granted, opens)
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

/// The native bindings `needed` reaches, once each, named as `--allow native:` spells them.
fn native_reaches<'needed>(
    world: &World,
    modules: &[ModuleData],
    needed: impl IntoIterator<Item = &'needed FnEffects>,
) -> Vec<NativeReach> {
    let mut reaches: Vec<NativeReach> =
        native_sites(world, |at| modules.get(at).map(ModuleData::ast), needed)
            .into_iter()
            .map(|(reach, _)| reach)
            .collect();
    reaches.dedup();
    reaches
}

/// Each native binding `needed` reaches, with the module and item of its declaration, sorted by reach.
fn native_sites<'module, 'needed>(
    world: &World,
    ast: impl Fn(usize) -> Option<&'module crate::ast::Module>,
    needed: impl IntoIterator<Item = &'needed FnEffects>,
) -> Vec<(NativeReach, (u32, u32))> {
    let mut sites: Vec<_> = needed
        .into_iter()
        .flat_map(|effects| effects.evidence.iter())
        .filter(|entry| {
            matches!(
                entry.class,
                EvidenceClass::TrustedNative | EvidenceClass::OpaqueNative
            )
        })
        .map(|entry| {
            let reach = NativeReach {
                binding: binding_path(world, &ast, entry.via),
                class: entry.class,
            };
            (reach, (entry.via.module, entry.via.item))
        })
        .collect();
    sites.sort();
    sites.dedup();
    sites
}

/// The binding a reach names, as `--allow native:` spells it: its module's path and the declaration's name.
fn binding_path<'module>(
    world: &World,
    ast: &impl Fn(usize) -> Option<&'module crate::ast::Module>,
    via: ForeignId,
) -> String {
    let module = &world.module(ModuleId(via.module)).name;
    let declared = (via.module as usize)
        .checked_sub(STD_MODULES)
        .and_then(ast)
        .and_then(|module| module.items.get(via.item as usize));
    match declared {
        Some(crate::ast::Item::Foreign(def)) => format!("{module}.{}", def.name.text),
        _ => format!("{module}.<item {}>", via.item),
    }
}

/// A native binding a program reaches, with the class its `trust` clause names.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct NativeReach {
    pub binding: String,
    pub class: EvidenceClass,
}

/// What a launch was refused: effects no flag covers, ambient uses that only a scoped flag covers,
/// native bindings no flag names, `native:` grants that name no binding the program reaches, and code whose effects are not known.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Withheld {
    pub effects: Vec<String>,
    pub ambient: Vec<AmbientUse>,
    pub native: Vec<NativeReach>,
    pub unmatched: Vec<String>,
    pub unknown: bool,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct AmbientUse {
    pub effect: String,
    pub grant: String,
}

impl Withheld {
    pub fn is_empty(&self) -> bool {
        self.effects.is_empty()
            && self.ambient.is_empty()
            && self.native.is_empty()
            && self.unmatched.is_empty()
            && !self.unknown
    }

    pub fn absorb(&mut self, other: Self) {
        self.effects.extend(other.effects);
        self.effects.sort();
        self.effects.dedup();
        self.ambient.extend(other.ambient);
        self.ambient.sort();
        self.ambient.dedup();
        self.native.extend(other.native);
        self.native.sort();
        self.native.dedup();
        self.unmatched.extend(other.unmatched);
        self.unmatched.sort();
        self.unmatched.dedup();
        self.unknown |= other.unknown;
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
                "error: {subject} {verb} {}, which you did not allow\n  = help: add {flags}, or drop the flags to grant everything it declares",
                self.effects.join(", ")
            ));
        }
        for used in &self.ambient {
            lines.push(format!(
                "error: {subject} {verb} {} ambiently, and `--allow {}` bounds only a capability\n  = help: pass a capability to the code that needs {}, or allow `{}` without a target",
                used.effect, used.grant, used.effect, used.effect
            ));
        }
        for reach in &self.native {
            lines.push(format!(
                "error: {subject} {verb} the {} binding `{}`, {}, and you did not allow it\n  = help: add --allow native:{}, or drop the flags to grant everything it declares",
                reach.class.name(),
                reach.binding,
                reach.hazard(),
                reach.binding
            ));
        }
        for grant in &self.unmatched {
            lines.push(format!(
                "error: `--allow native:{grant}` names no binding {subject} {verb}\n  = help: drop the flag, or name a binding as `wzi capabilities` lists it"
            ));
        }
        if self.unknown {
            lines.push(format!(
                "error: {subject} {verb} code whose effects are not fully known, so no grant can be shown to cover it\n  = help: fix the errors `wzi check` reports, or drop the flags to grant everything it declares"
            ));
        }
        lines.join("\n")
    }
}

impl NativeReach {
    /// Why a restricted launch needs a flag for it, in the words every frontend uses.
    pub fn hazard(&self) -> &'static str {
        match self.class {
            EvidenceClass::OpaqueNative => "which runs with full host authority",
            _ => "whose contract the launch trusts and cannot confine",
        }
    }
}

/// A target fits a grant when it fits the form of some standard effect the grant covers; a refusal gives the first form's reason.
fn check_target(
    grant: &str,
    effect: &str,
    forms: &[Target],
    target: &str,
) -> Result<(), AllowanceError> {
    let refuse = |reason: String| AllowanceError::Target {
        grant: grant.to_string(),
        reason,
    };
    if target.is_empty() {
        return Err(refuse("the target is empty".to_string()));
    }
    let mut first = None;
    for form in forms {
        match fits(*form, effect, target) {
            Ok(()) => return Ok(()),
            Err(reason) => {
                first.get_or_insert(reason);
            }
        }
    }
    let reason = first.unwrap_or_else(|| "this effect has no target form yet".to_string());
    Err(refuse(reason))
}

fn fits(form: Target, effect: &str, target: &str) -> Result<(), String> {
    match form {
        Target::None => Err(format!("`{effect}` takes no target")),
        Target::Executable if target.contains('\0') => {
            Err("an executable cannot contain NUL".to_string())
        }
        Target::Path | Target::Executable => Ok(()),
        Target::Host => match net_target(target) {
            None => Err(format!(
                "`{effect}` takes a host, `host:port` or `[address]:port`"
            )),
            Some(_) => Ok(()),
        },
        Target::HostAndPort => match net_target(target) {
            Some((_, Some(_))) => Ok(()),
            _ => Err(format!("`{effect}` takes a host and a port")),
        },
        Target::Variables if target.split(',').all(identifier) => Ok(()),
        Target::Variables => Err(format!(
            "`{effect}` takes variable names separated by commas"
        )),
    }
}

fn native_target(grant: &str, target: &str) -> Result<(), AllowanceError> {
    let reason = if target.is_empty() {
        "the target is empty"
    } else if target.contains('.') && target.split('.').all(identifier) {
        return Ok(());
    } else {
        "`native` takes a binding as `<module>.<binding>`"
    };
    Err(AllowanceError::Target {
        grant: grant.to_string(),
        reason: reason.to_string(),
    })
}

fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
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
    natives: Vec<NativeReach>,
    /// The binding declarations, by module and item, whose libraries this launch opens.
    opens: BTreeSet<(u32, u32)>,
    #[cfg(not(target_family = "wasm"))]
    components: Option<crate::foreign::sources::Sources>,
}

impl Launch {
    /// A program with no entry gets an empty root; whether that is a usage error is the caller's call.
    pub fn authorize(
        checked: &Checked,
        modules: &[ModuleData],
        allowance: &Allowance,
    ) -> Result<Self, LaunchRefusal> {
        let needed = required(checked);
        let mut withheld = needed
            .map(|needed| allowance.missing(checked.world(), modules, needed))
            .unwrap_or_default();
        let (_, unmatched) = allowance.native_grants(checked.world(), modules, needed);
        withheld.unmatched = unmatched;
        if !withheld.is_empty() {
            return Err(LaunchRefusal { withheld });
        }
        let (natives, opens) = allowance.opens(
            checked.world(),
            |at| modules.get(at).map(ModuleData::ast),
            needed,
        );
        let effects = granted(checked);
        let bounds = allowance.bounds(checked.world(), &effects);
        Ok(Self {
            root: RootGrant { effects, bounds },
            natives,
            opens,
            #[cfg(not(target_family = "wasm"))]
            components: None,
        })
    }

    /// The native bindings the flags granted that the entry reaches, each announced before `main`.
    pub fn natives(&self) -> &[NativeReach] {
        &self.natives
    }

    /// Whether this launch opens the library of the binding declared as `item` of `module`.
    pub fn opens(&self, module: u32, item: u32) -> bool {
        self.opens.contains(&(module, item))
    }

    /// The root a `test` block receives: its own canonical ground effects, bounded by the flags, and its own granted bindings.
    pub fn for_test(
        checked: &Checked,
        units: &[crate::interp::ModuleUnit<'_>],
        index: usize,
        allowance: &Allowance,
    ) -> Self {
        let world = checked.world();
        let needed = &checked.effects().tests[index];
        let effects = canonical(world, &needed.ground);
        let bounds = allowance.bounds(world, &effects);
        let (natives, opens) =
            allowance.opens(world, |at| units.get(at).map(|unit| unit.ast), [needed]);
        Self {
            root: RootGrant { effects, bounds },
            natives,
            opens,
            #[cfg(not(target_family = "wasm"))]
            components: allowance.components.clone(),
        }
    }

    /// The launch a run with no narrowing flags performs.
    pub fn unflagged(checked: &Checked) -> Self {
        let (natives, opens) =
            Allowance::default().opens(checked.world(), |_| None, required(checked));
        Self {
            root: RootGrant {
                effects: granted(checked),
                bounds: Vec::new(),
            },
            natives,
            opens,
            #[cfg(not(target_family = "wasm"))]
            components: None,
        }
    }

    /// The unflagged launch of a compiled program, from what its image carries; an image carries no native reaches, so it opens no library.
    pub fn unflagged_for(program: &crate::vm::Program) -> Self {
        Self {
            root: RootGrant {
                effects: program.entry_effects.clone(),
                bounds: Vec::new(),
            },
            natives: Vec::new(),
            opens: BTreeSet::new(),
            #[cfg(not(target_family = "wasm"))]
            components: None,
        }
    }

    /// Where the program's components are read from and the digest the lock holds for each.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn with_components(mut self, sources: crate::foreign::sources::Sources) -> Self {
        self.components = Some(sources);
        self
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn components(&self) -> Option<&crate::foreign::sources::Sources> {
        self.components.as_ref()
    }

    pub fn root(&self) -> &RootGrant {
        &self.root
    }

    /// Whether the root holds `effect` or one nested under it.
    pub fn grants(&self, effect: &str) -> bool {
        self.root
            .effects
            .iter()
            .any(|granted| within(granted, effect))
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
    path == crate::check::world::AMBIENT
}

/// Whether holding `path` is holding every authority, so a manifest says so instead of listing it as a peer.
pub(super) fn is_full_authority(path: &str) -> bool {
    language::effects()
        .iter()
        .any(|effect| effect.full_authority && within(path, effect.path))
}

/// Whether `path` is the effect `outer` or one nested under it.
fn within(path: &str, outer: &str) -> bool {
    path == outer
        || path
            .strip_prefix(outer)
            .is_some_and(|tail| tail.starts_with('.'))
}

/// The effects the entry needs, canonical and sorted: what an unflagged launch grants.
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
