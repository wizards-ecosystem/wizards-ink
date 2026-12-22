//! Generated well-typed programs held to the two-backend gate; one failing to check is a bug.
//! A panic is meaning too: [ADR-0030].

#[path = "support/generated.rs"]
mod generated;
mod shrink;

#[cfg(not(target_family = "wasm"))]
#[path = "support/binding.rs"]
mod binding;
#[cfg(not(target_family = "wasm"))]
#[path = "support/capability.rs"]
mod capability;
#[cfg(all(feature = "rehearsal-level", not(target_family = "wasm")))]
#[path = "support/migration.rs"]
mod migration;
#[cfg(not(target_family = "wasm"))]
#[path = "support/scopes.rs"]
mod scopes;

use wizc::RootDatabase;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};
use wizc::project::{self, ModuleData};
use wizir::span::Span;

#[cfg(not(target_family = "wasm"))]
use generated::{
    PARTIES, Recorded, Replayed, Seen, native_outcome, parties_outcome, probed, rich_program,
};
use generated::{
    PRELUDE, Piece, Rng, SEEDS, assemble, both, first_line, outcome, per_seed, program,
};

const SAMPLE_CASES: usize = 3;

type Answer = Vec<(&'static str, Span, String)>;

fn shrink(pieces: &[Piece], fails: impl Fn(&str) -> bool) -> String {
    assemble(&shrink::smallest(pieces, |kept| fails(&assemble(kept))))
}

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

/// The program a choice sequence names, rich or plain, probed after each statement of `main`.
#[cfg(not(target_family = "wasm"))]
fn probed_source(rich: bool, choices: &[usize]) -> String {
    let mut replayed = Replayed { choices, at: 0 };
    let pieces = if rich {
        rich_program(&mut replayed)
    } else {
        program(&mut replayed)
    };
    assemble(&probed(&pieces))
}

/// Which party first disagrees with the VM on `source`, and what each made of it; a party outside its fragment
/// abstains.
#[cfg(not(target_family = "wasm"))]
fn disagreement(source: &str) -> Option<String> {
    disagreement_in(&parties_outcome(source).ok()?)
}

#[cfg(not(target_family = "wasm"))]
fn disagreement_in(outcomes: &[Option<Seen>]) -> Option<String> {
    let vm = outcomes[0].as_ref()?;
    PARTIES
        .iter()
        .zip(outcomes)
        .skip(1)
        .find_map(|((party, _), outcome)| {
            outcome.as_ref().filter(|seen| *seen != vm).map(|seen| {
                format!(
                    "{party} diverged from {}\n  {}: {vm:?}\n  {party}: {seen:?}",
                    PARTIES[0].0, PARTIES[0].0
                )
            })
        })
}

/// Rich and plain generated programs, every party on each; a disagreement shrinks by its choice sequence.
#[cfg(not(target_family = "wasm"))]
fn assert_parties_agree(cases: usize) {
    let joined: usize = per_seed(SEEDS, |seed| {
        let mut joined = 0;
        for rich in [true, false] {
            let mut rng = Recorded {
                inner: Rng(seed ^ 0x5249_4348 ^ u64::from(rich)),
                choices: Vec::new(),
            };
            for case in 0..cases {
                rng.choices.clear();
                let _ = if rich {
                    rich_program(&mut rng)
                } else {
                    program(&mut rng)
                };
                let source = probed_source(rich, &rng.choices);
                let outcomes = parties_outcome(&source);
                if let Err(why) = &outcomes {
                    // The same refusal, whatever body or instruction it names once the program is smaller.
                    let kind = why.rsplit(": ").next().unwrap_or_default().to_string();
                    let smallest = probed_source(
                        rich,
                        &shrink::smallest_choices(&rng.choices, |choices| {
                            parties_outcome(&probed_source(rich, choices))
                                .is_err_and(|why| why.ends_with(&kind))
                        }),
                    );
                    let why =
                        parties_outcome(&smallest).expect_err("the shrunk program still fails");
                    panic!(
                        "seed {seed}, case {case}: the generator wrote a program that {why}\n{smallest}"
                    );
                }
                let outcomes = outcomes.unwrap_or_default();
                if outcomes.iter().all(Option::is_some) {
                    joined += 1;
                }
                if disagreement_in(&outcomes).is_some() {
                    let smallest = probed_source(
                        rich,
                        &shrink::smallest_choices(&rng.choices, |choices| {
                            disagreement(&probed_source(rich, choices)).is_some()
                        }),
                    );
                    let why = disagreement(&smallest).expect("the shrunk program still disagrees");
                    panic!("seed {seed}, case {case}: {why}\n{smallest}");
                }
            }
        }
        joined
    })
    .into_iter()
    .sum();
    eprintln!(
        "parties: the reference oracle joined {joined} of {} generated programs",
        SEEDS.len() * 2 * cases
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn generated_bindings_format_check_launch_and_refuse_their_mutants() {
    binding::assert_bindings(binding::SAMPLE_CASES, binding::SAMPLE_MUTATIONS);
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[ignore = "long binding soak"]
fn generated_bindings_format_check_launch_and_refuse_their_mutants_in_a_larger_corpus() {
    binding::assert_bindings(40, 60);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn generated_programs_with_tasks_resources_and_errors_agree_on_every_party() {
    assert_parties_agree(1);
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[ignore = "long party differential soak"]
fn generated_programs_with_tasks_resources_and_errors_agree_on_every_party_in_a_larger_corpus() {
    assert_parties_agree(60);
}

#[cfg(not(target_family = "wasm"))]
fn assert_scopes_agree(seeds: &[u64]) {
    let (ran, mut reports) = scopes::disagreements(seeds);
    reports.sort_by_key(|report| (report.lines().count() == 1, report.len()));
    eprintln!(
        "scopes: {ran} generated programs, {} disagree",
        reports.len()
    );
    assert!(reports.is_empty(), "{}", reports.join("\n"));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn generated_scopes_fail_cancel_and_end_alike_on_every_engine() {
    assert_scopes_agree(&SEEDS[..4]);
}

#[cfg(not(target_family = "wasm"))]
#[test]
#[ignore = "long scope differential soak"]
fn generated_scopes_fail_cancel_and_end_alike_on_every_engine_in_a_larger_corpus() {
    assert_scopes_agree(&(0..1000).collect::<Vec<u64>>());
}

#[cfg(not(target_family = "wasm"))]
/// The error codes the checker gives `source`.
fn error_codes(source: &str) -> std::collections::BTreeSet<&'static str> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    modules
        .iter()
        .zip(checked.module_tables())
        .filter(|(module, _)| !module.is_prelude())
        .flat_map(|(_, tables)| &tables.diagnostics)
        .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .chain(
            modules
                .iter()
                .flat_map(|module| module.syntax_diagnostics())
                .map(|diagnostic| diagnostic.code),
        )
        .collect()
}

#[cfg(not(target_family = "wasm"))]
/// Violations written where the generator knows what each name holds, as Hephaestus overwrites types (Chaliasos
/// et al., PLDI 2022): a token closed twice, and a fallible function without its `uses io` whose close prints,
/// written out or left to the abandonment a failing `try` and the function's end perform.
fn rich_mutants(source: &str) -> Vec<(&'static str, &'static str, String)> {
    let mut mutants = Vec::new();
    if let Some(line) = source
        .lines()
        .find(|line| line.trim_start().starts_with("close(token"))
    {
        mutants.push((
            "a token closed twice",
            "use-after-move",
            source.replacen(&format!("{line}\n"), &format!("{line}\n{line}\n"), 1),
        ));
    }
    let header = ") -> Result<Int, String> uses io {";
    if source.contains(header) {
        let pure = source.replacen(header, ") -> Result<Int, String> {", 1);
        mutants.push((
            "a fallible function without the effect of its close",
            "missing-effect",
            pure.clone(),
        ));
        mutants.push((
            "a fallible function without the effect of its implicit close",
            "missing-effect",
            pure.replacen("    close(held)\n", "", 1),
        ));
    }
    mutants
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn rule_violations_in_rich_programs_are_refused_with_their_codes() {
    per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x0054_4f4d);
        for case in 0..SAMPLE_CASES {
            let source = assemble(&rich_program(&mut rng));
            for (what, code, mutant) in rich_mutants(&source) {
                let codes = error_codes(&mutant);
                assert!(
                    codes.contains(code),
                    "seed {seed}, case {case}: {what} is refused with {codes:?}, not `{code}`\n{mutant}"
                );
            }
        }
    });
}

fn answer_under(modules: &[ModuleData], work: u64) -> Result<Answer, CompilerError> {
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

fn work_needed(modules: &[ModuleData]) -> u64 {
    let (mut low, mut high) = (0u64, 1 << 24);
    assert!(
        answer_under(modules, high).is_ok(),
        "a generated program checks within the search range"
    );
    while low < high {
        let middle = low + (high - low) / 2;
        if answer_under(modules, middle).is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[test]
fn the_two_backends_agree_on_programs_nobody_wrote() {
    per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed);
        for case in 0..SAMPLE_CASES {
            let statements = program(&mut rng);
            let (walked, compiled) = both(&assemble(&statements));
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
        }
    });
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_regions_agree_on_generated_programs() {
    assert_native_regions_agree(2);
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

/// `fmt` verifies its output by comparing tokens; this runs it.
#[test]
fn formatting_does_not_change_what_a_program_does() {
    per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x5EED);
        for case in 0..SAMPLE_CASES {
            let source = assemble(&program(&mut rng));
            let formatted = wizc::fmt::format(&source)
                .unwrap_or_else(|found| panic!("seed {seed}, case {case}: {found:?}\n{source}"));
            let before = both(&source).0;
            let after = both(&formatted).0;
            assert_eq!(
                before.0, after.0,
                "seed {seed}, case {case}: formatting changed what it printed\n\
                 --- before\n{source}\n--- after\n{formatted}"
            );
            // Formatting moves code to other lines, so a panic's location is expected to differ.
            assert_eq!(
                first_line(&before.1),
                first_line(&after.1),
                "seed {seed}, case {case}: formatting changed the panic\n\
                 --- before\n{source}\n--- after\n{formatted}"
            );
        }
    });
}

#[test]
#[ignore = "long soak, run by the nightly soak"]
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
            let formatted = wizc::fmt::format(&source)
                .unwrap_or_else(|found| panic!("seed {seed}, case {case}: {found:?}\n{source}"));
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

/// A cancelled request ends in the answer or the typed cancellation and publishes nothing.
#[test]
fn declared_limits_refuse_exactly_and_deterministically_on_generated_programs() {
    per_seed(&SEEDS[..4], |seed| {
        let mut rng = Rng(seed ^ 0x4255_4447_4554);
        let statements = program(&mut rng);
        let source = assemble(&statements);
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.clone()).unwrap(),
        ])
        .unwrap();
        let unbounded = answer_under(&modules, CompilerLimits::V1.work)
            .unwrap_or_else(|error| panic!("seed {seed}: {error}\n{source}"));
        let need = work_needed(&modules);
        assert!(need > 0, "seed {seed}: checking is not free");
        assert!(
            matches!(
                answer_under(&modules, need - 1),
                Err(CompilerError::BudgetExceeded { .. })
            ),
            "seed {seed}: one unit short refuses\n{source}"
        );
        assert_eq!(
            answer_under(&modules, need).as_ref(),
            Ok(&unbounded),
            "seed {seed}: the answer under the need is the unbounded answer\n{source}"
        );
        assert_eq!(
            work_needed(&modules),
            need,
            "seed {seed}: the need is deterministic\n{source}"
        );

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
}
