use super::core_reference::suspension::{self, Scenario};
use super::observations;
use wizc::runtime::ScheduleStrategy;

const TEMPLATE: &str = include_str!("../fixtures/g023/suspending-cleanup.wzi");

#[test]
fn cancelled_cleanup_suspends_under_a_shield_and_joins_before_returning() {
    let mut seeded_nonzero = false;
    for panic in [false, true] {
        for close_fails in [false, true] {
            let source = TEMPLATE
                .replace(
                    "should_panic: Bool = true",
                    &format!("should_panic: Bool = {panic}"),
                )
                .replace(
                    "close_failure: Bool = false",
                    &format!("close_failure: Bool = {close_fails}"),
                );
            let expected = suspension::outcomes(Scenario::Shield { panic, close_fails });
            assert!(expected.iter().all(|outcome| outcome.quiescent));
            for (strategy, seed) in [
                (ScheduleStrategy::Fifo, 0),
                (ScheduleStrategy::Seeded, 1),
                (ScheduleStrategy::Seeded, 7),
                (ScheduleStrategy::Seeded, 41),
                (ScheduleStrategy::Seeded, 97),
            ] {
                for run in observations::scheduled(&source, 32, seed, strategy.clone()) {
                    assert!(
                        expected
                            .iter()
                            .any(|outcome| outcome.observation == run.observation),
                        "panic={panic}, close_fails={close_fails}, {strategy:?}, seed={seed}, {run:?}"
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
