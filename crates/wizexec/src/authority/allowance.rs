//! The grants a launch was given and the launch derived from a verified program's own code under them ([ADR-0237]).

use std::collections::BTreeSet;

use wizir::code::Program;
use wizir::language::{self, Target};
use wizir::reach::{Entry, Reach, reach};

use super::{Bound, Launch, NativeReach, RootGrant, audit, net_target};

/// What a launch was allowed to do; `None` means every effect the program reaches.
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
    pub fn parse(allow: &[String], deny_all: bool) -> Result<Self, AllowanceError> {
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
                if !known(grant) {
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
            if forms.is_empty() {
                return Err(AllowanceError::Unknown(effect.to_string()));
            }
            if forms.iter().all(|form| *form == Target::None) {
                return Err(AllowanceError::NoTarget(effect.to_string()));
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

    /// Open when no flag narrowed the launch; restricted when any `--allow` or `--deny-all` did ([ADR-0187]).
    pub fn mode(&self) -> audit::Mode {
        if self.effects.is_none() {
            audit::Mode::Open
        } else {
            audit::Mode::Restricted
        }
    }

    /// Whether an effect is inside what was granted; `--allow fs` covers `fs.read`.
    pub fn permits(&self, effect: &str) -> bool {
        let Some(granted) = &self.effects else {
            return true;
        };
        granted.iter().any(|grant| within(effect, grant))
            || self.scoped.iter().any(|(grant, _)| within(effect, grant))
    }

    /// The bound each effect carries: none when an unscoped grant covers it, else the union of the scoped targets that do.
    fn bounds(&self, effects: &[String]) -> Vec<Bound> {
        let Some(granted) = &self.effects else {
            return Vec::new();
        };
        let mut bounds = Vec::new();
        for effect in effects {
            if granted.iter().any(|grant| within(effect, grant)) {
                if effect == "net.connect" {
                    for (grant, target) in &self.scoped {
                        if within(effect, grant) && target.starts_with("private@") {
                            bounds.push(Bound {
                                effect: effect.clone(),
                                target: target.clone(),
                            });
                        }
                    }
                    if bounds.iter().any(|bound| bound.effect == *effect) {
                        bounds.push(Bound {
                            effect: effect.clone(),
                            target: "*".to_string(),
                        });
                    }
                }
                continue;
            }
            for (grant, target) in &self.scoped {
                if within(effect, grant) {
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

    /// What `reach` needs and was not given. A scoped grant bounds a capability, so it never covers an ambient use of
    /// its effect; a restricted launch runs a native reach of either class only when a flag names its binding, and a
    /// `native:` flag that names no reached binding is refused.
    fn withheld(&self, reach: &Reach, reached: &[NativeReach]) -> Withheld {
        let Some(granted) = &self.effects else {
            return Withheld::default();
        };
        let effects = reach
            .effects
            .iter()
            .filter(|effect| !self.permits(effect))
            .map(|effect| (*effect).to_string())
            .collect();
        let mut ambient: Vec<AmbientUse> = reach
            .ambient
            .iter()
            .filter(|effect| !granted.iter().any(|grant| within(effect, grant)))
            .filter_map(|effect| {
                let (grant, target) = self
                    .scoped
                    .iter()
                    .find(|(grant, _)| within(effect, grant))?;
                Some(AmbientUse {
                    effect: (*effect).to_string(),
                    grant: format!("{grant}:{target}"),
                })
            })
            .collect();
        ambient.sort();
        ambient.dedup();
        let mut native: Vec<NativeReach> = reached
            .iter()
            .filter(|reach| !self.natives.contains(&reach.binding))
            .cloned()
            .collect();
        native.sort();
        native.dedup();
        let unmatched = self
            .natives
            .iter()
            .filter(|grant| !reached.iter().any(|reach| &reach.binding == *grant))
            .cloned()
            .collect();
        Withheld {
            effects,
            ambient,
            native,
            unmatched,
        }
    }
}

impl Launch {
    /// The launch of `fn main()` under `allowance`, derived from the program's code, or what it was refused; a program with
    /// no `main` gets an empty root, and whether that is a usage error is the caller's call.
    pub fn derive(program: &Program, allowance: &Allowance) -> Result<Self, LaunchRefusal> {
        let reach = reach(program, Entry::Main);
        let reached = reached_bindings(program, &reach);
        let withheld = allowance.withheld(&reach, &reached);
        if !withheld.is_empty() {
            return Err(LaunchRefusal { withheld });
        }
        Ok(granted(&reach, &reached, allowance))
    }

    /// The launch of `test` block `index`: what it reaches, bounded by the flags, with only its granted bindings; a test may
    /// do anything, so nothing is refused before it runs.
    pub fn derive_test(program: &Program, index: usize, allowance: &Allowance) -> Self {
        let reach = reach(program, Entry::Test(index));
        let reached = reached_bindings(program, &reach);
        let launch = granted(&reach, &reached, allowance);
        #[cfg(not(target_family = "wasm"))]
        if let Some(sources) = allowance.components.clone() {
            return launch.with_components(sources);
        }
        launch
    }

    /// The bindings the flags grant that the `selected` tests reach together, or what they were refused, before any runs.
    pub fn admit_tests(
        program: &Program,
        selected: &[usize],
        allowance: &Allowance,
    ) -> Result<Vec<NativeReach>, LaunchRefusal> {
        let mut together = Reach::default();
        for &index in selected {
            let reach = reach(program, Entry::Test(index));
            together.effects.extend(reach.effects);
            together.ambient.extend(reach.ambient);
            together.bindings.extend(reach.bindings);
        }
        let reached = reached_bindings(program, &together);
        let withheld = allowance.withheld(&together, &reached);
        if !withheld.is_empty() {
            return Err(LaunchRefusal { withheld });
        }
        Ok(granted(&together, &reached, allowance).natives)
    }

    /// The launch a run with no narrowing flags performs.
    pub fn unflagged_for(program: &Program) -> Self {
        let reach = reach(program, Entry::Main);
        let reached = reached_bindings(program, &reach);
        granted(&reach, &reached, &Allowance::default())
    }
}

/// The root `reach` gets under `allowance` and the bindings it opens: each one reached when open, only the granted ones
/// when restricted, so no other library is loaded ([ADR-0223]).
fn granted(reach: &Reach, reached: &[NativeReach], allowance: &Allowance) -> Launch {
    let effects: Vec<String> = reach
        .effects
        .iter()
        .map(|effect| (*effect).to_string())
        .collect();
    let bounds = allowance.bounds(&effects);
    let open = allowance.effects.is_none();
    let opens = reach
        .bindings
        .iter()
        .zip(reached)
        .filter(|(_, native)| open || allowance.natives.contains(&native.binding))
        .map(|(site, _)| *site)
        .collect();
    let mut natives: Vec<NativeReach> = reached
        .iter()
        .filter(|native| allowance.natives.contains(&native.binding))
        .cloned()
        .collect();
    natives.sort();
    natives.dedup();
    Launch::new(RootGrant::new(effects, bounds), natives, opens)
}

/// Each reached binding, in the order of `reach.bindings`, named as `--allow native:` spells it.
#[cfg(not(target_family = "wasm"))]
fn reached_bindings(program: &Program, reach: &Reach) -> Vec<NativeReach> {
    reach
        .bindings
        .iter()
        .map(|&(module, item)| {
            let declared = program
                .bindings
                .iter()
                .find(|site| site.module.0 == module && site.item == item);
            let module_name = program
                .world
                .modules
                .get(module as usize)
                .map_or("<module>", String::as_str);
            match declared {
                Some(site) => NativeReach {
                    binding: format!("{module_name}.{}", site.binding.name),
                    class: site.binding.class,
                },
                None => NativeReach {
                    binding: format!("{module_name}.<item {item}>"),
                    class: wizir::foreign::evidence::EvidenceClass::OpaqueNative,
                },
            }
        })
        .collect()
}

#[cfg(target_family = "wasm")]
fn reached_bindings(_: &Program, _: &Reach) -> Vec<NativeReach> {
    Vec::new()
}

/// Whether some effect the language defines is `name` or nested under it.
fn known(name: &str) -> bool {
    language::effects()
        .iter()
        .any(|effect| within(effect.path, name))
}

/// Whether `path` is the effect `outer` or one nested under it.
pub fn within(path: &str, outer: &str) -> bool {
    path == outer
        || path
            .strip_prefix(outer)
            .is_some_and(|tail| tail.starts_with('.'))
}

/// What a launch was refused: effects no flag covers, ambient uses that only a scoped flag covers, native bindings no
/// flag names, and `native:` grants that name no binding the program reaches.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Withheld {
    pub effects: Vec<String>,
    pub ambient: Vec<AmbientUse>,
    pub native: Vec<NativeReach>,
    pub unmatched: Vec<String>,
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
                "error: {subject} {verb} {}, which you did not allow\n  = help: add {flags}, or drop the flags for an open launch",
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
                "error: {subject} {verb} the {} binding `{}`, {}, and you did not allow it\n  = help: add --allow native:{}, or drop the flags for an open launch",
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
        lines.join("\n")
    }

    /// The refusal of one session entry, whose session holds no lock and takes its grants at the start.
    pub fn explain_session(&self) -> String {
        let mut lines = Vec::new();
        if !self.effects.is_empty() {
            let flags = self
                .effects
                .iter()
                .map(|effect| format!("--allow {effect}"))
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!(
                "error: this entry uses {}, which the session was not allowed\n  = help: start the session with {flags} to grant it",
                self.effects.join(", ")
            ));
        }
        for used in &self.ambient {
            lines.push(format!(
                "error: this entry uses {} ambiently, and `--allow {}` bounds only a capability\n  = help: pass a capability to the code that needs {}, or allow `{}` without a target",
                used.effect, used.grant, used.effect, used.effect
            ));
        }
        for reach in &self.native {
            lines.push(format!(
                "error: this entry uses the {} binding `{}`, {}, and the session was not allowed it\n  = help: a session holds no lock, so no binding loads in it: run the program with `wzi run --allow native:{}`",
                reach.class.name(),
                reach.binding,
                reach.hazard(),
                reach.binding
            ));
        }
        lines.join("\n")
    }
}

/// Why a launch was refused, before anything ran.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LaunchRefusal {
    pub withheld: Withheld,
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
                "`{effect}` takes a host, `host:port`, `[address]:port` or `private@host[:port]`"
            )),
            Some((_, _, true)) if effect != "net.connect" => {
                Err("only `net.connect` takes a private name".to_string())
            }
            Some(_) => Ok(()),
        },
        Target::HostAndPort => match net_target(target) {
            Some((_, Some(_), false)) => Ok(()),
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
