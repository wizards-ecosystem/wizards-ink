use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

fn control(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn usage(control: &CompilerControl, work: u64, storage: u64) {
    assert_eq!(
        control.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn overload_capacity_grows_with_the_owned_sequence() {
    for (count, work, storage) in [(0, 3, 64), (1, 5, 160), (5, 17, 448)] {
        for (limit_work, limit_storage, success) in [
            (work, storage, true),
            (work + 1, storage + 1, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let control = control(limit_work, limit_storage);
            let meter = Controlled(&control);
            let build = || {
                let mut result = FunctionSet::new_for(&meter)?;
                for id in 0..count {
                    result.push_for(&meter, || FnId(id))?;
                }
                Ok::<_, CompilerError>(result)
            };
            if success {
                let result = build().unwrap();
                assert_eq!(
                    result.iter().copied().collect::<Vec<_>>(),
                    (0..count).map(FnId).collect::<Vec<_>>()
                );
                assert_eq!(
                    result.capacity,
                    match count {
                        0 => 0,
                        1 => 4,
                        _ => 8,
                    }
                );
                usage(&control, work, storage);
            } else {
                assert!(matches!(build(), Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
}

#[test]
fn copying_pays_for_source_visits_and_fresh_owned_capacity() {
    let source: FunctionSet = (0..5).map(FnId).collect();
    for (work, storage, success) in [(22, 448, true), (21, 448, false), (22, 447, false)] {
        let control = control(work, storage);
        let result = source.copy_in(&control);
        if success {
            let result = result.unwrap();
            assert_eq!(result, source);
            assert_eq!(result.capacity, 8);
            assert_eq!(format!("{result:?}"), format!("{:?}", source.ids));
            usage(&control, 22, 448);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn cancellation_preserves_values_and_does_not_refund_prepared_growth() {
    let control = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&control);
    let mut source = FunctionSet::new_for(&meter).unwrap();
    for id in 0..8 {
        source.push_for(&meter, || FnId(id)).unwrap();
    }
    usage(&control, 23, 640);
    let result = source.push_for(&meter, || {
        control.cancel_handle().cancel();
        FnId(8)
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(source.len(), 8);
    assert_eq!(source.capacity, 16);
    usage(&control, 33, 768);

    let copy_control = CompilerControl::new(CompilerProfile::default());
    let copied = source.copy_in(&copy_control).unwrap();
    assert_eq!(copied, source);
    assert_eq!(copied.capacity, 8);
    usage(&copy_control, 31, 640);

    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        FunctionSet::new_for(&Controlled(&cancelled)),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}
