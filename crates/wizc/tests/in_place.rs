//! `f(&x)` is a move, so mutation happens where the value lives.
//!
//! [ADR-0003](../../../docs/decisions/0003-value-semantics-inout.md) makes
//! `f(&x)` mean `x = f(x_owned)`, and
//! [ADR-0010](../../../docs/decisions/0010-memory-optimized-rc.md) makes that
//! free when nothing else holds the value. The tree-walker used to *read* the
//! argument out of its slot, which left the slot holding a second reference,
//! so every `Rc::make_mut` underneath copied: `xs.push(i)` in a loop cost the
//! length of `xs` each time, and 200k pushes took three minutes against the
//! VM's tenth of a second.
//!
//! Both backends are timed here, because the gate between them says nothing
//! about how long either takes to agree.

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

fn units<'a>(session: &'a Session) -> Vec<wizc::interp::ModuleUnit<'a>> {
    session.modules.iter().map(|m| m.unit()).collect()
}

fn tree_walk(session: &Session) -> String {
    let units = units(session);
    let mut out = Vec::new();
    wizc::interp::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut out,
    )
    .expect("no panic");
    String::from_utf8(out).expect("utf-8")
}

fn vm(session: &Session) -> String {
    let units = units(session);
    let mut out = Vec::new();
    wizc::vm::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut out,
    )
    .expect("no panic");
    String::from_utf8(out).expect("utf-8")
}

/// Both backends, timed, on the same program.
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

/// Fifty thousand in-place mutations, on both backends.
///
/// A ratio of two sizes reads like the better test and is the worse one: the
/// durations are milliseconds, so a busy machine turns it flaky. The margin
/// here is what makes it reliable instead: 50,000 pushes take about a tenth
/// of a second per backend, and copying the list each time is 1.25 billion
/// element copies, which is minutes. The budget catches the shape of the bug
/// rather than a regression of any particular size: between a tenth of a
/// second and thirty of them, this says nothing.
fn stays_linear(program: impl Fn(usize) -> String) {
    let budget = Duration::from_secs(30);
    let (_, walking, running) = both(&program(50_000));
    assert!(walking < budget, "tree-walker took {walking:?}");
    assert!(running < budget, "VM took {running:?}");
}

#[test]
fn pushing_to_a_local_list_is_linear() {
    stays_linear(|n| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/pushing_to_a_local_list_is_linear-01.wzi"
            ),
            n = n
        )
    });
}

#[test]
fn pushing_through_a_field_is_linear() {
    stays_linear(|n| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/pushing_through_a_field_is_linear-01.wzi"
            ),
            n = n
        )
    });
}

#[test]
fn pushing_through_a_user_function_is_linear() {
    stays_linear(|n| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/pushing_through_a_user_function_is_linear-01.wzi"
            ),
            n = n
        )
    });
}

/// Two-phase calls: the argument reads the list before the push takes it, and
/// releases its read first, so the push still mutates in place.
#[test]
fn an_argument_that_reads_the_place_stays_linear() {
    stays_linear(|n| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/an_argument_that_reads_the_place_stays_linear-01.wzi"
            ),
            n = n
        )
    });
    let (out, _, _) = both(&format!(
        include_str!(
            "fixtures/embedded/templates/in_place/an_argument_that_reads_the_place_stays_linear-01.wzi"
        ),
        n = 4
    ));
    assert_eq!(out, "4 3\n");
}

/// An update whose base nothing else holds writes into the base's storage,
/// and leaves no second owner behind for the next write to copy around.
#[test]
fn an_update_of_a_unique_base_stays_linear() {
    stays_linear(|n| {
        format!(
            include_str!(
                "fixtures/embedded/templates/in_place/an_update_of_a_unique_base_stays_linear-01.wzi"
            ),
            n = n
        )
    });
}

#[test]
fn writing_a_map_key_is_linear() {
    stays_linear(|n| {
        format!(
            include_str!("fixtures/embedded/templates/in_place/writing_a_map_key_is_linear-01.wzi"),
            n = n
        )
    });
}

#[test]
fn a_value_the_program_still_shares_is_still_copied() {
    // The speed comes from uniqueness, not from mutating through a shared
    // reference: `copy` has to keep what it was given.
    let (out, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/a_value_the_program_still_shares_is_still_copied-01.wzi"
    ));
    assert_eq!(out, "[1, 2, 3, 4] [1, 2, 3]\n");
}

#[test]
fn a_map_entry_keeps_its_position_when_written_through() {
    // Insertion order is guaranteed on every backend, so taking an entry out
    // and putting it back must not move it to the end.
    let (out, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/a_map_entry_keeps_its_position_when_written_through-01.wzi"
    ));
    assert_eq!(out, "[\"a\", \"b\"]\n");
}

#[test]
fn two_disjoint_paths_of_one_value_are_both_written_back() {
    let (out, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/two_disjoint_paths_of_one_value_are_both_written_back-01.wzi"
    ));
    assert_eq!(out, "[0, 1] [9, 2]\n");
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

/// Nothing that can run while the call holds the place may read it, in *any*
/// expression form: a closure passed alongside runs during the call.
///
/// This is the whole of what makes the move safe rather than merely fast: the
/// value is gone from its slot between the take and the writeback, and
/// [Checker::check_exclusivity]'s walker is what says nothing looks. The
/// walker had four blind spots, and each one let a program that checks clean
/// put `()` into a `List<Int>`: one of them crashed the interpreter on
/// `unreachable!` afterwards. The walker is exhaustive now, so a new
/// expression form cannot compile until it has been considered; these are the
/// four that were missing, plus the one case that was covered. A plain
/// argument is evaluated before the take, so it may read the place.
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

/// A slice with more path after it writes through to the original.
///
/// The place checker read a range index as an element, so `xs[a..b][0]` was
/// `Int is not indexable` and no program could reach the branches all three
/// place navigators carry for exactly this shape. Three copies of unreachable
/// code are three copies of untested code.
#[test]
fn a_slice_with_a_path_after_it_reaches_the_original() {
    let (out, _, _) = both(include_str!(
        "fixtures/embedded/programs/in_place/a_slice_with_a_path_after_it_reaches_the_original-01.wzi"
    ));
    assert_eq!(
        out,
        "[[1, 2, 0], [9, 9], [5, 6]] [1, 99, 3, 4, 5]
"
    );
}
