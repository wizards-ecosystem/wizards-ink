use super::*;

#[test]
fn read_primitives_have_finite_leaf_and_binding_hop_bills() {
    let unifier = Unifier::default();
    boundary(
        3,
        64,
        |budget| unifier.shallow_in(&Ty::Int, budget),
        |ty| assert_eq!(ty, Ty::Int),
    );
    boundary(
        3,
        64,
        |budget| unifier.resolve_in(&Ty::Int, budget),
        |ty| assert_eq!(ty, Ty::Int),
    );
    boundary(
        3,
        64,
        |budget| unifier.known_in(&Ty::Int, budget),
        |ty| assert_eq!(ty, Ty::Int),
    );
    boundary(
        3,
        64,
        |budget| unifier.join_in(&Ty::Never, &Ty::Bool, budget),
        |ty| assert_eq!(ty, Ty::Bool),
    );
    boundary(
        6,
        160,
        |budget| unifier.size_exceeds_in(&Ty::Int, 1, budget),
        |value| assert!(!value),
    );
    boundary(
        5,
        160,
        |budget| unifier.size_exceeds_in(&Ty::Int, 0, budget),
        |value| assert!(value),
    );
    boundary(
        6,
        160,
        |budget| unifier.is_resolved_in(&Ty::Int, budget),
        |value| assert!(value),
    );
    boundary(
        6,
        160,
        |budget| unifier.occurs_with(0, &Ty::Int, &Controlled(budget)),
        |value| assert!(!value),
    );

    let mut bound = Unifier::default();
    let variable = bound.fresh();
    bound.unify(&variable, &Ty::Int).unwrap();
    boundary(
        4,
        64,
        |budget| bound.shallow_in(&variable, budget),
        |ty| assert_eq!(ty, Ty::Int),
    );

    let mut unresolved = Unifier::default();
    let variable = unresolved.fresh();
    boundary(
        3,
        64,
        |budget| unresolved.resolve_in(&variable, budget),
        |ty| assert_eq!(ty, Ty::Error),
    );
}

#[test]
fn early_read_answer_retires_the_shell_and_live_sibling() {
    let unifier = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    };
    let snapshot = Unifier {
        bindings: vec![None]
            .into_iter()
            .map(crate::check::types::unifier::Slot::Variable)
            .collect(),
        trail: Vec::new(),
        row_trail: Vec::new(),
        transactions: 0,
        term_heads: std::collections::HashMap::new(),
    };
    let ty = Ty::Map(Box::new(Ty::Var(0)), Box::new(Ty::Int));

    let owner_admissions = 4;
    let visited_nodes = 2 * 3;
    let scheduled_edges = 2;
    let retired_shell_and_sibling = 2;
    let work = owner_admissions + visited_nodes + scheduled_edges + retired_shell_and_sibling;
    let storage = 4 * LOGICAL_NODE_BYTES + 4 * LOGICAL_SLOT_BYTES;
    assert_eq!((work, storage), (14, 288));

    boundary(
        work,
        storage,
        |budget| unifier.occurs_with(0, &ty, &Controlled(budget)),
        |occurs| assert!(occurs),
    );
    assert_eq!(unifier, snapshot);
}

#[test]
fn read_workspaces_stop_cleanly_at_every_shared_lifecycle_boundary() {
    type Read = fn(&Unifier, &StopBudget) -> Result<bool, CompilerError>;
    let operations: [Read; 3] = [
        |unifier, budget| unifier.size_exceeds_in(&Ty::Int, 1, budget),
        |unifier, budget| unifier.is_resolved_in(&Ty::Int, budget),
        |unifier, budget| unifier.occurs_with(0, &Ty::Int, &Controlled(budget)),
    ];

    for operation in operations {
        let success = StopBudget::new(None);
        operation(&Unifier::default(), &success).unwrap();
        success.assert_admissions(&[1, 1]);
        let finish_exit_poll = success.polls.get();
        assert_eq!(finish_exit_poll, 6);
        let pop_poll = finish_exit_poll - 2;
        let finish_entry_poll = finish_exit_poll - 1;

        for target in [
            StopAt::Admission(1),
            StopAt::Admission(2),
            StopAt::Poll(pop_poll),
            StopAt::Poll(finish_entry_poll),
            StopAt::Poll(finish_exit_poll),
        ] {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = StopBudget::new(Some((target, stop)));
                let unifier = Unifier::default();
                let snapshot = Unifier::default();
                assert_stopped(&budget, stop, || operation(&unifier, &budget));
                assert_eq!(unifier, snapshot);
                let admissions: &[u64] = if target == StopAt::Admission(1) {
                    &[1]
                } else {
                    &[1, 1]
                };
                budget.assert_admissions(admissions);
            }
        }
    }
}
