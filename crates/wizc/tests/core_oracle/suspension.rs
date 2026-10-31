use wizc::runtime::ScheduleStrategy;

use super::core_reference::suspension::{self, Scenario};
use super::observations;

const TEMPLATE: &str = include_str!("../fixtures/g023/suspending-cleanup.wzi");

#[test]
fn cancelled_cleanup_suspends_under_a_shield_and_joins_before_returning() {
    let mut seeded_nonzero = false;
    for panic in [false, true] {
        for close_fails in [false, true] {
            let mut parked = std::collections::BTreeMap::<String, (bool, bool)>::new();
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
                    assert!(run.parking.receive_marker && run.parking.received_marker);
                    let receive = run.parking.witness(1);
                    let join = run.parking.witness(2);
                    assert_eq!(run.parking.receive_parked, receive.is_some());
                    assert_eq!(run.parking.join_parked, join.is_some());
                    for choice in &run.parking.choices {
                        assert!(choice.runnable.contains(&choice.selected));
                    }
                    if let (Some(receive), Some(join)) = (receive, join) {
                        assert_ne!(receive.event, join.event);
                        assert_eq!(receive.actor, join.actor);
                    }
                    let flags = parked.entry(format!("{:?}", run.backend)).or_default();
                    flags.0 |= receive.is_some();
                    flags.1 |= join.is_some();
                    eprintln!(
                        "panic={panic} close_fails={close_fails} {strategy:?} seed={seed} {:?}: {:?}",
                        run.backend, run.parking
                    );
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
            assert!(
                parked.values().all(|&(receive, join)| receive && join),
                "panic={panic}, close_fails={close_fails}: {parked:?}"
            );
        }
    }
    assert!(
        seeded_nonzero,
        "the explicit seeded profiles exercised a non-FIFO choice"
    );
}
