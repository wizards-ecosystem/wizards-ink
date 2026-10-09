//! The two backends, on programs nobody wrote.
//!
//! [tests/vm.rs] checks the differential gate on the corpus and on probes
//! someone thought of, which is exactly the set of combinations someone thought
//! of. This generates well-typed programs instead and holds the same gate over
//! them: byte-identical output, and byte-identical panic text when they trap.
//!
//! Well-typed is the point and the difficulty. Random tokens never check, so
//! they never reach a backend at all; these are built type-first (an expression
//! is generated *for* a type) so every program compiles by construction and the
//! generator never has to guess. Anything that fails to check is a generator
//! bug, and the test says so rather than skipping it.
//!
//! Traps are included rather than avoided. `1 / 0` and `Int.MAX * 2` are where
//! two backends most easily disagree, and a panic is part of a program's
//! meaning ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).

mod shrink;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};

use wizc::RootDatabase;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};
use wizc::project::{self, ModuleData};
use wizc::span::Span;

#[path = "support/generated.rs"]
mod generated;
#[cfg(not(target_family = "wasm"))]
use generated::native_outcome;
use generated::{
    PRELUDE, Piece, Rng, SEEDS, assemble, both, first_line, outcome, panic_message, per_seed,
    per_seed_on, program,
};

/// The smallest program from these pieces that still fails.
fn shrink(pieces: &[Piece], fails: impl Fn(&str) -> bool) -> String {
    assemble(&shrink::smallest(pieces, |kept| fails(&assemble(kept))))
}

/// The shrunk program and what it did, ready to print in a failure.
fn report(statements: &[Piece], seed: u64, case: usize, what: &str) -> String {
    let smallest = shrink(
        statements,
        |source| matches!(outcome(source), Ok((walked, compiled)) if walked != compiled),
    );
    let (walked, compiled) = both(&smallest);
    format!(
        "seed {seed}, case {case}: {what} diverged\n\
         {smallest}\n\
         tree-walker: {walked:?}\n\
         vm:          {compiled:?}"
    )
}

#[cfg(not(target_family = "wasm"))]
fn native_report(statements: &[Piece], seed: u64, case: usize) -> String {
    let smallest = shrink(
        statements,
        |source| matches!(native_outcome(source), Ok((bytecode, native)) if bytecode != native),
    );
    let (bytecode, native) =
        native_outcome(&smallest).expect("a retained native counterexample still compiles");
    format!(
        "seed {seed}, case {case}: native execution diverged\n\
         {smallest}\n\
         bytecode: {bytecode:?}\n\
         native:   {native:?}"
    )
}

#[test]
fn seeds_answer_in_order_and_the_first_failing_seed_is_reported() {
    let seeds: Vec<u64> = (0..40).collect();
    let doubled = per_seed(&seeds, |seed| seed * 2);
    assert_eq!(
        doubled,
        seeds.iter().map(|seed| seed * 2).collect::<Vec<_>>()
    );

    // Two workers: seed 5 waits until seed 30 has failed, so the later seed
    // fails first in time on any machine, and the earlier one is reported.
    let started: Vec<AtomicBool> = seeds.iter().map(|_| AtomicBool::new(false)).collect();
    let thirty_failed = AtomicBool::new(false);
    let failure = catch_unwind(AssertUnwindSafe(|| {
        per_seed_on(2, &seeds, |seed| {
            started[seed as usize].store(true, Ordering::SeqCst);
            match seed {
                5 => {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                    while !thirty_failed.load(Ordering::SeqCst) {
                        assert!(std::time::Instant::now() < deadline, "seed 30 never failed");
                        std::thread::yield_now();
                    }
                    panic!("seed 5 failed")
                }
                30 => {
                    thirty_failed.store(true, Ordering::SeqCst);
                    panic!("seed 30 failed")
                }
                _ => seed,
            }
        })
    }))
    .expect_err("a failing seed fails the run");
    assert_eq!(panic_message(&*failure).as_deref(), Some("seed 5 failed"));
    let ran: Vec<u64> = seeds
        .iter()
        .copied()
        .filter(|seed| started[*seed as usize].load(Ordering::SeqCst))
        .collect();
    assert_eq!(
        ran,
        (0..=30).collect::<Vec<_>>(),
        "no seed after 30 started"
    );

    // A payload that is not text comes back unchanged.
    let failure = catch_unwind(|| {
        per_seed_on(3, &seeds, |seed| {
            if seed == 3 {
                std::panic::panic_any(7u8)
            }
            seed
        })
    })
    .expect_err("a failing seed fails the run");
    assert_eq!(failure.downcast_ref::<u8>(), Some(&7));
}

#[test]
fn the_two_backends_agree_on_programs_nobody_wrote() {
    let counts = per_seed(SEEDS, |seed| {
        let (mut ran, mut trapped) = (0, 0);
        let mut rng = Rng(seed);
        for case in 0..60 {
            let statements = program(&mut rng);
            let source = assemble(&statements);
            let (walked, compiled) = both(&source);
            assert!(
                walked.0 == compiled.0,
                "{}",
                report(&statements, seed, case, "output")
            );
            assert!(
                walked.1 == compiled.1,
                "{}",
                report(&statements, seed, case, "panic")
            );
            ran += 1;
            if !walked.1.is_empty() {
                trapped += 1;
            }
        }
        (ran, trapped)
    });
    let ran: usize = counts.iter().map(|(ran, _)| ran).sum();
    let trapped: usize = counts.iter().map(|(_, trapped)| trapped).sum();
    // Traps are the interesting half (division by zero and overflow are where
    // two backends most easily disagree) so a run that never reaches one is a
    // run that tested less than it looks like it did.
    assert!(ran >= 700, "only {ran} programs");
    assert!(
        trapped > 10,
        "only {trapped} of {ran} programs trapped: the generator has stopped \
         producing the case worth testing"
    );
}

#[cfg(not(target_family = "wasm"))]
fn assert_native_regions_agree(cases: usize) {
    per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x4e41_5449_5645);
        for case in 0..cases {
            let mut statements = program(&mut rng);
            statements.push(Piece::statement("    print(\"{twice(21)}\")\n".to_string()));
            let source = assemble(&statements);
            let (bytecode, native) = native_outcome(&source)
                .unwrap_or_else(|why| panic!("seed {seed}, case {case}: {why}\n{source}"));
            assert_eq!(
                bytecode,
                native,
                "{}",
                native_report(&statements, seed, case)
            );
        }
    });
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_agree_on_generated_programs() {
    assert_native_regions_agree(8);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_preserve_a_captured_inout_value_across_calls() {
    let source = format!(
        "{PRELUDE}\nfn main() uses io {{\n\
         \x20   var value = 9223372036854775807\n\
         \x20   bump(&value, -9223372036854775808)\n\
         \x20   print(\"{{apply(0, fn(n) {{ n + value }})}}\")\n\
         \x20   let record = P(a: twice(value), b: \"kept\")\n\
         \x20   print(\"{{record}}\")\n\
         }}\n"
    );
    let (bytecode, native) = native_outcome(&source).expect("compile captured inout regression");
    assert_eq!(bytecode, native, "{source}");
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[ignore = "long native differential soak"]
fn native_regions_agree_on_a_larger_generated_corpus() {
    assert_native_regions_agree(60);
}

/// Formatting a generated program does not change what it does.
///
/// `fmt` verifies its own output parses and says the same thing, and "the same
/// thing" is a token comparison. This is the stronger claim: it *runs* the
/// same.
#[test]
fn formatting_does_not_change_what_a_program_does() {
    per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x5EED);
        for case in 0..40 {
            let source = assemble(&program(&mut rng));
            let formatted = wizc::fmt::format(&source)
                .unwrap_or_else(|found| panic!("seed {seed}, case {case}: {:?}\n{source}", found));
            let before = both(&source).0;
            let after = both(&formatted).0;
            assert_eq!(
                before.0, after.0,
                "seed {seed}, case {case}: formatting changed what it printed\n\
                 --- before\n{source}\n--- after\n{formatted}"
            );
            // A panic names where it happened, and formatting moves code to
            // other lines, so the *location* is expected to differ: what must
            // not is which panic it is.
            assert_eq!(
                first_line(&before.1),
                first_line(&after.1),
                "seed {seed}, case {case}: formatting changed the panic\n\
                 --- before\n{source}\n--- after\n{formatted}"
            );
        }
    });
}

/// The same gate, over far more programs than a test run should take.
///
/// Ignored by default and meant to be asked for:
/// `cargo test -p wizc --test differential -- --ignored --nocapture`.
/// A property worth holding is worth soaking occasionally, and a soak worth
/// running is worth keeping where the next person can find it.
#[test]
#[ignore = "a soak, not a gate: run it on purpose"]
fn a_long_soak_finds_nothing_either() {
    let seeds: Vec<u64> = (0..400).collect();
    let counts = per_seed(&seeds, |seed| {
        let (mut ran, mut trapped) = (0, 0);
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9));
        for case in 0..50 {
            let statements = program(&mut rng);
            let source = assemble(&statements);
            let (walked, compiled) = both(&source);
            assert!(
                walked.0 == compiled.0,
                "{}",
                report(&statements, seed, case, "output")
            );
            assert!(
                walked.1 == compiled.1,
                "{}",
                report(&statements, seed, case, "panic")
            );
            // Formatting is meaning-preserving on the same programs.
            let formatted = wizc::fmt::format(&source)
                .unwrap_or_else(|found| panic!("seed {seed}, case {case}: {:?}\n{source}", found));
            let after = both(&formatted).0;
            assert_eq!(
                walked.0, after.0,
                "seed {seed}, case {case}: formatting changed what it printed\n{source}"
            );
            assert_eq!(
                first_line(&walked.1),
                first_line(&after.1),
                "seed {seed}, case {case}: formatting changed the panic\n{source}"
            );
            ran += 1;
            if !walked.1.is_empty() {
                trapped += 1;
            }
        }
        (ran, trapped)
    });
    let ran: usize = counts.iter().map(|(ran, _)| ran).sum();
    let trapped: usize = counts.iter().map(|(_, trapped)| trapped).sum();
    println!("{ran} programs, {trapped} of them trapped");
}

/// The shrinker keeps what fails and drops everything else.
///
/// A shrinker nobody checks is a shrinker that quietly returns its input, and
/// the failure it was supposed to make readable arrives as a whole program
/// anyway.
#[test]
fn a_failure_shrinks_to_the_statement_that_caused_it() {
    let statements: Vec<Piece> = (0..16)
        .map(|n| {
            Piece::statement(format!(
                "    print(\"{}\")\n",
                if n == 11 { "boom" } else { "quiet" }
            ))
        })
        .collect();
    let smallest = shrink(&statements, |source| source.contains("boom"));
    assert_eq!(smallest.matches("print(").count(), 1, "{smallest}");
    assert!(smallest.contains("boom"), "{smallest}");
}

/// And it never hands back a program that stopped compiling.
///
/// Statements read names earlier ones bound, so most single deletions break
/// the rest. The rule is "still fails", and a candidate that no longer checks
/// does not fail, which is the whole reason [outcome] returns a result rather
/// than panicking.
#[test]
fn shrinking_will_not_break_the_program_it_is_shrinking() {
    let mut statements = vec![Piece::statement(include_str!("fixtures/embedded/templates/differential/shrinking_will_not_break_the_program_it_is_shrinking-01.wzi").to_string())];
    for n in 0..8 {
        statements.push(Piece::statement(format!("    print(\"{n}\")\n")));
    }
    statements.push(Piece::statement("    print(\"{v0}\")\n".to_string()));

    // The failure is the binding's value reaching the output, which only
    // happens while both the binding and the print that reads it survive.
    let smallest = shrink(
        &statements,
        |source| matches!(outcome(source), Ok((walked, _)) if walked.0.contains("42")),
    );
    assert_eq!(smallest.matches("print(").count(), 1, "{smallest}");
    assert!(smallest.contains("let v0 = 6 * 7"), "{smallest}");
    assert!(outcome(&smallest).is_ok(), "{smallest}");
}

/// A generated function is a piece too: the shrinker keeps the one the
/// failure calls, with its call, and drops the one nothing needs.
#[test]
fn shrinking_keeps_the_function_a_failure_calls() {
    let function = |name: &str, body: &str| {
        Piece::item(format!(
            include_str!("fixtures/embedded/templates/differential/program-08.wzi"),
            body,
            name = name,
            param = "p",
            ty = "Pair"
        ))
    };
    let mut pieces = vec![function("f0", "(p).weight * 111"), function("f1", "0")];
    for n in 0..6 {
        pieces.push(Piece::statement(format!("    print(\"{n}\")\n")));
    }
    pieces.push(Piece::statement(
        "    print(\"{f1(tree(0))}\")\n".to_string(),
    ));
    pieces.push(Piece::statement(
        "    print(\"{f0(tree(3))}\")\n".to_string(),
    ));

    let smallest = shrink(
        &pieces,
        |source| matches!(outcome(source), Ok((walked, _)) if walked.0.contains("333")),
    );
    assert_eq!(smallest.matches("print(").count(), 1, "{smallest}");
    assert!(smallest.contains("fn f0(p: Pair)"), "{smallest}");
    assert!(!smallest.contains("fn f1("), "{smallest}");
    assert!(outcome(&smallest).is_ok(), "{smallest}");
}

/// The diagnostics a check produced, in a form two checks can be compared by.
type Answer = Vec<(&'static str, Span, String)>;

/// Checks the analyzed program under a declared work limit.
fn check_under(modules: &[ModuleData], work: u64) -> Result<Answer, CompilerError> {
    let limits = CompilerLimits {
        work,
        ..CompilerLimits::V1
    };
    let request = CompilerRequest::new(limits.validate().expect("a limit within V1"));
    let db = RootDatabase::default();
    let checked = project::check_modules_with_request(&request, &db, modules, 0)?;
    let answer = checked
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .map(|diagnostic| (diagnostic.code, diagnostic.span, diagnostic.message.clone()))
        .collect();
    checked.retire_with_request(&request)?;
    request.try_publish()?;
    Ok(answer)
}

/// The smallest work limit under which the program checks.
fn work_needed(modules: &[ModuleData]) -> u64 {
    let (mut low, mut high) = (0u64, 1 << 22);
    assert!(
        check_under(modules, high).is_ok(),
        "a generated program checks within the search range"
    );
    while low < high {
        let middle = low + (high - low) / 2;
        if check_under(modules, middle).is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// Declared limits are exact and deterministic: one unit of work short of what
/// a program needs refuses with the typed outcome and nothing else, the answer
/// under the need is the answer without a limit, and the need is the same the
/// next time it is measured. A cancellation from another thread ends in the
/// answer or in the typed cancellation, and a cancelled request publishes
/// nothing.
#[test]
fn declared_limits_refuse_exactly_and_deterministically_on_generated_programs() {
    let measured = per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x4255_4447_4554);
        let statements = program(&mut rng);
        let source = assemble(&statements);
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.clone()).unwrap(),
        ])
        .unwrap();
        let unbounded = check_under(&modules, CompilerLimits::V1.work)
            .unwrap_or_else(|error| panic!("seed {seed}: {error}\n{source}"));
        let need = work_needed(&modules);
        assert!(need > 0, "seed {seed}: checking is not free");
        assert!(
            matches!(
                check_under(&modules, need - 1),
                Err(CompilerError::BudgetExceeded { .. })
            ),
            "seed {seed}: one unit short refuses\n{source}"
        );
        assert_eq!(
            check_under(&modules, need).as_ref(),
            Ok(&unbounded),
            "seed {seed}: the answer under the need is the unbounded answer\n{source}"
        );
        if seed < 5 {
            assert_eq!(
                work_needed(&modules),
                need,
                "seed {seed}: the need is deterministic\n{source}"
            );
        }

        let request = CompilerRequest::new(CompilerLimits::V1.validate().unwrap());
        let handle = request.cancel_handle();
        let delay = std::time::Duration::from_micros(seed * 137 % 3000);
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(delay);
            handle.cancel()
        });
        let db = RootDatabase::default();
        let outcome = project::check_modules_with_request(&request, &db, &modules, 0);
        let signalled = canceller.join().expect("the canceller finishes");
        match outcome {
            Ok(checked) => match checked.retire_with_request(&request) {
                Ok(()) => assert!(request.try_publish().is_ok() || signalled),
                Err(CompilerError::Cancelled) => {
                    assert!(signalled, "seed {seed}: only a signal cancels");
                    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
                }
                Err(other) => panic!("seed {seed}: checked retirement ended in {other:?}"),
            },
            Err(CompilerError::Cancelled) => {
                assert!(signalled, "seed {seed}: only a signal cancels");
                assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
            }
            Err(other) => panic!("seed {seed}: a cancellation race ended in {other:?}"),
        }
    });
    assert_eq!(measured.len(), SEEDS.len());
}
