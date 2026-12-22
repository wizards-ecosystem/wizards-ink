use std::fmt::{self, Write as _};
use std::mem::size_of;
use std::ptr;

use wizir::numeric::{FloatKind, RawFloat};

use super::Refused;
use super::abi::{self, Buffer, Header, Store, Text};
use super::layouts::{Kind, Repr, Slot, Table};
use super::text::text_str;

struct Output(String);

impl fmt::Write for Output {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
        self.0.push_str(text);
        Ok(())
    }
}

macro_rules! emit {
    ($out:expr, $($args:tt)*) => {
        write!($out, $($args)*).map_err(|_| Refused::Exhausted)?
    };
}

#[derive(Clone, Copy)]
struct Window {
    buffer: *const Buffer,
    start: u64,
    len: u64,
    stride: usize,
    repr: Repr,
    kind: Kind,
}

impl Window {
    unsafe fn element(self, index: u64) -> Result<*const u8, Refused> {
        let position = self.start.checked_add(index).ok_or(Refused::Exhausted)?;
        let offset = usize::try_from(position)
            .ok()
            .and_then(|position| position.checked_mul(self.stride))
            .and_then(|bytes| bytes.checked_add(size_of::<Buffer>()))
            .ok_or(Refused::Exhausted)?;
        // SAFETY: A verified sequence window lies within its initialized buffer.
        Ok(unsafe { self.buffer.cast::<u8>().add(offset) })
    }
}

#[derive(Clone, Copy)]
struct Arena {
    tag: Slot,
    tag_address: *const u8,
    marks: Window,
    values: Window,
}

enum Step<'data> {
    Value {
        repr: Repr,
        address: *const u8,
    },
    Fields {
        base: *const u8,
        slots: &'data [Slot],
        next: usize,
    },
    Elements {
        window: Window,
        next: u64,
    },
    Rows {
        store: *const Store,
        cursor: usize,
        ordered: Option<Vec<usize>>,
    },
    Bytes {
        window: Window,
        next: u64,
    },
    Domain {
        marks: Window,
        values: Window,
        ends: Option<Window>,
        next: u64,
    },
    Literal(&'static str),
}

struct Renderer<'data> {
    table: Table<'data>,
    out: Output,
    work: Vec<Step<'data>>,
}

impl<'data> Renderer<'data> {
    fn push(&mut self, step: Step<'data>) -> Result<(), Refused> {
        self.work.try_reserve(1).map_err(|_| Refused::Exhausted)?;
        self.work.push(step);
        Ok(())
    }

    fn value(&mut self, repr: Repr, address: *const u8) -> Result<(), Refused> {
        match repr {
            Repr::Unit
            | Repr::Bool
            | Repr::I8
            | Repr::I16
            | Repr::I32
            | Repr::I64
            | Repr::I128
            | Repr::U8
            | Repr::U16
            | Repr::U32
            | Repr::U64
            | Repr::U128
            | Repr::Float
            | Repr::F32
            | Repr::F64 => {
                // SAFETY: The caller supplies an initialized value of this scalar representation.
                unsafe {
                    match repr {
                        Repr::Unit => emit!(self.out, "()"),
                        Repr::Bool => emit!(self.out, "{}", read::<u8>(address) != 0),
                        Repr::I8 => emit!(self.out, "{}", read::<i8>(address)),
                        Repr::I16 => emit!(self.out, "{}", read::<i16>(address)),
                        Repr::I32 => emit!(self.out, "{}", read::<i32>(address)),
                        Repr::I64 => emit!(self.out, "{}", read::<i64>(address)),
                        Repr::I128 => emit!(self.out, "{}", wide(address) as i128),
                        Repr::U8 => emit!(self.out, "{}", read::<u8>(address)),
                        Repr::U16 => emit!(self.out, "{}", read::<u16>(address)),
                        Repr::U32 => emit!(self.out, "{}", read::<u32>(address)),
                        Repr::U64 => emit!(self.out, "{}", read::<u64>(address)),
                        Repr::U128 => emit!(self.out, "{}", wide(address)),
                        Repr::Float => emit!(self.out, "{:?}", read::<f64>(address)),
                        Repr::F32 => emit!(
                            self.out,
                            "{}",
                            RawFloat::from_bits(FloatKind::F32, u64::from(read::<u32>(address)))
                        ),
                        Repr::F64 => emit!(
                            self.out,
                            "{}",
                            RawFloat::from_bits(FloatKind::F64, read::<u64>(address))
                        ),
                        _ => unreachable!(),
                    }
                }
            }
            Repr::Pointer => {
                // SAFETY: The typed pointer slot contains a live object address.
                let object = unsafe { read::<*const Header>(address) };
                // SAFETY: The object is initialized for its layout and variant.
                let header = unsafe { &*object };
                let (kind, payload) = self.table.variant(header.layout, header.tag);
                match kind {
                    Kind::Boxed => {
                        let slot = self.table.slots(header.layout, 0)[0];
                        self.push(Step::Value {
                            repr: slot.repr,
                            address: object.cast::<u8>().wrapping_add(slot.offset as usize),
                        })?;
                    }
                    Kind::Channel => emit!(self.out, "channel"),
                    Kind::Task => emit!(self.out, "task"),
                    Kind::Handle
                        if self.table.layouts[header.layout.0 as usize].nominal
                            == wizir::prelude::SECRET.0 =>
                    {
                        emit!(self.out, "<redacted>");
                    }
                    Kind::Handle => emit!(self.out, "{}", payload.name.text(self.table.names)),
                    Kind::Fault => emit!(self.out, "fault"),
                    Kind::Callable => emit!(self.out, "{}", payload.name.text(self.table.names)),
                    Kind::Bridge => self.push(Step::Value {
                        repr: Repr::Pointer,
                        address: object
                            .cast::<u8>()
                            .wrapping_add(super::abi::BRIDGE_TARGET as usize),
                    })?,
                    Kind::Text => {
                        // SAFETY: Text bytes following the prefix are initialized UTF-8.
                        let text = unsafe { text_str(object.cast::<Text>()) };
                        emit!(self.out, "{text:?}");
                    }
                    Kind::Block | Kind::Variant | Kind::Desc => {
                        self.object_fields(object, kind, payload.name)?;
                    }
                    Kind::Denial => {
                        let slots = self.table.slots(header.layout, header.tag);
                        // SAFETY: The two grant descriptions are initialized text slots.
                        let (required, granted) =
                            unsafe { (text_field(object, slots[1]), text_field(object, slots[2])) };
                        emit!(
                            self.out,
                            "the capability you hold does not include {required}; it holds {granted}"
                        );
                    }
                    Kind::Arena => {
                        // SAFETY: The domain's named fields carry its tag and two valid windows.
                        let Some(arena) = unsafe { arena(self.table, object) }? else {
                            return self.object_fields(object, Kind::Block, payload.name);
                        };
                        emit!(self.out, "Arena(tag: ");
                        self.push(Step::Literal("])"))?;
                        self.push(Step::Domain {
                            marks: arena.marks,
                            values: arena.values,
                            ends: None,
                            next: 0,
                        })?;
                        self.push(Step::Literal(", ["))?;
                        self.push(Step::Value {
                            repr: arena.tag.repr,
                            address: arena.tag_address,
                        })?;
                    }
                    Kind::Graph => {
                        // SAFETY: The graph's named fields contain two arenas and endpoint pairs.
                        let Some((nodes, links, ends)) = unsafe { graph(self.table, object) }?
                        else {
                            return self.object_fields(object, Kind::Block, payload.name);
                        };
                        emit!(self.out, "Graph(tag: ");
                        self.push(Step::Literal("])"))?;
                        self.push(Step::Domain {
                            marks: links.marks,
                            values: links.values,
                            ends: Some(ends),
                            next: 0,
                        })?;
                        self.push(Step::Literal("], links: ["))?;
                        self.push(Step::Domain {
                            marks: nodes.marks,
                            values: nodes.values,
                            ends: None,
                            next: 0,
                        })?;
                        self.push(Step::Literal(", nodes: ["))?;
                        self.push(Step::Value {
                            repr: nodes.tag.repr,
                            address: nodes.tag_address,
                        })?;
                    }
                    Kind::Map | Kind::Set | Kind::Deque | Kind::Heap => {
                        let store = object.cast::<Store>();
                        // SAFETY: A live store has an initialized header and matching index.
                        let (open, ordered) = unsafe {
                            match kind {
                                Kind::Map if (*store).len == 0 => ("[:", None),
                                Kind::Map => ("[", None),
                                Kind::Set => ("Set([", None),
                                Kind::Deque => ("Deque([", None),
                                Kind::Heap => {
                                    ("Heap([", Some(super::queue::ordered(self.table, store)?))
                                }
                                _ => unreachable!(),
                            }
                        };
                        emit!(self.out, "{open}");
                        self.push(Step::Rows {
                            store,
                            cursor: 0,
                            ordered,
                        })?;
                    }
                    Kind::Scalar | Kind::Erased | Kind::Dictionary | Kind::Buffer | Kind::Bytes => {
                        unreachable!("a typed pointer names a value object")
                    }
                }
            }
            Repr::Sequence => {
                // SAFETY: The value is an initialized in-place sequence.
                let window = unsafe { window(self.table, address) }?;
                if window.kind == Kind::Bytes {
                    emit!(self.out, "Bytes[");
                    self.push(Step::Bytes { window, next: 0 })?;
                } else {
                    emit!(self.out, "[");
                    self.push(Step::Elements { window, next: 0 })?;
                }
            }
        }
        Ok(())
    }

    fn object_fields(
        &mut self,
        object: *const Header,
        kind: Kind,
        name: super::sites::Name,
    ) -> Result<(), Refused> {
        // SAFETY: The typed pointer names an initialized object.
        let header = unsafe { &*object };
        let slots = self.table.slots(header.layout, header.tag);
        let name = name.text(self.table.names);
        if name.is_empty() {
            emit!(self.out, "(");
        } else {
            emit!(self.out, "{name}");
            if matches!(kind, Kind::Variant | Kind::Desc) && slots.is_empty() {
                return Ok(());
            }
            emit!(self.out, "(");
        }
        self.push(Step::Fields {
            base: object.cast(),
            slots,
            next: 0,
        })
    }

    fn fields(
        &mut self,
        base: *const u8,
        slots: &'data [Slot],
        next: usize,
    ) -> Result<(), Refused> {
        let Some(slot) = slots.get(next) else {
            emit!(self.out, ")");
            return Ok(());
        };
        if next > 0 {
            emit!(self.out, ", ");
        }
        let label = slot.label.text(self.table.names);
        if !label.is_empty() {
            emit!(self.out, "{label}: ");
        }
        self.push(Step::Fields {
            base,
            slots,
            next: next + 1,
        })?;
        self.push(Step::Value {
            repr: slot.repr,
            // SAFETY: The slot offset is within the initialized object.
            address: unsafe { base.add(slot.offset as usize) },
        })
    }

    fn elements(&mut self, window: Window, next: u64) -> Result<(), Refused> {
        if next == window.len {
            emit!(self.out, "]");
            return Ok(());
        }
        if next != 0 {
            emit!(self.out, ", ");
        }
        self.push(Step::Elements {
            window,
            next: next + 1,
        })?;
        self.push(Step::Value {
            repr: window.repr,
            // SAFETY: The live window contains this initialized element.
            address: unsafe { window.element(next)? },
        })
    }

    fn rows(
        &mut self,
        store: *const Store,
        mut cursor: usize,
        ordered: Option<Vec<usize>>,
    ) -> Result<(), Refused> {
        // SAFETY: The renderer borrows the entire store and each live row until completion.
        unsafe {
            let layout = (*store).header.layout;
            let (kind, stride, _) = self.table.payload(layout, 0);
            let first = cursor == 0;
            let position = if let Some(order) = &ordered {
                let index = order.get(cursor).copied();
                cursor += 1;
                index
            } else {
                super::stores::next(store, &mut cursor)
            };
            let Some(index) = position else {
                let end = if kind == Kind::Map { "]" } else { "])" };
                emit!(self.out, "{end}");
                return Ok(());
            };
            if !first {
                emit!(self.out, ", ");
            }
            self.push(Step::Rows {
                store,
                cursor,
                ordered,
            })?;
            let base = super::stores::entry(store, stride, index);
            let slots = self.table.slots(layout, 0);
            for (i, slot) in slots.iter().enumerate().rev() {
                self.push(Step::Value {
                    repr: slot.repr,
                    address: base.add(slot.offset as usize),
                })?;
                if i > 0 {
                    self.push(Step::Literal(": "))?;
                }
            }
            Ok(())
        }
    }

    fn bytes(&mut self, window: Window, next: u64) -> Result<(), Refused> {
        if next == window.len {
            emit!(self.out, "]");
            return Ok(());
        }
        if next != 0 {
            emit!(self.out, " ");
        }
        // SAFETY: A Bytes buffer has one initialized byte at each window position.
        let byte = unsafe { read::<u8>(window.element(next)?) };
        emit!(self.out, "{byte:02x}");
        self.push(Step::Bytes {
            window,
            next: next + 1,
        })
    }

    fn domain(
        &mut self,
        marks: Window,
        values: Window,
        ends: Option<Window>,
        next: u64,
    ) -> Result<(), Refused> {
        if next == marks.len {
            return Ok(());
        }
        if next > 0 {
            emit!(self.out, ", ");
        }
        // SAFETY: Arena marks are Ints and its options are live typed objects.
        let mark = unsafe { read::<i64>(marks.element(next)?) };
        // SAFETY: A domain value slot contains a live Option object.
        let option = unsafe { read::<*const Header>(values.element(next)?) };
        // SAFETY: The Option object has a valid variant and initialized payload.
        let (variant, layout) = unsafe { ((*option).tag, (*option).layout) };
        assert_eq!(mark > 0, variant == 0);
        if variant == 0 {
            emit!(self.out, "{next}@{mark}: ");
            if let Some(ends) = ends {
                // SAFETY: A graph has two endpoints per link slot.
                let (source, target) = unsafe {
                    (
                        read::<i64>(ends.element(next * 2)?),
                        read::<i64>(ends.element(next * 2 + 1)?),
                    )
                };
                emit!(self.out, "{source} -> {target}: ");
            }
            let [slot] = self.table.slots(layout, 0) else {
                unreachable!("a live domain slot has one Option payload")
            };
            self.push(Step::Domain {
                marks,
                values,
                ends,
                next: next + 1,
            })?;
            self.push(Step::Value {
                repr: slot.repr,
                // SAFETY: The Option payload slot is initialized.
                address: unsafe { option.cast::<u8>().add(slot.offset as usize) },
            })?;
        } else {
            assert_eq!(variant, 1);
            if mark < 0 {
                emit!(self.out, "{next}@{}: vacant", mark.unsigned_abs());
            } else {
                emit!(self.out, "{next}: retired");
            }
            self.push(Step::Domain {
                marks,
                values,
                ends,
                next: next + 1,
            })?;
        }
        Ok(())
    }
}

/// # Safety
/// `value` addresses an initialized value of `repr`; all reachable objects, sequence windows,
/// the table and its names remain live for the render.
pub(super) unsafe fn render(
    table: Table<'_>,
    repr: Repr,
    value: *const u8,
) -> Result<String, Refused> {
    let mut renderer = Renderer {
        table,
        out: Output(String::new()),
        work: Vec::new(),
    };
    renderer.push(Step::Value {
        repr,
        address: value,
    })?;
    while let Some(step) = renderer.work.pop() {
        match step {
            Step::Value { repr, address } => renderer.value(repr, address)?,
            Step::Fields { base, slots, next } => renderer.fields(base, slots, next)?,
            Step::Elements { window, next } => renderer.elements(window, next)?,
            Step::Rows {
                store,
                cursor,
                ordered,
            } => renderer.rows(store, cursor, ordered)?,
            Step::Bytes { window, next } => renderer.bytes(window, next)?,
            Step::Domain {
                marks,
                values,
                ends,
                next,
            } => renderer.domain(marks, values, ends, next)?,
            Step::Literal(text) => emit!(renderer.out, "{text}"),
        }
    }
    Ok(renderer.out.0)
}

unsafe fn read<T: Copy>(address: *const u8) -> T {
    // SAFETY: A typed address carries initialized bytes for this scalar.
    unsafe { ptr::read_unaligned(address.cast::<T>()) }
}

unsafe fn wide(address: *const u8) -> u128 {
    // SAFETY: A 128-bit scalar has low and high 64-bit words at successive offsets.
    let (low, high) = unsafe { (read::<u64>(address), read::<u64>(address.add(8))) };
    u128::from(low) | (u128::from(high) << 64)
}

unsafe fn window(table: Table<'_>, address: *const u8) -> Result<Window, Refused> {
    // SAFETY: Sequence fields are pointer, start and length machine words.
    let (buffer, start, len) = unsafe {
        (
            read::<*const Buffer>(address.add(abi::SEQUENCE_BUFFER as usize)),
            read::<u64>(address.add(abi::SEQUENCE_START as usize)),
            read::<u64>(address.add(abi::SEQUENCE_LEN as usize)),
        )
    };
    // SAFETY: The live buffer has initialized layout metadata.
    let (id, initialized) = unsafe { ((*buffer).header.layout, (*buffer).len) };
    let (kind, stride, _) = table.payload(id, 0);
    assert!(matches!(kind, Kind::Buffer | Kind::Bytes));
    let [slot] = table.slots(id, 0) else {
        unreachable!("a sequence buffer has one element slot")
    };
    let end = start.checked_add(len).ok_or(Refused::Exhausted)?;
    assert!(end <= initialized);
    Ok(Window {
        buffer,
        start,
        len,
        stride,
        repr: slot.repr,
        kind,
    })
}

unsafe fn text_field<'value>(object: *const Header, slot: Slot) -> &'value str {
    assert_eq!(slot.repr, Repr::Pointer);
    // SAFETY: The named field is a live text pointer.
    let pointer = unsafe { read::<*const Text>(object.cast::<u8>().add(slot.offset as usize)) };
    // SAFETY: Text bytes are valid for the source object's lifetime.
    unsafe { text_str(pointer) }
}

fn named(table: Table<'_>, header: &Header, label: &str) -> Option<Slot> {
    table
        .slots(header.layout, header.tag)
        .iter()
        .find(|slot| slot.label.text(table.names) == label)
        .copied()
}

unsafe fn arena(table: Table<'_>, object: *const Header) -> Result<Option<Arena>, Refused> {
    // SAFETY: The caller passes a live typed domain object.
    let header = unsafe { &*object };
    let kind = table.variant(header.layout, header.tag).0;
    if kind != Kind::Arena {
        return Ok(None);
    }
    let (Some(tag), Some(marks), Some(values)) = (
        named(table, header, "tag"),
        named(table, header, "marks"),
        named(table, header, "values"),
    ) else {
        return Ok(None);
    };
    if marks.repr != Repr::Sequence || values.repr != Repr::Sequence {
        return Ok(None);
    }
    let base = object.cast::<u8>();
    // SAFETY: The named fields are initialized in the live Arena object.
    let (marks, values) = unsafe {
        (
            window(table, base.add(marks.offset as usize))?,
            window(table, base.add(values.offset as usize))?,
        )
    };
    if marks.len != values.len || marks.repr != Repr::I64 || values.repr != Repr::Pointer {
        return Ok(None);
    }
    for index in 0..marks.len {
        // SAFETY: Both windows contain the requested initialized element.
        let (mark, option) = unsafe {
            (
                read::<i64>(marks.element(index)?),
                read::<*const Header>(values.element(index)?),
            )
        };
        // SAFETY: The domain's options are initialized objects.
        let (variant, layout) = unsafe { ((*option).tag, (*option).layout) };
        if (mark > 0) != (variant == 0) || variant > 1 {
            return Ok(None);
        }
        if variant == 0 && table.slots(layout, 0).len() != 1 {
            return Ok(None);
        }
    }
    Ok(Some(Arena {
        tag,
        // SAFETY: The tag field is initialized in the live Arena object.
        tag_address: unsafe { base.add(tag.offset as usize) },
        marks,
        values,
    }))
}

unsafe fn graph(
    table: Table<'_>,
    object: *const Header,
) -> Result<Option<(Arena, Arena, Window)>, Refused> {
    // SAFETY: The caller passes a live graph.
    let header = unsafe { &*object };
    let (Some(nodes), Some(links), Some(ends)) = (
        named(table, header, "nodes"),
        named(table, header, "links"),
        named(table, header, "ends"),
    ) else {
        return Ok(None);
    };
    if nodes.repr != Repr::Pointer || links.repr != Repr::Pointer || ends.repr != Repr::Sequence {
        return Ok(None);
    }
    let base = object.cast::<u8>();
    // SAFETY: The named Graph fields are initialized and hold live domains and a window.
    let (nodes, links, ends) = unsafe {
        (
            arena(
                table,
                read::<*const Header>(base.add(nodes.offset as usize)),
            )?,
            arena(
                table,
                read::<*const Header>(base.add(links.offset as usize)),
            )?,
            window(table, base.add(ends.offset as usize))?,
        )
    };
    let (Some(nodes), Some(links)) = (nodes, links) else {
        return Ok(None);
    };
    if ends.repr != Repr::I64 || links.marks.len.checked_mul(2) != Some(ends.len) {
        return Ok(None);
    }
    Ok(Some((nodes, links, ends)))
}
