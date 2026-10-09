use super::core_reference::cleanup::{self, Case};
use super::observations;

const LEDGER: &str = include_str!("../fixtures/embedded/programs/resources/module-01.wzi");

fn source(case: &Case) -> String {
    let ledger = match case {
        Case::NewestFirst => Some(include_str!(
            "../fixtures/embedded/programs/resources/cleanup_runs_newest_first-01.wzi"
        )),
        Case::TryPropagation => Some(include_str!(
            "../fixtures/embedded/programs/resources/a_failing_try_closes_what_it_leaves_behind-01.wzi"
        )),
        Case::OrdinaryWriteback => Some(include_str!(
            "../fixtures/embedded/programs/resources/ordinary_inout_returns_always_write_back-01.wzi"
        )),
        Case::PanicInout => Some(include_str!(
            "../fixtures/embedded/programs/resources/a_panic_closes_what_it_borrowed-01.wzi"
        )),
        _ => None,
    };
    if let Some(body) = ledger {
        return format!("{LEDGER}{body}");
    }
    match case {
        Case::Structural { failing, primary } => {
            let mut source = include_str!(
                "../fixtures/embedded/programs/resources/panic_cleanup_keeps_the_primary_and_suppresses_close_failures-01.wzi"
            ).replace(
                "name == \"second\"",
                match failing {
                    None => "false",
                    Some(0) => "name == \"first\"",
                    Some(1) => "name == \"second\"",
                    Some(_) => panic!("the structural domain has two leaves"),
                },
            );
            if !primary { source = source.replace("panic(\"boom\")", "let _ = 0"); }
            source
        }
        Case::FailingInout => include_str!(
            "../fixtures/embedded/programs/resources/failing_inout_cleanup_does_not_skip_caller_cleanup-01.wzi"
        ).into(),
        Case::PendingBuiltin => include_str!(
            "../fixtures/embedded/programs/resources/value_builtin_cleanup_preserves_primary_and_pending_result-02.wzi"
        ).into(),
        Case::PendingBlock(fail) => include_str!(
            "../fixtures/embedded/templates/wirm_ownership/discarded_block_result_stays_owned_when_an_inner_close_fails-01.wzi"
        ).replace("{fail}", if *fail { "true" } else { "false" })
            .replace("{{", "{").replace("}}", "}"),
        _ => unreachable!(),
    }
}

#[test]
fn ownership_delivery_try_and_panic_cleanup_match_an_independent_reference() {
    let cases = cleanup::cases();
    assert_eq!(cases.len(), 14);
    for case in cases {
        let source = source(&case);
        let expected = cleanup::evaluate(&case);
        for run in observations::sequential(&source, 32) {
            assert_eq!(run.observation, expected, "{case:?}, {:?}", run.backend);
        }
    }
}
