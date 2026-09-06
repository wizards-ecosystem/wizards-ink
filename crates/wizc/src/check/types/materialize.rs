use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fmt;
use std::hash::Hash;

use crate::compiler_control::allocation::prepare_box;
use crate::compiler_control::materialize::{self, Budget};
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES, logical_capacity_growth};

pub(in crate::check) trait Materializer {
    type Error;

    fn work(&self, count: usize) -> Result<(), Self::Error>;
    fn nodes(&self, count: usize) -> Result<(), Self::Error>;
    fn slot(&self) -> Result<(), Self::Error>;
    fn poll(&self) -> Result<(), Self::Error>;
    fn index(&self, value: usize) -> Result<u32, Self::Error>;
    fn add(&self, left: usize, right: usize) -> Result<usize, Self::Error>;
    fn sort(&self, items: usize, key_bytes: usize) -> Result<(), Self::Error>;
    fn text_eq(&self, left: &str, right: &str) -> Result<bool, Self::Error>;
    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error>;
    fn grow_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error>;
    fn grow_set<T: Eq + Hash>(
        &self,
        values: &mut HashSet<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error>;
    fn append(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error>;
    fn format(&self, arguments: fmt::Arguments<'_>) -> Result<String, Self::Error>;

    fn frame<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        make: impl FnOnce() -> T,
    ) -> Result<(), Self::Error> {
        self.nodes(1)?;
        self.grow(values, capacity, 1)?;
        values.push(make());
        Ok(())
    }

    fn push<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        value: T,
    ) -> Result<(), Self::Error> {
        self.grow(values, capacity, 1)?;
        values.push(value);
        Ok(())
    }

    fn split<T>(&self, values: &mut Vec<T>, start: usize) -> Result<Vec<T>, Self::Error> {
        let count = values.len() - start;
        let mut output = Vec::new();
        self.grow(&mut output, &mut 0, count)?;
        self.work(count)?;
        output.extend(values.drain(start..));
        Ok(output)
    }

    fn boxed<T>(&self, value: T) -> Result<Box<T>, Self::Error>;
}

pub(in crate::check) struct Controlled<'a>(pub(in crate::check) &'a dyn Budget);

impl Controlled<'_> {
    fn count(&self, count: usize) -> Result<u64, CompilerError> {
        u64::try_from(count).map_err(|_| self.0.overflow_error())
    }
}

impl Materializer for Controlled<'_> {
    type Error = CompilerError;

    fn work(&self, count: usize) -> Result<(), Self::Error> {
        self.0.work(self.count(count)?)
    }

    fn nodes(&self, count: usize) -> Result<(), Self::Error> {
        self.0.nodes(self.count(count)?)
    }

    fn slot(&self) -> Result<(), Self::Error> {
        self.0.storage(LOGICAL_SLOT_BYTES)
    }

    fn poll(&self) -> Result<(), Self::Error> {
        self.0.poll()
    }

    fn index(&self, value: usize) -> Result<u32, Self::Error> {
        u32::try_from(value).map_err(|_| self.0.overflow_error())
    }

    fn add(&self, left: usize, right: usize) -> Result<usize, Self::Error> {
        left.checked_add(right)
            .ok_or_else(|| self.0.overflow_error())
    }

    fn sort(&self, items: usize, key_bytes: usize) -> Result<(), Self::Error> {
        self.0.sort(self.count(items)?, self.count(key_bytes)?)
    }

    fn text_eq(&self, left: &str, right: &str) -> Result<bool, Self::Error> {
        materialize::text_eq(self.0, left, right)
    }

    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let required = values
            .len()
            .checked_add(additional)
            .ok_or_else(|| self.0.overflow_error())?;
        materialize::reserve_vec(self.0, values, capacity, required)
    }

    fn grow_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let required = self.add(values.len(), additional)?;
        materialize::reserve_map(self.0, values, capacity, required)
    }

    fn grow_set<T: Eq + Hash>(
        &self,
        values: &mut HashSet<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let required = self.add(values.len(), additional)?;
        materialize::reserve_set(self.0, values, capacity, required)
    }

    fn append(
        &self,
        output: &mut String,
        capacity: &mut u64,
        text: &str,
    ) -> Result<(), Self::Error> {
        materialize::append_text(self.0, output, capacity, text)
    }

    fn format(&self, arguments: fmt::Arguments<'_>) -> Result<String, Self::Error> {
        materialize::format_text(self.0, arguments)
    }

    fn boxed<T>(&self, value: T) -> Result<Box<T>, Self::Error> {
        self.slot()?;
        Ok(prepare_box(self.0)?.write(value))
    }
}

pub(in crate::check) struct Ordinary;

impl Materializer for Ordinary {
    type Error = Infallible;

    fn work(&self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn nodes(&self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn slot(&self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn poll(&self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn index(&self, value: usize) -> Result<u32, Self::Error> {
        Ok(u32::try_from(value).expect("a representable type variable"))
    }

    fn add(&self, left: usize, right: usize) -> Result<usize, Self::Error> {
        Ok(left
            .checked_add(right)
            .expect("a representable logical count"))
    }

    fn sort(&self, _: usize, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn text_eq(&self, left: &str, right: &str) -> Result<bool, Self::Error> {
        Ok(left == right)
    }

    fn grow<T>(
        &self,
        values: &mut Vec<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let (next, additional) = ordinary_growth(values.len(), *capacity, additional);
        values.reserve(additional);
        *capacity = next;
        Ok(())
    }

    fn grow_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let (next, additional) = ordinary_growth(values.len(), *capacity, additional);
        values.reserve(additional);
        *capacity = next;
        Ok(())
    }

    fn grow_set<T: Eq + Hash>(
        &self,
        values: &mut HashSet<T>,
        capacity: &mut u64,
        additional: usize,
    ) -> Result<(), Self::Error> {
        let (next, additional) = ordinary_growth(values.len(), *capacity, additional);
        values.reserve(additional);
        *capacity = next;
        Ok(())
    }

    fn append(&self, output: &mut String, _: &mut u64, text: &str) -> Result<(), Self::Error> {
        output.push_str(text);
        Ok(())
    }

    fn format(&self, arguments: fmt::Arguments<'_>) -> Result<String, Self::Error> {
        Ok(fmt::format(arguments))
    }

    fn boxed<T>(&self, value: T) -> Result<Box<T>, Self::Error> {
        Ok(Box::new(value))
    }
}

fn ordinary_growth(length: usize, capacity: u64, additional: usize) -> (u64, usize) {
    let required = length
        .checked_add(additional)
        .expect("a representable logical count");
    let required = u64::try_from(required).expect("a representable logical capacity");
    let next =
        logical_capacity_growth(capacity, required).expect("a representable logical capacity");
    let additional = usize::try_from(next)
        .expect("a representable collection capacity")
        .checked_sub(length)
        .expect("a coherent logical capacity");
    (next, additional)
}

pub(in crate::check) fn ordinary<T>(result: Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => match error {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

    #[test]
    fn set_growth_shares_logical_capacity_and_preserves_members_on_refusal() {
        for (work, storage, succeeds) in [(4, 64, true), (3, 64, false), (4, 63, false)] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let meter = Controlled(&budget);
            let (mut left, mut right) = (HashSet::new(), HashSet::new());
            let (mut left_capacity, mut right_capacity) = (0, 0);
            for value in 0..4 {
                ordinary(Ordinary.grow_set(&mut left, &mut left_capacity, 1));
                meter.grow_set(&mut right, &mut right_capacity, 1).unwrap();
                left.insert(value);
                right.insert(value);
            }
            ordinary(Ordinary.grow_set(&mut left, &mut left_capacity, 1));
            left.insert(4);
            let result = meter.grow_set(&mut right, &mut right_capacity, 1);
            if succeeds {
                result.unwrap();
                right.insert(4);
                assert_eq!(left, right);
                assert_eq!((left_capacity, right_capacity), (8, 8));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work: 4,
                        storage: 64,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                assert_eq!(right.len(), 4);
                assert_eq!(right_capacity, 4);
                assert!(!right.contains(&4));
            }
        }
    }

    #[test]
    fn ordinary_and_controlled_carriers_share_growth_and_checked_addition() {
        let budget = CompilerControl::new(
            CompilerLimits {
                work: 8,
                storage: 128,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let controlled = Controlled(&budget);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        let (mut left_capacity, mut right_capacity) = (0, 0);
        let (mut left_map, mut right_map) = (HashMap::new(), HashMap::new());
        let (mut left_map_capacity, mut right_map_capacity) = (0, 0);
        for value in 0..5 {
            ordinary(Ordinary.grow(&mut left, &mut left_capacity, 1));
            controlled.grow(&mut right, &mut right_capacity, 1).unwrap();
            left.push(value);
            right.push(value);
            ordinary(Ordinary.grow_map(&mut left_map, &mut left_map_capacity, 1));
            controlled
                .grow_map(&mut right_map, &mut right_map_capacity, 1)
                .unwrap();
            left_map.insert(value, value);
            right_map.insert(value, value);
        }
        assert_eq!(
            (
                left_capacity,
                right_capacity,
                left_map_capacity,
                right_map_capacity
            ),
            (8, 8, 8, 8)
        );
        assert_eq!(left, right);
        assert_eq!(left_map, right_map);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: 8,
                storage: 128,
                ..CompilerUsage::default()
            }
        );
        assert_eq!(controlled.add(2, 3).unwrap(), 5);
        assert!(matches!(
            controlled.add(usize::MAX, 1),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}
