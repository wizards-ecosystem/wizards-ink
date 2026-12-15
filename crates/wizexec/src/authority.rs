//! What a launch grants, as the runtime holds it: the root, its bounds, the native reaches, and the audit of what ran.

use std::collections::BTreeSet;

use wizir::foreign::evidence::EvidenceClass;

mod allowance;
pub mod audit;
pub mod record;
pub use allowance::{Allowance, AllowanceError, AmbientUse, LaunchRefusal, Withheld, within};
pub use audit::{AuditDriver, AuditLog, AuditReport, Enforcer};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct NativeReach {
    pub binding: String,
    pub class: EvidenceClass,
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

/// One scoped entry of the root: the effect and the target the launch narrowed it to.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Bound {
    pub effect: String,
    pub target: String,
}

/// The effects the entry's code reaches and the bounds the allowance put on them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RootGrant {
    effects: Vec<String>,
    bounds: Vec<Bound>,
}

impl RootGrant {
    pub fn new(effects: Vec<String>, bounds: Vec<Bound>) -> Self {
        Self { effects, bounds }
    }

    pub fn effects(&self) -> &[String] {
        &self.effects
    }

    pub fn bounds(&self) -> &[Bound] {
        &self.bounds
    }

    pub(crate) fn storage_bytes(&self) -> usize {
        let effects = self
            .effects
            .capacity()
            .saturating_mul(std::mem::size_of::<String>());
        let effects = self.effects.iter().fold(effects, |bytes, effect| {
            bytes.saturating_add(effect.capacity())
        });
        let bounds = self
            .bounds
            .capacity()
            .saturating_mul(std::mem::size_of::<Bound>());
        self.bounds
            .iter()
            .fold(effects.saturating_add(bounds), |bytes, bound| {
                bytes
                    .saturating_add(bound.effect.capacity())
                    .saturating_add(bound.target.capacity())
            })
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
    /// A launch that opens no component: the root, the native bindings it announces and the bindings whose libraries it opens.
    pub fn new(root: RootGrant, natives: Vec<NativeReach>, opens: BTreeSet<(u32, u32)>) -> Self {
        Self {
            root,
            natives,
            opens,
            #[cfg(not(target_family = "wasm"))]
            components: None,
        }
    }

    /// The native bindings the flags granted that the entry reaches, each announced before `main`.
    pub fn natives(&self) -> &[NativeReach] {
        &self.natives
    }

    /// Whether this launch opens the library of the binding declared as `item` of `module`.
    pub fn opens(&self, module: u32, item: u32) -> bool {
        self.opens.contains(&(module, item))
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
        self.root.effects.iter().any(|granted| {
            granted == effect
                || granted
                    .strip_prefix(effect)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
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
