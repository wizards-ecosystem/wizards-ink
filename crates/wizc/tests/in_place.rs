//! `f(&x)` is a move, so mutation happens where the value lives ([ADR-0003](../../../docs/decisions/0003-value-semantics-inout.md), [ADR-0010](../../../docs/decisions/0010-memory-optimized-rc.md)).
//! Both backends are timed, because the gate between them does not measure how long either takes.

use std::time::{Duration, Instant};

use wizc::api::Session;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    let session = Session::from_modules(modules, 0).unwrap();
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    session
}

fn units(session: &Session) -> Vec<wizc::interp::ModuleUnit<'_>> {
    session.modules.iter().map(|module| module.unit()).collect()
}

fn tree_walk(session: &Session) -> String {
    let units = units(session);
    let mut printed = Vec::new();
    wizc::interp::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut printed,
    )
    .expect("no panic");
    String::from_utf8(printed).expect("utf-8")
}

fn vm(session: &Session) -> String {
    let units = units(session);
    let mut printed = Vec::new();
    wizc::vm::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut printed,
    )
    .expect("no panic");
    String::from_utf8(printed).expect("utf-8")
}

fn both(source: &str) -> (String, Duration, Duration) {
    let session = session(source);
    let start = Instant::now();
    let walked = tree_walk(&session);
    let walking = start.elapsed();
    let start = Instant::now();
    let ran = vm(&session);
    let running = start.elapsed();
    assert_eq!(walked, ran, "the backends disagree");
    (walked, walking, running)
}

/// The budget catches the shape of the bug: 50,000 pushes take a tenth of a second, and copying the list each time takes minutes.
/// A ratio of two sizes would be flaky: the durations are milliseconds. Between a tenth of a second and thirty, this says nothing.
fn stays_linear(program: impl Fn(usize) -> String) {
    let budget = Duration::from_secs(30);
    let (_, walking, running) = both(&program(50_000));
    assert!(walking < budget, "tree-walker took {walking:?}");
    assert!(running < budget, "VM took {running:?}");
}

fn codes(source: &str) -> Vec<&'static str> {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0)
        .unwrap()
        .diagnostics()
        .unwrap()
        .iter()
        .map(|entry| entry.diagnostic.code)
        .collect()
}

#[test]
fn pushing_to_a_local_list_is_linear() {
    stays_linear(|count| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/pushing_to_a_local_list_is_linear-01.wzi"
            ),
            n = count
        )
    });
}

#[test]
fn pushing_through_a_field_is_linear() {
    stays_linear(|count| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/pushing_through_a_field_is_linear-01.wzi"
            ),
            n = count
        )
    });
}

#[test]
fn pushing_through_a_user_function_is_linear() {
    stays_linear(|count| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/pushing_through_a_user_function_is_linear-01.wzi"
            ),
            n = count
        )
    });
}

/// The argument releases its read before the push takes the list, so the push still mutates in place.
#[test]
fn an_argument_that_reads_the_place_stays_linear() {
    stays_linear(|count| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/an_argument_that_reads_the_place_stays_linear-01.wzi"
            ),
            n = count
        )
    });
    let (printed, _, _) = both(&format!(
        include_str!(
            "fixtures/embedded/templates/in_place/an_argument_that_reads_the_place_stays_linear-01.wzi"
        ),
        n = 4
    ));
    assert_eq!(printed, "4 3\n");
}

/// The update leaves no second owner behind for the next write to copy around.
#[test]
fn an_update_of_a_unique_base_stays_linear() {
    stays_linear(|count| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/an_update_of_a_unique_base_stays_linear-01.wzi"
            ),
            n = count
        )
    });
}

#[test]
fn writing_a_map_key_is_linear() {
    stays_linear(|count| {
        format!(
            include_str!("fixtures/embedded/templates/in_place/writing_a_map_key_is_linear-01.wzi"),
            n = count
        )
    });
}

#[test]
fn a_value_the_program_still_shares_is_still_copied() {
    // The speed comes from uniqueness, not from mutating through a shared reference: `copy` has to keep what it was given.
    let (printed, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/a_value_the_program_still_shares_is_still_copied-01.wzi"
    ));
    assert_eq!(printed, "[1, 2, 3, 4] [1, 2, 3]\n");
}

#[test]
fn a_map_entry_keeps_its_position_when_written_through() {
    // Insertion order is guaranteed on every backend, so taking an entry out and putting it back must not move it to the end.
    let (printed, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/a_map_entry_keeps_its_position_when_written_through-01.wzi"
    ));
    assert_eq!(printed, "[\"a\", \"b\"]\n");
}

#[test]
fn two_disjoint_paths_of_one_value_are_both_written_back() {
    let (printed, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/two_disjoint_paths_of_one_value_are_both_written_back-01.wzi"
    ));
    assert_eq!(printed, "[0, 1] [9, 2]\n");
}

/// The value is gone from its slot between the take and the writeback, so a closure passed alongside must not read it; a plain argument runs before the take.
#[test]
fn nothing_else_in_the_call_may_read_the_place() {
    const HOLD: &str = include_str!(
        "fixtures/embedded/programs/in_place/nothing_else_in_the_call_may_read_the_place-01.wzi"
    );
    const RUN: &str = include_str!(
        "fixtures/embedded/programs/in_place/nothing_else_in_the_call_may_read_the_place-02.wzi"
    );
    for (what, source) in [
        (
            "a match guard",
            format!(
                "{HOLD}fn main() uses io {{\n    var xs = [1, 2, 3]\n    let n = hold(&xs, fn() {{ match 0 {{ z if xs.len() > 0 => 1, _ => 2 }} }})\n    print(\"{{n}}\")\n}}\n"
            ),
        ),
        (
            "an assert message",
            format!(
                "{RUN}fn main() uses io {{\n    var xs = [1, 2, 3]\n    run(&xs, fn() {{ assert false, \"saw {{xs}}\" }})\n}}\n"
            ),
        ),
        (
            "a scope body",
            format!(
                "{RUN}fn main() uses io {{\n    var xs = [1, 2, 3]\n    run(&xs, fn() {{ scope {{ print(\"{{xs}}\") }} }})\n}}\n"
            ),
        ),
        (
            "a spawn body",
            format!(
                "{RUN}fn main() uses io {{\n    var xs = [1, 2, 3]\n    run(&xs, fn() {{ scope {{ let t = spawn print(\"{{xs}}\") }} }})\n}}\n"
            ),
        ),
        (
            "the right-hand side of an operator",
            format!(
                "{HOLD}fn main() uses io {{\n    var xs = [1, 2, 3]\n    let n = hold(&xs, fn() {{ 1 + xs.len() }})\n    print(\"{{n}}\")\n}}\n"
            ),
        ),
    ] {
        let found = codes(&source);
        assert!(
            found.contains(&"exclusivity"),
            "{what} read the place and was allowed: {found:?}"
        );
    }
}

/// All three place navigators carry a branch for this shape, which only `xs[a..b][0]` reaches.
#[test]
fn a_slice_with_a_path_after_it_reaches_the_original() {
    let (printed, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/a_slice_with_a_path_after_it_reaches_the_original-01.wzi"
    ));
    assert_eq!(
        printed,
        "[[1, 2, 0], [9, 9], [5, 6]] [1, 99, 3, 4, 5]
"
    );
}
