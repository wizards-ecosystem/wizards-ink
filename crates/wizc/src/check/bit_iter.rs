use std::iter::FusedIterator;

#[derive(Debug)]
pub struct BitIter<T: 'static> {
    bits: u8,
    all: &'static [T],
}

impl<T> BitIter<T> {
    pub(super) const fn new(bits: u8, all: &'static [T]) -> Self {
        Self { bits, all }
    }
}

impl<T> Iterator for BitIter<T> {
    type Item = &'static T;

    fn next(&mut self) -> Option<Self::Item> {
        if self.bits == 0 {
            return None;
        }
        let index = self.bits.trailing_zeros() as usize;
        self.bits &= self.bits - 1;
        Some(&self.all[index])
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl<T> DoubleEndedIterator for BitIter<T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.bits == 0 {
            return None;
        }
        let index = 7 - self.bits.leading_zeros() as usize;
        self.bits &= !(1 << index);
        Some(&self.all[index])
    }
}

impl<T> ExactSizeIterator for BitIter<T> {
    fn len(&self) -> usize {
        self.bits.count_ones() as usize
    }
}

impl<T> FusedIterator for BitIter<T> {}
