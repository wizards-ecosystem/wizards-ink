use std::cell::Cell;
use std::cmp::Ordering;
use std::fmt;
use std::rc::Rc;

/// A persistent sequence: an AVL tree annotated with sizes, joined and split by position (Blelloch,
/// Ferizovic and Sun, "Just Join for Parallel Ordered Sets", 2016). A copy shares the whole tree; an
/// update copies the one path it changes, so both are O(1) and O(log n) whatever the sharing. Each node
/// caches whether its subtree holds an item `Holds` answers for, found when first asked and forgotten
/// along the path an update writes, so a walk for such items skips what holds none.
pub struct Seq<T>(Option<Rc<Node<T>>>);

/// What a walk of a sequence looks for in its items.
pub trait Holds {
    fn holds(&self) -> bool;
}

#[derive(Clone, Debug)]
struct Node<T> {
    left: Seq<T>,
    item: T,
    right: Seq<T>,
    len: usize,
    height: u8,
    holds: Cell<Option<bool>>,
}

impl<T> Clone for Seq<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Default for Seq<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: fmt::Debug> fmt::Debug for Seq<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl<T> Seq<T> {
    pub fn new() -> Self {
        Self(None)
    }

    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |node| node.len)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn height(&self) -> u8 {
        self.0.as_ref().map_or(0, |node| node.height)
    }

    pub fn get(&self, mut at: usize) -> Option<&T> {
        let mut node = self.0.as_deref()?;
        loop {
            let size = node.left.len();
            node = match at.cmp(&size) {
                Ordering::Less => node.left.0.as_deref()?,
                Ordering::Equal => return Some(&node.item),
                Ordering::Greater => {
                    at -= size + 1;
                    node.right.0.as_deref()?
                }
            };
        }
    }

    pub fn first(&self) -> Option<&T> {
        self.get(0)
    }

    pub fn last(&self) -> Option<&T> {
        self.len().checked_sub(1).and_then(|at| self.get(at))
    }

    /// How many leading items `below` holds for, which must hold for a prefix and no item after it.
    pub fn rank(&self, below: impl Fn(&T) -> bool) -> usize {
        let mut rank = 0;
        let mut node = self.0.as_deref();
        while let Some(at) = node {
            if below(&at.item) {
                rank += at.left.len() + 1;
                node = at.right.0.as_deref();
            } else {
                node = at.left.0.as_deref();
            }
        }
        rank
    }

    pub fn iter(&self) -> Iter<'_, T> {
        let mut iter = Iter {
            stack: Vec::new(),
            left: self.len(),
        };
        iter.descend(self);
        iter
    }
}

impl<T: Clone> Seq<T> {
    fn node(left: Self, item: T, right: Self) -> Self {
        let len = left.len() + right.len() + 1;
        let height = left.height().max(right.height()) + 1;
        Self(Some(Rc::new(Node {
            left,
            item,
            right,
            len,
            height,
            holds: Cell::new(None),
        })))
    }

    fn expose(self) -> Option<(Self, T, Self)> {
        let node = Rc::unwrap_or_clone(self.0?);
        Some((node.left, node.item, node.right))
    }

    fn rotate_left(self) -> Self {
        let Some((low, first, right)) = self.expose() else {
            return Self::new();
        };
        match right.expose() {
            Some((middle, second, high)) => {
                Self::node(Self::node(low, first, middle), second, high)
            }
            None => Self::node(low, first, Self::new()),
        }
    }

    fn rotate_right(self) -> Self {
        let Some((left, second, high)) = self.expose() else {
            return Self::new();
        };
        match left.expose() {
            Some((low, first, middle)) => Self::node(low, first, Self::node(middle, second, high)),
            None => Self::node(Self::new(), second, high),
        }
    }

    /// Every item of `left`, then `item`, then every item of `right`, balanced.
    fn join(left: Self, item: T, right: Self) -> Self {
        let (hl, hr) = (left.height(), right.height());
        if hl > hr + 1 {
            Self::join_right(left, item, right)
        } else if hr > hl + 1 {
            Self::join_left(left, item, right)
        } else {
            Self::node(left, item, right)
        }
    }

    fn join_right(left: Self, item: T, right: Self) -> Self {
        let Some((l, k, c)) = left.expose() else {
            return Self::node(Self::new(), item, right);
        };
        if c.height() <= right.height() + 1 {
            let t = Self::node(c, item, right);
            if t.height() <= l.height() + 1 {
                Self::node(l, k, t)
            } else {
                Self::node(l, k, t.rotate_right()).rotate_left()
            }
        } else {
            let t = Self::join_right(c, item, right);
            let balanced = t.height() <= l.height() + 1;
            let joined = Self::node(l, k, t);
            if balanced {
                joined
            } else {
                joined.rotate_left()
            }
        }
    }

    fn join_left(left: Self, item: T, right: Self) -> Self {
        let Some((c, k, r)) = right.expose() else {
            return Self::node(left, item, Self::new());
        };
        if c.height() <= left.height() + 1 {
            let t = Self::node(left, item, c);
            if t.height() <= r.height() + 1 {
                Self::node(t, k, r)
            } else {
                Self::node(t.rotate_left(), k, r).rotate_right()
            }
        } else {
            let t = Self::join_left(left, item, c);
            let balanced = t.height() <= r.height() + 1;
            let joined = Self::node(t, k, r);
            if balanced {
                joined
            } else {
                joined.rotate_right()
            }
        }
    }

    /// The first `at` items and the rest.
    pub fn split_at(self, at: usize) -> (Self, Self) {
        let Some((left, item, right)) = self.expose() else {
            return (Self::new(), Self::new());
        };
        let size = left.len();
        if at <= size {
            let (a, b) = left.split_at(at);
            (a, Self::join(b, item, right))
        } else {
            let (a, b) = right.split_at(at - size - 1);
            (Self::join(left, item, a), b)
        }
    }

    fn split_last(self) -> Option<(Self, T)> {
        let (left, item, right) = self.expose()?;
        Some(match right.split_last() {
            None => (left, item),
            Some((rest, last)) => (Self::join(left, item, rest), last),
        })
    }

    #[must_use]
    pub fn append(self, other: Self) -> Self {
        match self.split_last() {
            None => other,
            Some((rest, last)) => Self::join(rest, last, other),
        }
    }

    pub fn get_mut(&mut self, at: usize) -> Option<&mut T> {
        if at >= self.len() {
            return None;
        }
        let node = Rc::make_mut(self.0.as_mut()?);
        node.holds.set(None);
        let size = node.left.len();
        match at.cmp(&size) {
            Ordering::Less => node.left.get_mut(at),
            Ordering::Equal => Some(&mut node.item),
            Ordering::Greater => node.right.get_mut(at - size - 1),
        }
    }

    pub fn push(&mut self, item: T) {
        *self = Self::join(std::mem::take(self), item, Self::new());
    }

    pub fn pop(&mut self) -> Option<T> {
        let (rest, last) = std::mem::take(self).split_last()?;
        *self = rest;
        Some(last)
    }

    pub fn insert(&mut self, at: usize, item: T) {
        let (left, right) = std::mem::take(self).split_at(at);
        *self = Self::join(left, item, right);
    }

    pub fn remove(&mut self, at: usize) -> Option<T> {
        if at >= self.len() {
            return None;
        }
        let (left, rest) = std::mem::take(self).split_at(at);
        let (removed, right) = rest.split_at(1);
        *self = left.append(right);
        removed.expose().map(|(_, item, _)| item)
    }

    pub fn swap(&mut self, first: usize, second: usize) {
        if first == second {
            return;
        }
        let (Some(a), Some(b)) = (self.get(first).cloned(), self.get(second).cloned()) else {
            return;
        };
        if let Some(slot) = self.get_mut(first) {
            *slot = b;
        }
        if let Some(slot) = self.get_mut(second) {
            *slot = a;
        }
    }

    /// The items from `from` up to `to`, which must not pass the end.
    #[must_use]
    pub fn slice(&self, from: usize, to: usize) -> Self {
        let (head, _) = self.clone().split_at(to);
        head.split_at(from).1
    }

    /// The items from `from` up to `to` replaced by `with`, and what they were.
    #[must_use]
    pub fn splice(&mut self, from: usize, to: usize, with: Self) -> Self {
        let (head, tail) = std::mem::take(self).split_at(to);
        let (head, removed) = head.split_at(from);
        *self = head.append(with).append(tail);
        removed
    }

    pub fn to_vec(&self) -> Vec<T> {
        self.iter().cloned().collect()
    }

    fn built(items: &mut std::vec::IntoIter<T>, count: usize) -> Self {
        if count == 0 {
            return Self::new();
        }
        let left = Self::built(items, count / 2);
        let Some(item) = items.next() else {
            return left;
        };
        let right = Self::built(items, count - count / 2 - 1);
        Self::node(left, item, right)
    }
}

impl<T: Holds> Seq<T> {
    /// Whether an item holds what `Holds` looks for.
    pub fn holds(&self) -> bool {
        self.0.as_deref().is_some_and(|node| {
            if let Some(holds) = node.holds.get() {
                return holds;
            }
            let holds = node.left.holds() || node.item.holds() || node.right.holds();
            node.holds.set(Some(holds));
            holds
        })
    }

    /// The items that hold what `Holds` looks for, in order.
    pub fn held(&self) -> Vec<&T> {
        let mut found = Vec::new();
        self.gather(&mut found);
        found
    }

    fn gather<'seq>(&'seq self, found: &mut Vec<&'seq T>) {
        if let Some(node) = self.0.as_deref().filter(|_| self.holds()) {
            node.left.gather(found);
            if node.item.holds() {
                found.push(&node.item);
            }
            node.right.gather(found);
        }
    }
}

impl<T: Clone> From<Vec<T>> for Seq<T> {
    fn from(items: Vec<T>) -> Self {
        let count = items.len();
        Self::built(&mut items.into_iter(), count)
    }
}

impl<T: Clone> FromIterator<T> for Seq<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self::from(items.into_iter().collect::<Vec<T>>())
    }
}

/// In order, with the right spines still to visit on a stack.
#[derive(Debug)]
pub struct Iter<'seq, T> {
    stack: Vec<&'seq Node<T>>,
    left: usize,
}

impl<'seq, T> Iter<'seq, T> {
    fn descend(&mut self, mut seq: &'seq Seq<T>) {
        while let Some(node) = seq.0.as_deref() {
            self.stack.push(node);
            seq = &node.left;
        }
    }
}

impl<'seq, T> Iterator for Iter<'seq, T> {
    type Item = &'seq T;

    fn next(&mut self) -> Option<&'seq T> {
        let node = self.stack.pop()?;
        self.descend(&node.right);
        self.left -= 1;
        Some(&node.item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}

impl<'seq, T> IntoIterator for &'seq Seq<T> {
    type Item = &'seq T;
    type IntoIter = Iter<'seq, T>;

    fn into_iter(self) -> Iter<'seq, T> {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::Seq;

    fn balanced<T>(seq: &Seq<T>) -> bool {
        seq.0.as_deref().is_none_or(|node| {
            node.left.height().abs_diff(node.right.height()) <= 1
                && node.len == node.left.len() + node.right.len() + 1
                && balanced(&node.left)
                && balanced(&node.right)
        })
    }

    #[test]
    fn every_edit_matches_a_vector_and_keeps_the_copy_it_shares_with() {
        let mut seq = Seq::new();
        let mut model: Vec<u64> = Vec::new();
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for step in 0..20_000u64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let at = if model.is_empty() {
                0
            } else {
                (state >> 8) as usize % model.len()
            };
            let before = seq.clone();
            let kept = model.clone();
            match state % 8 {
                0 | 1 => {
                    seq.push(step);
                    model.push(step);
                }
                2 => assert_eq!(seq.pop(), model.pop()),
                3 => {
                    seq.insert(at, step);
                    model.insert(at, step);
                }
                4 if !model.is_empty() => assert_eq!(seq.remove(at), Some(model.remove(at))),
                5 if !model.is_empty() => {
                    *seq.get_mut(at).unwrap() = step;
                    model[at] = step;
                }
                6 => {
                    let to = at + (state >> 40) as usize % (model.len() - at + 1);
                    let with: Vec<u64> = (0..state % 3).collect();
                    let removed = seq.splice(at, to, Seq::from(with.clone()));
                    let expected: Vec<u64> = model.splice(at..to, with).collect();
                    assert_eq!(removed.to_vec(), expected);
                }
                _ => {
                    let to = at + (state >> 40) as usize % (model.len() - at + 1);
                    assert_eq!(seq.slice(at, to).to_vec(), model[at..to]);
                }
            }
            assert_eq!(before.to_vec(), kept);
            assert!(balanced(&seq));
            assert_eq!(seq.len(), model.len());
        }
        assert_eq!(seq.to_vec(), model);
        model.sort_unstable();
        let sorted = Seq::from(model.clone());
        let middle = model[model.len() / 2];
        assert_eq!(
            sorted.rank(|item| *item < middle),
            model.partition_point(|item| *item < middle)
        );
    }
}
