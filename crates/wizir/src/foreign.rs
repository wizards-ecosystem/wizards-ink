//! What a program's foreign declarations hold, in the form the runtime calls through and the image carries.

pub mod binding;
pub mod declaration;
pub mod evidence;

/// The most arguments a native call or callback crosses, its context included.
pub const MAX_ARGUMENTS: usize = 8;

/// Why a boundary is outside what the compiler can call through, from ADR-0195 and ADR-0196.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    Shape,
    AggregateByValue,
    CallbackContext,
    AsyncCanonicalAbi,
    ImportKind,
}

impl Reason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shape => "shape",
            Self::AggregateByValue => "aggregate-by-value",
            Self::CallbackContext => "callback-context",
            Self::AsyncCanonicalAbi => "async-canonical-abi",
            Self::ImportKind => "import-kind",
        }
    }
}
