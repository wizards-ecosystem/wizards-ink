use super::core_reference::captures::{self, Case};
use super::observations;

const SNAPSHOT: &str =
    include_str!("../fixtures/embedded/programs/run/escaping_closures_snapshot_captures-01.wzi");
const SHARED: &str =
    include_str!("../fixtures/embedded/programs/run/nonescaping_closures_share_mutations-01.wzi");
const ARGUMENT: &str = include_str!(
    "../fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-03.wzi"
);

fn source(case: &Case) -> String {
    match case {
        Case::Snapshot { initial, later } => SNAPSHOT
            .replace("count = 10", &format!("count = {initial}"))
            .replace("count = 99", &format!("count = {later}")),
        Case::Shared(values) => SHARED.replace("[1, 2, 3]", &format!("{values:?}")),
        Case::ArgumentSnapshot(initial) => {
            ARGUMENT.replace("xs = [1]", &format!("xs = [{initial}]"))
        }
    }
}

#[test]
fn captures_and_ordinary_argument_delivery_match_an_independent_reference() {
    let cases = captures::cases();
    assert_eq!(cases.len(), 57);
    for case in cases {
        let source = source(&case);
        let expected = captures::evaluate(&case);
        for run in observations::sequential(&source, 32) {
            assert_eq!(
                run.observation.stdout, expected,
                "{case:?}, {:?}",
                run.backend
            );
            assert_eq!(run.observation.failure, None, "{case:?}, {:?}", run.backend);
        }
    }
}
