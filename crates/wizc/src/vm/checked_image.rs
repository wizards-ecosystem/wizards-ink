//! An image this process did not compile, run only for the checked source it declares (ADR-0230 item 8).

use std::fmt;

use crate::check::Checked;
use crate::interp::ModuleUnit;
use crate::vm::code::Program;
use crate::vm::image::{ImageError, decode};

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CheckedImageError {
    Image(ImageError),
    /// A verified image whose named part is not what the checked source it was presented with declares.
    Mismatch(&'static str),
}

impl fmt::Display for CheckedImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Image(error) => write!(formatter, "{error}"),
            Self::Mismatch(part) => write!(
                formatter,
                "the image does not match the checked source in its {part}"
            ),
        }
    }
}

impl std::error::Error for CheckedImageError {}

/// The verified program of `bytes` when its foreign declarations, entry effects, `main` and module locations are
/// the checked source's; the caller computes the launch from the source, never from the image.
pub fn decode_for(
    bytes: &[u8],
    checked: &Checked,
    units: &[ModuleUnit<'_>],
) -> Result<Program, CheckedImageError> {
    let program = decode(bytes).map_err(CheckedImageError::Image)?;
    #[cfg(not(target_family = "wasm"))]
    {
        if program.bindings != super::compile::binding_sites(units) {
            return Err(CheckedImageError::Mismatch("binding declarations"));
        }
        if program.components != super::compile::component_sites(units) {
            return Err(CheckedImageError::Mismatch("component declarations"));
        }
    }
    if program.entry_effects != crate::authority::granted(checked) {
        return Err(CheckedImageError::Mismatch("entry effects"));
    }
    if program.main.map(|entry| entry.abi) != checked.main_entry().map(|entry| entry.abi) {
        return Err(CheckedImageError::Mismatch("entry"));
    }
    let locations = super::compile::source_locations(checked, units);
    if !program.locations.parts().eq(locations.parts()) {
        return Err(CheckedImageError::Mismatch("module locations"));
    }
    Ok(program)
}
