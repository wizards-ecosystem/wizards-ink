use super::*;

#[test]
fn counts_preserve_both_outcomes_and_do_not_wrap() {
    let mut collector = Collector {
        counts: vec![vec![Counts::default()]],
    };
    collector.instruction(BodyId(0), 0);
    collector.branch(BodyId(0), 0, true);
    collector.branch(BodyId(0), 0, false);
    assert_eq!(
        collector.counts[0][0],
        Counts {
            executions: 1,
            taken: 1,
            not_taken: 1
        }
    );
    collector.counts[0][0].executions = u64::MAX;
    collector.instruction(BodyId(0), 0);
    assert_eq!(collector.counts[0][0].executions, u64::MAX);
}
