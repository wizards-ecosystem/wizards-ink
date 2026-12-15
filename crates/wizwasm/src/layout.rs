use wizrt::{ExecutionLimits, Image, MAX_ARTIFACT_BYTES};

use crate::EmitError;

pub(super) const SLOT: u32 = 8;
pub(super) const RECORD: u32 = 12;

pub(super) struct Layout {
    pub data: Vec<u8>,
    pub registers: u32,
    pub stack: u32,
    pub end: u32,
}

impl Layout {
    pub(super) fn new(image: &Image) -> Result<Self, EmitError> {
        // Slot zero is the panic slice. The remaining descriptors are in the image's
        // canonical UTF-8 order, so comparisons use the same indices as string loads.
        let descriptors = (image.strings().len() + 1) * SLOT as usize;
        let mut size = descriptors;
        for string in image.strings() {
            size += string.len() + 1;
            if size > MAX_ARTIFACT_BYTES {
                return Err(EmitError::Size);
            }
        }
        let mut data = Vec::with_capacity(size);
        data.resize(descriptors, 0);
        for (index, text) in image.strings().iter().enumerate() {
            let at = (index + 1) * SLOT as usize;
            let address = data.len() as u32;
            data[at..at + 4].copy_from_slice(&address.to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&(text.len() as u32).to_le_bytes());
            data.extend_from_slice(text.as_bytes());
            data.push(b'\n');
        }
        let registers = (size as u32).next_multiple_of(SLOT);
        let stack = registers + SLOT * ExecutionLimits::DEFAULT_MAX_LIVE_REGISTERS as u32;
        let end = stack + RECORD * (ExecutionLimits::DEFAULT_MAX_FRAMES as u32 - 1);
        Ok(Self {
            data,
            registers,
            stack,
            end,
        })
    }
}
