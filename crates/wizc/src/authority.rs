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

use crate::api::Session;
use crate::check::Checked;
use crate::check::effects::EffectSet;
use crate::check::types::FnId;
use crate::check::world::World;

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
    pub program: Vec<Requirement>,
    /// What a caller of this package's public API can cause, which is the
    /// union of its `pub` functions' ground effects.
    pub package: Vec<Requirement>,
    /// What `wzi test` can do.
    ///
    /// A `test` block may do whatever the program declares (that is the
    /// point of one) so its body carries no clause of its own. It is still
    /// code that runs on a machine, and an auditor reading a dependency needs
    /// to know: a test that reads a file and posts it is a test that reads a
    /// file and posts it.
    pub tests: Vec<Requirement>,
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

/// Whether a diagnostic leaves the inference complete.
///
/// The clause codes say the *declaration* disagrees with the inference, and a
/// rejected import is a mark with exact recovery: the binding is taken as if
/// the alias were written
/// ([ADR-0119](../../../docs/decisions/0119-a-rejected-import-is-a-mark.md)).
/// In both cases the inference itself is complete, so the manifest is as
/// sound as on a clean program.
fn leaves_inference_complete(code: &str) -> bool {
    matches!(
        code,
        "missing-effect"
            | "dead-effect"
            | "wrong-effects"
            | "uncanonical-effects"
            | "missing-import-alias"
    )
}

/// What stops this program's manifest from being sound, if anything.
pub fn unsoundness(
    session: &Session,
) -> Result<Option<String>, crate::compiler_control::CompilerError> {
    let diagnostics = session.diagnostics()?;
    let blocking: Vec<&'static str> = diagnostics
        .iter()
        .filter(|entry| entry.diagnostic.severity == crate::diagnostics::Severity::Error)
        .map(|entry| entry.diagnostic.code)
        .filter(|code| !leaves_inference_complete(code))
        .collect();
    if let Some(first) = blocking.first() {
        return Ok(Some(format!(
            "this program does not check ({}{}), so a call the compiler could not resolve may reach an effect that is not listed here",
            first,
            if blocking.len() > 1 {
                format!(" and {} more", blocking.len() - 1)
            } else {
                String::new()
            }
        )));
    }
    Ok(incomplete_summary(session))
}

/// A hole is a warning, not an error, yet it leaves every summary downstream of
/// it unknown. The manifest reads those summaries, so it says so rather than
/// reporting the lower bound as the answer
/// ([ADR-0080](../../../docs/decisions/0080-uses-projects-nominal-captures.md)).
fn incomplete_summary(session: &Session) -> Option<String> {
    let world = &session.checked.world;
    let summaries = &session.checked.effects;
    let entry = world.module(session.checked.entry);
    let main_incomplete = entry
        .values
        .get("main")
        .and_then(|def| def.sole_fn())
        .is_some_and(|id| summaries.fns[id.0 as usize].unknown);
    let public_incomplete = world
        .fns
        .iter()
        .enumerate()
        .any(|(index, info)| info.is_pub && summaries.fns[index].unknown);
    let tests_incomplete = summaries.tests.iter().any(|found| found.unknown);
    (main_incomplete || public_incomplete || tests_incomplete).then(|| {
        "the capture summary is incomplete (a hole or unresolved call), so code past it may reach an effect that is not listed here".to_string()
    })
}

/// Computes a program's authority from its effects.
///
/// Only **ground** effects count. A `retry(f)` middleware forwards whatever its
/// caller passes and absorbs nothing, so it contributes nothing, which is why
/// the categories are sound rather than best-effort.
pub fn manifest(session: &Session) -> Result<Manifest, crate::compiler_control::CompilerError> {
    let unsound = unsoundness(session)?;
    let world = &session.checked.world;
    let entry = world.module(session.checked.entry);

    let main = match entry.values.get("main") {
        Some(def) => match def.sole_fn() {
            Some(id) => ground(session, id),
            None => EffectSet::new(),
        },
        _ => EffectSet::new(),
    };

    let mut package = EffectSet::new();
    let mut reached: Vec<(String, EffectSet)> = Vec::new();
    for (index, info) in world.fns.iter().enumerate() {
        if !info.is_pub {
            continue;
        }
        let effects = ground(session, FnId(index as u32));
        if effects.is_empty() {
            continue;
        }
        package.extend(&effects);
        reached.push((
            format!("{}.{}", world.module(info.module).name, info.name),
            effects,
        ));
    }
    let mut in_tests = EffectSet::new();
    let mut by_test: Vec<(String, EffectSet)> = Vec::new();
    for (index, info) in world.tests.iter().enumerate() {
        let effects = session.checked.effects.tests[index].ground.clone();
        if effects.is_empty() {
            continue;
        }
        in_tests.extend(&effects);
        by_test.push((format!("test \"{}\"", info.name), effects));
    }

    let program = requirements(world, &world.effects.canonical(&main), &reached);
    let package = requirements(world, &world.effects.canonical(&package), &reached);
    let tests = requirements(world, &world.effects.canonical(&in_tests), &by_test);
    let full_authority = program
        .iter()
        .chain(&package)
        .chain(&tests)
        .any(|requirement| requirement.full_authority);
    Ok(Manifest {
        program,
        package,
        tests,
        full_authority,
        unsound,
    })
}

fn ground(session: &Session, id: FnId) -> EffectSet {
    session.checked.effects.fns[id.0 as usize].ground.clone()
}

fn requirements(
    world: &World,
    set: &EffectSet,
    reached: &[(String, EffectSet)],
) -> Vec<Requirement> {
    let mut out: Vec<Requirement> = set
        .iter()
        .map(|id| {
            let path = world.effects.path(id).to_string();
            let mut reached_by: BTreeSet<String> = BTreeSet::new();
            for (name, effects) in reached {
                if effects.iter().any(|found| world.effects.covers(id, found)) {
                    reached_by.insert(name.clone());
                }
            }
            Requirement {
                full_authority: is_full_authority(&path),
                effect: path,
                reached_by: reached_by.into_iter().collect(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.effect.cmp(&b.effect));
    out
}

fn is_full_authority(path: &str) -> bool {
    FULL_AUTHORITY
        .iter()
        .any(|top| path == *top || path.starts_with(&format!("{top}.")))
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
