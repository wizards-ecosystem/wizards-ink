#[path = "core_oracle/observations.rs"]
mod observations;

#[test]
fn explicit_fifo_and_seeded_profiles_match_legal_depth_and_cleanup_schedules() {
    use core_reference::suspension::{Scenario, outcomes};
    use wizc::runtime::ScheduleStrategy;
    let mut seeded_nonzero = false;
    for (helper, source) in [
        (false, include_str!("fixtures/g023/schedule-depth.wzi")),
        (
            true,
            include_str!("fixtures/g023/schedule-depth-cleanup.wzi"),
        ),
    ] {
        for maximum in [2, 3] {
            let expected = outcomes(Scenario::Depth { maximum, helper });
            assert!(expected.iter().all(|outcome| outcome.quiescent));
            for (strategy, seed) in [
                (ScheduleStrategy::Fifo, 0),
                (ScheduleStrategy::Seeded, 1),
                (ScheduleStrategy::Seeded, 7),
                (ScheduleStrategy::Seeded, 41),
                (ScheduleStrategy::Seeded, 97),
            ] {
                for run in observations::scheduled(source, maximum, seed, strategy.clone()) {
                    assert!(!run.parking.receive_marker && !run.parking.received_marker);
                    assert!(run.parking.choices.is_empty());
                    assert!(run.parking.witness(1).is_none() && run.parking.witness(2).is_none());
                    assert!(
                        expected
                            .iter()
                            .any(|outcome| outcome.observation == run.observation),
                        "maximum={maximum}, helper={helper}, {strategy:?}, seed={seed}, {run:?}"
                    );
                    if matches!(strategy, ScheduleStrategy::Fifo) {
                        assert!(run.decisions.iter().all(|&choice| choice == 0));
                    } else {
                        seeded_nonzero |= run.decisions.iter().any(|&choice| choice != 0);
                    }
                }
            }
        }
    }
    assert!(
        seeded_nonzero,
        "the explicit seeded profiles exercised a non-FIFO choice"
    );
}

#[test]
fn mutating_iteration_at_typed_depth_refusal_keeps_binder_and_remaining_owners() {
    for (helper, source) in [
        (false, include_str!("fixtures/g023/mutating-depth.wzi")),
        (
            true,
            include_str!("fixtures/g023/mutating-depth-close-failure.wzi"),
        ),
    ] {
        for maximum in 0..=3 {
            eprintln!("mutating fixture: maximum={maximum}, helper={helper}");
            let expected = core_reference::cleanup::mutating_depth(maximum, helper);
            for run in observations::sequential(source, maximum) {
                assert_eq!(
                    run.observation, expected,
                    "maximum={maximum}, helper={helper}, {:?}",
                    run.backend
                );
            }
        }
    }
}

mod core_reference {
    pub(crate) mod cleanup;
    pub(crate) mod suspension;
}
