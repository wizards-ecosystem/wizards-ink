pub use wizir::prelude::{CAPABILITIES, Capability, capability, holds_authority};

use super::TypeDef;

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
