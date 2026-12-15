use super::abi::{Close, LayoutId};

/// A block's map describes one constructor. A buffer's map describes one element.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Scalar,
    Block,
    Text,
    Buffer,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub kind: Kind,
    pub first: u32,
    pub variants: u32,
    pub close: Option<Close>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload {
    pub bytes: u32,
    pub first: u32,
    pub pointers: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Table<'data> {
    pub layouts: &'data [Layout],
    pub payloads: &'data [Payload],
    pub offsets: &'data [u32],
}

impl<'data> Table<'data> {
    pub(super) fn payload(self, id: LayoutId, tag: u32) -> (Kind, usize, &'data [u32]) {
        let row = self.layouts[id.0 as usize];
        assert!(tag < row.variants);
        let payload = self.payloads[row.first as usize + tag as usize];
        let first = payload.first as usize;
        let offsets = &self.offsets[first..first + payload.pointers as usize];
        (row.kind, payload.bytes as usize, offsets)
    }
}
