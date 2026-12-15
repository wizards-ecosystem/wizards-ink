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

#[repr(C)]
#[derive(Debug)]
pub struct StaticTable {
    pub layouts: *const Layout,
    pub layout_count: usize,
    pub payloads: *const Payload,
    pub payload_count: usize,
    pub offsets: *const u32,
    pub offset_count: usize,
}

impl StaticTable {
    /// # Safety
    /// All three arrays and every referenced closer are immutable and live for
    /// the borrow. Each pointer is non-null and aligned, even for an empty array.
    pub unsafe fn table(&self) -> Table<'_> {
        // SAFETY: Each pointer and length are supplied together by the object writer.
        unsafe {
            Table {
                layouts: std::slice::from_raw_parts(self.layouts, self.layout_count),
                payloads: std::slice::from_raw_parts(self.payloads, self.payload_count),
                offsets: std::slice::from_raw_parts(self.offsets, self.offset_count),
            }
        }
    }
}
