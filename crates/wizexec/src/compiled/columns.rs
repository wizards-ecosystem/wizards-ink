use std::mem::size_of;
use std::ptr::{self, NonNull};

use super::Refused;
use super::abi::{Buffer, Context, Header, LayoutId, Store};
use super::layouts::{Kind, Table};
use super::{object, start, stores, table};

/// # Safety
/// `store` borrows a live Map in the active run. `layout` is the exact List layout
/// of its key column (0) or value column (1), and both objects share the active table.
#[unsafe(export_name = crate::compiled_symbol!(wizzy_column))]
pub unsafe extern "C" fn wizzy_column(
    context: *mut Context,
    layout: LayoutId,
    store: *const Store,
    column: u32,
) -> *mut Buffer {
    // SAFETY: The caller keeps the typed Map live while this call copies its selected field.
    unsafe {
        let len = (*store).len;
        let width = start::inspect(context, None, |table| {
            let (kind, width, _) = table.payload(layout, 0);
            debug_assert_eq!(kind, Kind::Buffer);
            Ok(width)
        })
        .expect("layout inspection does not allocate");
        let Some(bytes) = len
            .checked_mul(width)
            .and_then(|payload| size_of::<Buffer>().checked_add(payload))
            .filter(|&bytes| isize::try_from(bytes).is_ok())
        else {
            return start::exhausted(context).cast();
        };
        let result = start::wizzy_alloc(context, layout, bytes as u64).cast::<Buffer>();
        if result.is_null() {
            return result;
        }
        (*result).len = len as u64;
        (*result).capacity = len as u64;
        start::inspect(context, None, |table| {
            let source_layout = (*store).header.layout;
            let (kind, stride, _) = table.payload(source_layout, 0);
            debug_assert_eq!(kind, Kind::Map);
            let slot = table.slots(source_layout, 0)[column as usize];
            let destination = result.add(1).cast::<u8>();
            let mut cursor = 0;
            let mut written = 0;
            while let Some(index) = stores::next(store, &mut cursor) {
                let source = stores::entry(store, stride, index).add(slot.offset as usize);
                if width != 0 {
                    ptr::copy_nonoverlapping(source, destination.add(written * width), width);
                }
                written += 1;
            }
            debug_assert_eq!(written, len);
            object::retain_children(table, NonNull::new_unchecked(result.cast::<Header>()));
            Ok(())
        })
        .expect("column copying does not allocate");
        result
    }
}

/// # Safety
/// `left` and `right` borrow live Sets of the same verified layout. `operation`
/// is union (0), intersection (1), or difference (2).
#[unsafe(export_name = crate::compiled_symbol!(wizzy_set_combine))]
pub unsafe extern "C" fn wizzy_set_combine(
    context: *mut Context,
    left: *const Store,
    right: *const Store,
    operation: u32,
) -> *mut Store {
    // SAFETY: The sources remain live and unchanged throughout both scans.
    unsafe {
        assert!(operation < 3);
        debug_assert_eq!((*left).header.layout, (*right).header.layout);
        let needed = start::inspect(context, None, |table| {
            selected(table, left, right, operation, |_, _, _| {})
        });
        let Some(needed) = needed else {
            return ptr::null_mut();
        };
        let fresh = stores::wizzy_store_new(context, (*left).header.layout, needed);
        if fresh.is_null() {
            return fresh;
        }
        let filled = start::inspect(context, None, |table| {
            let (_, stride, _) = table.payload((*left).header.layout, 0);
            let count = selected(table, left, right, operation, |source, index, hash| {
                let position = table::append(fresh, hash);
                if stride != 0 {
                    ptr::copy_nonoverlapping(
                        stores::entry(source, stride, index),
                        stores::entry(fresh, stride, position).cast_mut(),
                        stride,
                    );
                }
            })?;
            debug_assert_eq!(count, needed);
            object::retain_children(table, NonNull::new_unchecked(fresh.cast::<Header>()));
            Ok(())
        });
        if filled.is_none() {
            (*fresh).len = 0;
            (*fresh).used = 0;
            (*fresh).front = 0;
            (*fresh).header.count.set(0);
            start::wizzy_free(context, fresh.cast());
            return ptr::null_mut();
        }
        fresh
    }
}

/// # Safety
/// Both sources are live initialized Sets of one layout. `visit` must not alter them.
unsafe fn selected(
    table: Table<'_>,
    left: *const Store,
    right: *const Store,
    operation: u32,
    mut visit: impl FnMut(*const Store, usize, u64),
) -> Result<usize, Refused> {
    // SAFETY: Each cursor walks live entries in a Store whose index remains unchanged.
    unsafe {
        let layout = (*left).header.layout;
        let (kind, stride, _) = table.payload(layout, 0);
        debug_assert_eq!(kind, Kind::Set);
        let key_offset = table.slots(layout, 0)[0].offset as usize;
        let mut count = 0usize;
        let mut cursor = 0;
        while let Some(index) = stores::next(left, &mut cursor) {
            let hash = table::stored_hash(left, index);
            let key = stores::entry(left, stride, index).add(key_offset);
            let include = operation == 0
                || (table::lookup(table, right, key, hash)?.is_some() == (operation == 1));
            if include {
                count = count.checked_add(1).ok_or(Refused::Exhausted)?;
                visit(left, index, hash);
            }
        }
        if operation == 0 {
            let mut cursor = 0;
            while let Some(index) = stores::next(right, &mut cursor) {
                let hash = table::stored_hash(right, index);
                let key = stores::entry(right, stride, index).add(key_offset);
                if table::lookup(table, left, key, hash)?.is_none() {
                    count = count.checked_add(1).ok_or(Refused::Exhausted)?;
                    visit(right, index, hash);
                }
            }
        }
        Ok(count)
    }
}
