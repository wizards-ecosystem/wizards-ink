use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile};

#[test]
fn vacant_map_entries_admit_before_values_and_preserve_duplicate_and_abnormal_targets() {
    let source = HashMap::from([(ExprId(4), 7u32)]);
    let setup = CompilerControl::new(CompilerProfile::default());
    let bindings = Bindings::new(&setup).unwrap();
    let exercise = |budget: &dyn Budget| {
        budget.nodes(1)?;
        let mut target = retire::admit(budget, 1, HashMap::new)?;
        let storage = MapStorage::default();
        let rebinding = Rebinding {
            budget,
            bindings: &bindings,
            module: 0,
            observer: None,
        };
        rebinding.map(
            &source,
            &mut target,
            &storage,
            |key| rebinding.scalar(key),
            |value| rebinding.scalar(*value),
        )?;
        assert_eq!(target, source);
        retire::finish(budget, target, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = exercise(&budget);
        if success {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    budget.nodes(1).unwrap();
    let mut target = retire::admit(&budget, 1, HashMap::new).unwrap();
    let storage = MapStorage::default();
    let rebinding = Rebinding {
        budget: &budget,
        bindings: &bindings,
        module: 0,
        observer: None,
    };
    rebinding
        .map(
            &source,
            &mut target,
            &storage,
            |key| rebinding.scalar(key),
            |value| rebinding.scalar(*value),
        )
        .unwrap();
    let values = std::cell::Cell::new(0);
    let result = rebinding.map(
        &source,
        &mut target,
        &storage,
        |key| rebinding.scalar(key),
        |_| {
            values.set(values.get() + 1);
            Ok(0)
        },
    );
    assert_eq!(result, Err(CompilerError::Invalidated));
    assert_eq!(values.get(), 0);
    assert_eq!(target, source);
    retire::finish(&setup, target, Ok(())).unwrap();
    for kind in 0..3 {
        let budget = CompilerControl::new(CompilerProfile::default());
        budget.nodes(1).unwrap();
        let mut target = retire::admit(&budget, 1, HashMap::new).unwrap();
        let storage = MapStorage::default();
        let rebinding = Rebinding {
            budget: &budget,
            bindings: &bindings,
            module: 0,
            observer: None,
        };
        let entered = std::cell::Cell::new(false);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rebinding.map(
                &source,
                &mut target,
                &storage,
                |key| rebinding.scalar(key),
                |_| {
                    entered.set(true);
                    match kind {
                        0 => Err(budget.stop_error(CompilerError::Invalidated)),
                        1 => {
                            budget.cancel_handle().cancel();
                            budget.poll().map(|()| 0)
                        }
                        2 => panic!("map value callback"),
                        _ => unreachable!(),
                    }
                },
            )
        }));
        assert!(entered.get());
        match (kind, result) {
            (0, Ok(Err(CompilerError::Invalidated)))
            | (1, Ok(Err(CompilerError::Cancelled)))
            | (2, Err(_)) => {}
            _ => panic!("unexpected value callback outcome"),
        }
        assert!(target.is_empty());
        assert_eq!(source, HashMap::from([(ExprId(4), 7)]));
        retire::finish(&setup, target, Ok(())).unwrap();
    }
    retire::finish(&setup, bindings, Ok(())).unwrap();
}
