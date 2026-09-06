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
mod tests {
    use super::*;
    use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits, CompilerUsage};
    use crate::db::phase::with_test_meter;

    fn budget(limits: CompilerLimits) -> CompilerError {
        CompilerError::BudgetExceeded {
            accounting_version: ACCOUNTING_VERSION,
            limits,
        }
    }

    #[test]
    fn map_reservations_follow_logical_growth_despite_physical_reuse() {
        for physical_capacity in [0, 64] {
            let mut values = HashMap::with_capacity(physical_capacity);
            let mut capacity = 0;
            let (result, usage) = with_test_meter(CompilerLimits::V1, "", |meter, _| {
                meter.reserve_map(&mut values, &mut capacity, 1)?;
                assert_eq!(capacity, 4);
                for index in 0..4 {
                    values.insert(index, index + 10);
                }
                meter.reserve_map(&mut values, &mut capacity, 5)?;
                assert_eq!(capacity, 8);
                meter.reserve_map(&mut values, &mut capacity, 20)?;
                assert_eq!(capacity, 20);
                meter.reserve_map(&mut values, &mut capacity, 20)
            });
            assert_eq!(result, Ok(()));
            assert_eq!(
                usage,
                CompilerUsage {
                    work: 8,
                    storage: 160,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(values.len(), 4);
            for index in 0..4 {
                assert_eq!(values.get(&index), Some(&(index + 10)));
            }
        }
    }

    #[test]
    fn map_reservations_refuse_before_changing_the_logical_capacity_or_entries() {
        for storage in [31, 32, 33] {
            let limits = CompilerLimits {
                storage,
                ..CompilerLimits::V1
            };
            let mut values: HashMap<u8, u8> = HashMap::new();
            let mut capacity = 0;
            let (result, usage) = with_test_meter(limits, "", |meter, _| {
                meter.reserve_map(&mut values, &mut capacity, 1)
            });
            assert_eq!(
                result,
                if storage < 32 {
                    Err(budget(limits))
                } else {
                    Ok(())
                }
            );
            assert_eq!(capacity, if storage < 32 { 0 } else { 4 });
            assert_eq!(
                usage,
                CompilerUsage {
                    storage: if storage < 32 { 0 } else { 32 },
                    ..CompilerUsage::default()
                }
            );
            assert!(values.is_empty());
        }
        for work in [3, 4, 5] {
            let limits = CompilerLimits {
                work,
                storage: 64,
                ..CompilerLimits::V1
            };
            let mut values = HashMap::new();
            let mut capacity = 0;
            let (result, usage) = with_test_meter(limits, "", |meter, _| {
                meter.reserve_map(&mut values, &mut capacity, 4)?;
                for index in 0..4 {
                    values.insert(index, index + 10);
                }
                meter.reserve_map(&mut values, &mut capacity, 5)
            });
            assert_eq!(
                result,
                if work < 4 {
                    Err(budget(limits))
                } else {
                    Ok(())
                }
            );
            assert_eq!(capacity, if work < 4 { 4 } else { 8 });
            assert_eq!(
                usage,
                CompilerUsage {
                    work: if work < 4 { 0 } else { 4 },
                    storage: if work < 4 { 32 } else { 64 },
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(values.len(), 4);
            for index in 0..4 {
                assert_eq!(values.get(&index), Some(&(index + 10)));
            }
        }
    }

    #[test]
    fn cancelled_map_reservation_preserves_the_empty_owner() {
        let mut values: HashMap<u8, u8> = HashMap::new();
        let mut capacity = 0;
        let (result, usage) = with_test_meter(CompilerLimits::V1, "", |meter, control| {
            assert!(control.cancel_handle().cancel());
            meter.reserve_map(&mut values, &mut capacity, 1)
        });
        assert_eq!(result, Err(CompilerError::Cancelled));
        assert_eq!(usage, CompilerUsage::default());
        assert_eq!(capacity, 0);
        assert!(values.is_empty());
    }
}
