use super::*;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

fn control(work: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage: 96,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn duplicate_scope(outer: bool) -> Bindings {
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut bindings = Bindings::default();
    if outer {
        bindings.push_scope(&setup).unwrap();
        bindings
            .bind(&setup, "x".into(), vec![Span::new(1, 2)])
            .unwrap();
    }
    bindings.push_scope(&setup).unwrap();
    bindings
        .bind(&setup, "x".into(), vec![Span::new(2, 3)])
        .unwrap();
    bindings
        .bind(&setup, "x".into(), vec![Span::new(3, 4)])
        .unwrap();
    bindings
}

#[test]
fn duplicate_shadows_retire_only_the_inner_declarations() {
    let mut bindings = duplicate_scope(true);
    let entries = &bindings.active["x"];
    let values = entries.values.as_ptr();
    let entry_capacity = entries.capacity;
    let active_capacity = bindings.active_capacity;
    let scope_capacity = bindings.scope_capacity;
    let meter = control(44);
    bindings.pop_scope(&meter).unwrap();
    assert_eq!(
        meter.usage(),
        CompilerUsage {
            work: 44,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(bindings.scopes.len(), 1);
    assert_eq!(bindings.active.len(), 1);
    assert_eq!(bindings.active["x"].values, [vec![Span::new(1, 2)]]);
    assert_eq!(bindings.active["x"].values.as_ptr(), values);
    assert_eq!(bindings.active["x"].capacity, entry_capacity);
    assert_eq!(bindings.active_capacity, active_capacity);
    assert_eq!(bindings.scope_capacity, scope_capacity);
}

#[test]
fn complete_entry_retirement_refuses_before_mutation_and_keeps_charges() {
    let mut bindings = duplicate_scope(false);
    let active_capacity = bindings.active_capacity;
    let scope_capacity = bindings.scope_capacity;
    let values = bindings.active["x"].values.as_ptr();
    let refused = control(53);
    assert!(matches!(
        bindings.pop_scope(&refused),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(
        refused.usage(),
        CompilerUsage {
            work: 30,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(bindings.scopes.len(), 1);
    assert_eq!(bindings.scopes[0].names, ["x", "x"]);
    assert_eq!(
        bindings.active["x"].values,
        [vec![Span::new(2, 3)], vec![Span::new(3, 4)]]
    );
    assert_eq!(bindings.active["x"].values.as_ptr(), values);
    assert_eq!(bindings.active_capacity, active_capacity);
    assert_eq!(bindings.scope_capacity, scope_capacity);
    let before_retry = refused.usage();
    let accepted = control(54);
    bindings.pop_scope(&accepted).unwrap();
    assert_eq!(
        accepted.usage(),
        CompilerUsage {
            work: 54,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    assert!(bindings.scopes.is_empty());
    assert!(bindings.active.is_empty());
    assert_eq!(bindings.active_capacity, active_capacity);
    assert_eq!(bindings.scope_capacity, scope_capacity);
    assert_eq!(refused.usage(), before_retry);
}
