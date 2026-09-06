use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile};

#[test]
fn receiver_probes_preserve_variable_aliases_and_use_distinct_scratch_state() {
    let world = World::new();
    let budget = CompilerControl::new(CompilerProfile::default());
    let candidate = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    let shared = Ty::Tuple(vec![Ty::Var(7), Ty::Var(7)]);
    let distinct = Ty::Tuple(vec![Ty::Var(7), Ty::Var(8)]);
    for _ in 0..2 {
        assert!(matches!(
            world
                .receiver_viability(ModuleId(0), &shared, &candidate, &[], &[], &budget)
                .unwrap(),
            ReceiverViability::Mismatch
        ));
        assert!(matches!(
            world
                .receiver_viability(ModuleId(0), &distinct, &candidate, &[], &[], &budget)
                .unwrap(),
            ReceiverViability::Viable
        ));
    }
    assert!(budget.usage().work > 0 && budget.usage().storage > 0);
    let before = budget.usage();
    budget.cancel_handle().cancel();
    assert!(matches!(
        world.receiver_viability(ModuleId(0), &distinct, &candidate, &[], &[], &budget),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(budget.usage(), before);
}

#[test]
fn receiver_semantic_mismatch_is_distinct_from_the_callers_budget_stop() {
    let world = World::new();
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(matches!(
        world
            .receiver_viability(ModuleId(0), &Ty::Int, &Ty::Bool, &[], &[], &budget)
            .unwrap(),
        ReceiverViability::Mismatch
    ));
    let limited = CompilerControl::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        world.receiver_viability(ModuleId(0), &Ty::Int, &Ty::Bool, &[], &[], &limited),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        world.receiver_viability(ModuleId(0), &Ty::Int, &Ty::Int, &[], &[], &limited),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let fresh = CompilerControl::new(CompilerProfile::default());
    assert!(matches!(
        world
            .receiver_viability(ModuleId(0), &Ty::Int, &Ty::Int, &[], &[], &fresh)
            .unwrap(),
        ReceiverViability::Viable
    ));
}
