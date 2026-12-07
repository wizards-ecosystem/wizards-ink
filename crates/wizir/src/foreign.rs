//! What a program's foreign declarations hold, in the form the runtime calls through and the image carries.

pub mod binding;
pub mod declaration;
pub mod evidence;

/// The most arguments a native call or callback crosses, its context included.
pub const MAX_ARGUMENTS: usize = 8;
