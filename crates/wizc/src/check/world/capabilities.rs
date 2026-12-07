use wizir::prelude::{
    CAPS, CLOCK, CONSOLE, DIR, HOST, REVOKER, RUNNER, SECRETS_SOURCE, SOURCE, VARS,
};

use super::TypeDef;
use crate::check::types::StructId;

/// A type that is authority to hold: the name it is written with and the effect namespace it grants, empty for the root, which grants what its launch did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Capability {
    pub id: StructId,
    pub name: &'static str,
    pub effect: &'static str,
}

/// Every type that is authority to hold and may be delegated: each crosses into a task only inside `Delegated`.
pub const CAPABILITIES: [Capability; 9] = [
    Capability {
        id: CAPS,
        name: "Caps",
        effect: "",
    },
    Capability {
        id: DIR,
        name: "fs.Dir",
        effect: "fs",
    },
    Capability {
        id: VARS,
        name: "env.Vars",
        effect: "env",
    },
    Capability {
        id: CLOCK,
        name: "time.Clock",
        effect: "time",
    },
    Capability {
        id: SOURCE,
        name: "random.Source",
        effect: "random",
    },
    Capability {
        id: CONSOLE,
        name: "io.Console",
        effect: "io",
    },
    Capability {
        id: RUNNER,
        name: "process.Runner",
        effect: "process",
    },
    Capability {
        id: SECRETS_SOURCE,
        name: "secrets.Source",
        effect: "secrets",
    },
    Capability {
        id: HOST,
        name: "net.Host",
        effect: "net",
    },
];

pub fn capability(id: StructId) -> Option<Capability> {
    CAPABILITIES.into_iter().find(|held| held.id == id)
}

/// Whether a value of the struct is authority: a capability, or the right to revoke one.
pub fn holds_authority(id: StructId) -> bool {
    id == REVOKER || capability(id).is_some()
}

/// What an opaque compiler-owned nominal answers outside its module, where a declared one answers from its fields.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sealed {
    pub transfer: bool,
    pub show: bool,
    /// Not `Copy`, though it is no resource.
    pub affine: bool,
    /// Keeps every trait its fields give it, as a graph domain's handle does ([ADR-0206]).
    pub structural: bool,
    /// Of those, keeps no `Ord`: a domain's slots have no order.
    pub domain: bool,
}

impl Sealed {
    pub(super) const NONE: Self = Self {
        transfer: false,
        show: false,
        affine: false,
        structural: false,
        domain: false,
    };
}

/// The compiler-owned type a bare name means in every module.
pub(super) fn standard_nominal(name: &str) -> Option<TypeDef> {
    super::language::compiler_owned()
        .bare
        .iter()
        .find(|(known, _)| known == name)
        .map(|&(_, def)| def)
}
