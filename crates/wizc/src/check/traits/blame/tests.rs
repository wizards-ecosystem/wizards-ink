use super::*;

use crate::check::types::materialize::Controlled;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits};

#[test]
fn nominal_comparison_charges_the_index_only_after_equal_kinds() {
    let left = NominalKey {
        is_struct: true,
        index: 2,
    };
    for (is_struct, index, work, expected) in [
        (false, 9, 1, std::cmp::Ordering::Greater),
        (true, 3, 2, std::cmp::Ordering::Less),
        (true, 2, 2, std::cmp::Ordering::Equal),
    ] {
        let right = NominalKey { is_struct, index };
        for limit in [work, work - 1] {
            let control = CompilerControl::new(
                CompilerLimits {
                    work: limit,
                    storage: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = left.compare(&right, &Controlled(&control));
            if limit == work {
                assert_eq!(result.unwrap(), expected);
                assert_eq!(control.usage().work, work);
                assert_eq!(control.usage().storage, 0);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
}
