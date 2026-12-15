use std::cmp::Ordering;
use std::ptr;

use super::Refused;
use super::abi::Store;
use super::layouts::Table;
use super::{order, stores};

#[repr(C)]
pub(super) struct Link {
    hash: u64,
    next: usize,
}

unsafe fn links(store: *const Store) -> *mut Link {
    // SAFETY: Link storage starts immediately after the live Store header.
    unsafe { store.add(1).cast_mut().cast::<Link>() }
}

unsafe fn heads(store: *const Store) -> *mut usize {
    // SAFETY: The allocation holds capacity Links followed by capacity bucket heads.
    unsafe { links(store).add((*store).capacity).cast::<usize>() }
}

fn bucket(hash: u64, count: usize) -> usize {
    debug_assert!(count.is_power_of_two());
    (hash as usize) & (count - 1)
}

/// # Safety
/// `store` owns an allocation containing its declared capacity of Links and heads. The
/// first `used` Links are initialized, and `buckets` is at most `capacity`.
pub(super) unsafe fn rebuild(store: *mut Store) {
    // SAFETY: The caller established the allocation and initialized Link prefix.
    unsafe {
        let count = (*store).buckets;
        let heads = heads(store);
        let links = links(store);
        for index in 0..count {
            heads.add(index).write(0);
        }
        for index in 0..(*store).used {
            let link = &mut *links.add(index);
            if link.hash != 0 {
                debug_assert_ne!(count, 0);
                let head = heads.add(bucket(link.hash, count));
                link.next = *head;
                *head = index + 1;
            }
        }
    }
}

/// # Safety
/// `store` is live and its first `used` Links are initialized.
pub(super) unsafe fn advance(store: *const Store, at: usize) -> usize {
    // SAFETY: The caller keeps the Store and initialized Link prefix live.
    unsafe {
        let mut index = at.max((*store).front).min((*store).used);
        let links = links(store);
        while index < (*store).used && (*links.add(index)).hash == 0 {
            index += 1;
        }
        index
    }
}

/// # Safety
/// `index` names a live Map or Set entry in an initialized Store index.
pub(super) unsafe fn stored_hash(store: *const Store, index: usize) -> u64 {
    // SAFETY: The caller supplies a live physical entry with an initialized Link.
    unsafe {
        debug_assert!(index < (*store).used);
        let hash = (*links(store).add(index)).hash;
        debug_assert_ne!(hash, 0);
        hash
    }
}

#[derive(Default)]
pub(super) struct Candidates(usize);

impl Candidates {
    pub(super) unsafe fn start(store: *const Store, hash: u64) -> Self {
        // SAFETY: The store's active bucket heads are initialized.
        unsafe {
            let count = (*store).buckets;
            Self(if count == 0 {
                0
            } else {
                *heads(store).add(bucket(hash, count))
            })
        }
    }

    pub(super) unsafe fn next(&mut self, store: *const Store, hash: u64) -> Option<usize> {
        // SAFETY: The store's chains remain unchanged throughout the walk.
        unsafe {
            while self.0 != 0 {
                let index = self.0 - 1;
                let link = &*links(store).add(index);
                self.0 = link.next;
                if link.hash == hash {
                    return Some(index);
                }
            }
            None
        }
    }
}

/// # Safety
/// `store` and `key` name live values of the verified map or set layout. The first
/// `used` Links and all live entries are initialized; bucket heads form valid chains.
/// `hash` is nonzero.
pub(super) unsafe fn lookup(
    table: Table<'_>,
    store: *const Store,
    key: *const u8,
    hash: u64,
) -> Result<Option<usize>, Refused> {
    // SAFETY: The caller supplies a live typed Store, key, and initialized index.
    unsafe {
        let layout = (*store).header.layout;
        let (_, stride, _) = table.payload(layout, 0);
        let key_slot = &table.slots(layout, 0)[0];
        let mut chain = Candidates::start(store, hash);
        while let Some(index) = chain.next(store, hash) {
            let entry = stores::entry(store, stride, index);
            let stored_key = entry.add(key_slot.offset as usize);
            if order::compare(table, key_slot.repr, stored_key, key)? == Ordering::Equal {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }
}

/// # Safety
/// `store` has `len <= used < capacity`; all active heads and Links are initialized.
/// `hash` is nonzero. The caller initializes the returned entry before observing the Store again.
pub(super) unsafe fn append(store: *mut Store, hash: u64) -> usize {
    // SAFETY: The caller owns the Store and has reserved an entry and Link.
    unsafe {
        debug_assert_ne!(hash, 0);
        debug_assert!((*store).len <= (*store).used && (*store).used < (*store).capacity);
        let needed = (*store).len + 1;
        if (*store).buckets < needed {
            (*store).buckets = needed.next_power_of_two();
            debug_assert!((*store).buckets <= (*store).capacity);
            rebuild(store);
        }
        let index = (*store).used;
        let head = heads(store).add(bucket(hash, (*store).buckets));
        links(store).add(index).write(Link { hash, next: *head });
        *head = index + 1;
        (*store).used += 1;
        (*store).len += 1;
        index
    }
}

/// # Safety
/// `index` identifies a live initialized entry. The caller has consumed the entry's
/// owned children; no outstanding pointer into Store storage may survive compaction.
pub(super) unsafe fn erase(store: *mut Store, stride: usize, index: usize) {
    // SAFETY: The caller owns a live Store and has consumed this entry's children.
    unsafe {
        debug_assert!(index < (*store).used);
        let links = links(store);
        let hash = (*links.add(index)).hash;
        debug_assert_ne!(hash, 0);
        let mut next = heads(store).add(bucket(hash, (*store).buckets));
        while *next != index + 1 {
            debug_assert_ne!(*next, 0);
            next = &raw mut (*links.add(*next - 1)).next;
        }
        *next = (*links.add(index)).next;
        (*links.add(index)).hash = 0;
        (*links.add(index)).next = 0;
        (*store).len -= 1;
        if index == (*store).front {
            (*store).front = advance(store, index + 1);
        }
        if (*store).used - (*store).len > (*store).len {
            let mut target = 0;
            for source in 0..(*store).used {
                let link = links.add(source);
                if (*link).hash != 0 {
                    if target != source {
                        links.add(target).write(ptr::read(link));
                        if stride != 0 {
                            ptr::copy(
                                stores::entry(store, stride, source),
                                stores::entry(store, stride, target).cast_mut(),
                                stride,
                            );
                        }
                    }
                    target += 1;
                }
            }
            debug_assert_eq!(target, (*store).len);
            (*store).used = target;
            (*store).front = 0;
            (*store).buckets = target.next_power_of_two().max(1);
            rebuild(store);
        }
    }
}
