use super::abi::{CallbackEntry, Close, LayoutId};
use super::sites::{Name, Site};

/// A block's map describes one constructor. A buffer's map describes one element.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Scalar,
    Erased,
    Boxed,
    Dictionary,
    Block,
    Variant,
    Desc,
    Denial,
    Arena,
    Graph,
    Text,
    Buffer,
    Bytes,
    Map,
    Set,
    Deque,
    Heap,
    Callable,
    Bridge,
    Task,
    Channel,
    Fault,
    Handle,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repr {
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    U128,
    Float,
    F32,
    F64,
    Pointer,
    Sequence,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub layout: LayoutId,
    pub offset: u32,
    pub repr: Repr,
    pub label: Name,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub repr: Repr,
    pub boxed: LayoutId,
    /// The bridge that holds another function type's value at this one.
    pub bridge: LayoutId,
    pub kind: Kind,
    pub first: u32,
    pub variants: u32,
    pub nominal: u32,
    pub host_release: u32,
    pub close: Option<Close>,
    /// How a function type's value is called with packed arguments, or a bridge's own code.
    pub callback: Option<CallbackEntry>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload {
    pub bytes: u32,
    pub first: u32,
    pub pointers: u32,
    pub slot_start: u32,
    pub slot_count: u32,
    pub name: Name,
}

impl Payload {
    pub const UNINHABITED_BYTES: u32 = 0;
}

#[derive(Clone, Copy, Debug)]
pub struct Table<'data> {
    pub layouts: &'data [Layout],
    pub payloads: &'data [Payload],
    pub offsets: &'data [u32],
    pub slots: &'data [Slot],
    pub names: &'data str,
    pub sites: &'data [Site],
}

impl<'data> Table<'data> {
    fn inhabited_variant(self, id: LayoutId, tag: u32) -> Option<(Kind, Payload)> {
        let row = self.layouts[id.0 as usize];
        if tag >= row.variants {
            return None;
        }
        let payload = self.payloads[row.first as usize + tag as usize];
        if matches!(row.kind, Kind::Variant | Kind::Desc)
            && payload.bytes == Payload::UNINHABITED_BYTES
        {
            return None;
        }
        Some((row.kind, payload))
    }

    pub(super) fn variant(self, id: LayoutId, tag: u32) -> (Kind, Payload) {
        self.inhabited_variant(id, tag)
            .expect("a live object has an inhabited tag")
    }

    pub(super) fn slots(self, id: LayoutId, tag: u32) -> &'data [Slot] {
        let (_, payload) = self.variant(id, tag);
        let first = payload.slot_start as usize;
        &self.slots[first..first + payload.slot_count as usize]
    }

    pub(super) fn payload(self, id: LayoutId, tag: u32) -> (Kind, usize, &'data [u32]) {
        self.inhabited_payload(id, tag)
            .expect("a live object has an inhabited tag")
    }

    pub(super) fn inhabited_payload(
        self,
        id: LayoutId,
        tag: u32,
    ) -> Option<(Kind, usize, &'data [u32])> {
        let (kind, payload) = self.inhabited_variant(id, tag)?;
        let first = payload.first as usize;
        let offsets = &self.offsets[first..first + payload.pointers as usize];
        Some((kind, payload.bytes as usize, offsets))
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
    pub slots: *const Slot,
    pub slot_count: usize,
    pub names: *const u8,
    pub name_bytes: usize,
    pub sites: *const Site,
    pub site_count: usize,
}

impl StaticTable {
    /// # Safety
    /// All arrays and every referenced closer are immutable and live for
    /// the borrow. Names are UTF-8 with offsets on character boundaries. Each pointer is non-null and aligned, even for an empty array.
    pub unsafe fn table(&self) -> Table<'_> {
        // SAFETY: Each pointer and length are supplied together by the object writer.
        unsafe {
            Table {
                layouts: std::slice::from_raw_parts(self.layouts, self.layout_count),
                payloads: std::slice::from_raw_parts(self.payloads, self.payload_count),
                offsets: std::slice::from_raw_parts(self.offsets, self.offset_count),
                slots: std::slice::from_raw_parts(self.slots, self.slot_count),
                names: std::str::from_utf8_unchecked(std::slice::from_raw_parts(
                    self.names,
                    self.name_bytes,
                )),
                sites: std::slice::from_raw_parts(self.sites, self.site_count),
            }
        }
    }
}
