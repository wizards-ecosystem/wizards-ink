use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use super::restore_slots::RestoreCredit;

pub(super) trait Restore<T> {
    fn restore(self: Box<Self>, value: &mut T);
}

pub(super) struct Field<F, U> {
    pub(super) at: F,
    pub(super) old: U,
}

impl<T, F: Fn(&mut T) -> &mut U, U> Restore<T> for Field<F, U> {
    fn restore(self: Box<Self>, value: &mut T) {
        *(self.at)(value) = self.old;
    }
}

pub(super) struct Truncate<F> {
    pub(super) at: F,
    pub(super) length: usize,
}

impl<T, F: Fn(&mut T) -> &mut Vec<U>, U> Restore<T> for Truncate<F> {
    fn restore(self: Box<Self>, value: &mut T) {
        (self.at)(value).truncate(self.length);
    }
}

pub(super) struct Popped<F, U> {
    pub(super) at: F,
    pub(super) old: U,
}

impl<T, F: Fn(&mut T) -> &mut Vec<U>, U> Restore<T> for Popped<F, U> {
    fn restore(self: Box<Self>, value: &mut T) {
        (self.at)(value).push(self.old);
    }
}

pub(super) struct MapEntry<F, K, V> {
    pub(super) at: F,
    pub(super) key: K,
    pub(super) old: Option<V>,
    pub(super) credit: Option<RestoreCredit>,
}

impl<T, F: Fn(&mut T) -> &mut HashMap<K, V>, K: Eq + Hash, V> Restore<T> for MapEntry<F, K, V> {
    fn restore(self: Box<Self>, value: &mut T) {
        let map = (self.at)(value);
        if let Some(old) = self.old {
            map.insert(self.key, old);
        } else {
            map.remove(&self.key);
        }
        drop(self.credit);
    }
}

pub(super) struct Included<F, K> {
    pub(super) at: F,
    pub(super) key: K,
}

impl<T, F: Fn(&mut T) -> &mut HashSet<K>, K: Eq + Hash> Restore<T> for Included<F, K> {
    fn restore(self: Box<Self>, value: &mut T) {
        (self.at)(value).remove(&self.key);
    }
}
