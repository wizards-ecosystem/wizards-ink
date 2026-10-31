use std::collections::HashMap;
use std::hash::Hash;

use crate::compiler_control::{CompilerError, materialize};

use super::PhaseMeter;

impl PhaseMeter<'_> {
    pub(crate) fn reserve_map<K: Eq + Hash, V>(
        &self,
        values: &mut HashMap<K, V>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        materialize::reserve_map(self, values, logical_capacity, required)
    }

    pub(crate) fn reserve_vec<T>(
        &self,
        values: &mut Vec<T>,
        logical_capacity: &mut u64,
        required: usize,
    ) -> Result<(), CompilerError> {
        materialize::reserve_vec(self, values, logical_capacity, required)
    }

    pub(crate) fn append_text(
        &self,
        output: &mut String,
        logical_capacity: &mut u64,
        text: &str,
    ) -> Result<(), CompilerError> {
        materialize::append_text(self, output, logical_capacity, text)
    }
}

#[cfg(test)]
mod tests;
