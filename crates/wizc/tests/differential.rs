//! The two backends, on programs nobody wrote.
//!
//! [tests/vm.rs] checks the differential gate on the corpus and on probes
//! someone thought of, which is exactly the set of combinations someone thought
//! of. This generates well-typed programs instead and holds the same gate over
//! them: byte-identical output, and byte-identical panic text when they trap.
//!
//! Well-typed is the point and the difficulty. Random tokens never check, so
//! they never reach a backend at all; these are built type-first — an expression
//! is generated *for* a type — so every program compiles by construction and the
//! generator never has to guess. Anything that fails to check is a generator
//! bug, and the test says so rather than skipping it.
//!
//! Traps are included rather than avoided. `1 / 0` and `Int.MAX * 2` are where
//! two backends most easily disagree, and a panic is part of a program's
//! meaning ([ADR-0030](../../../docs/decisions/0030-deterministic-simulation.md)).

use wizc::interp::{self, ModuleUnit};
use wizc::project;
use wizc::vm;

/// splitmix64, so a failure reproduces from its seed and nothing else.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Ints,
}

/// An expression of exactly this type. Type-first, so the program compiles by
/// construction rather than by luck.
fn expr(rng: &mut Rng, ty: Ty, depth: usize) -> String {
    // Leaves only, past the bound: the tree has to end somewhere, and a
    // generator with no floor writes programs nothing can hold.
    let leaf = depth == 0;
    match ty {
        Ty::Int => {
            let choice = if leaf { 0 } else { rng.below(9) };
            match choice {
                0 => rng
                    .pick(&[
                        "0",
                        "1",
                        "2",
                        "7",
                        "-3",
                        "100",
                        "-9223372036854775808",
                        "9223372036854775807",
                    ])
                    .to_string(),
                1 => format!(
                    "({} + {})",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                2 => format!(
                    "({} - {})",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                3 => format!(
                    "({} * {})",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                // Division and remainder trap on zero, which is where two
                // backends most easily disagree.
                4 => format!(
                    "({} / {})",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                5 => format!(
                    "({} % {})",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                6 => format!("{}.len()", expr(rng, Ty::Ints, depth - 1)),
                7 => format!(
                    "if {} {{ {} }} else {{ {} }}",
                    expr(rng, Ty::Bool, depth - 1),
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                _ => format!(
                    "{}({}, {})",
                    rng.pick(&["min", "max"]),
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
            }
        }
        Ty::Float => {
            let choice = if leaf { 0 } else { rng.below(5) };
            match choice {
                0 => rng
                    .pick(&["0.0", "1.5", "-2.25", "0.1", "1e10", "-0.0"])
                    .to_string(),
                1 => format!(
                    "({} + {})",
                    expr(rng, Ty::Float, depth - 1),
                    expr(rng, Ty::Float, depth - 1)
                ),
                2 => format!(
                    "({} * {})",
                    expr(rng, Ty::Float, depth - 1),
                    expr(rng, Ty::Float, depth - 1)
                ),
                3 => format!(
                    "({} / {})",
                    expr(rng, Ty::Float, depth - 1),
                    expr(rng, Ty::Float, depth - 1)
                ),
                _ => format!("Float({})", expr(rng, Ty::Int, depth - 1)),
            }
        }
        Ty::Bool => {
            let choice = if leaf { 0 } else { rng.below(6) };
            match choice {
                0 => rng.pick(&["true", "false"]).to_string(),
                1 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Int, depth - 1),
                    rng.pick(&["<", "<=", ">", ">=", "==", "!="]),
                    expr(rng, Ty::Int, depth - 1)
                ),
                2 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Float, depth - 1),
                    rng.pick(&["<", "<=", ">", ">=", "==", "!="]),
                    expr(rng, Ty::Float, depth - 1)
                ),
                3 => format!("!{}", expr(rng, Ty::Bool, depth - 1)),
                4 => format!(
                    "({} && {})",
                    expr(rng, Ty::Bool, depth - 1),
                    expr(rng, Ty::Bool, depth - 1)
                ),
                _ => format!(
                    "({} || {})",
                    expr(rng, Ty::Bool, depth - 1),
                    expr(rng, Ty::Bool, depth - 1)
                ),
            }
        }
        Ty::Str => {
            let choice = if leaf { 0 } else { rng.below(5) };
            match choice {
                0 => format!("\"{}\"", rng.pick(&["a", "", "x y", "\\n", "{{"])),
                1 => format!("\"<{{{}}}>\"", expr(rng, Ty::Int, depth - 1)),
                2 => format!("\"<{{{}}}>\"", expr(rng, Ty::Float, depth - 1)),
                // A hole holding something that takes its own lines everywhere
                // else. A string cannot hold a newline, so these are where the
                // formatter has to find another way to say it — and where it
                // once said something that did not parse.
                3 => format!(
                    "\"<{{match {} {{ 0 => {}, _ => {} }}}}>\"",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                _ => format!(
                    "\"<{{if {} {{ {} }} else {{ {} }}}}>\"",
                    expr(rng, Ty::Bool, depth - 1),
                    expr(rng, Ty::Str, depth - 1),
                    expr(rng, Ty::Str, depth - 1)
                ),
            }
        }
        Ty::Ints => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => "[1, 2, 3]".to_string(),
                1 => format!(
                    "[{}, {}]",
                    expr(rng, Ty::Int, depth - 1),
                    expr(rng, Ty::Int, depth - 1)
                ),
                _ => format!("{}.map(fn(v) {{ v }})", expr(rng, Ty::Ints, depth - 1)),
            }
        }
    }
}

/// A whole program: some statements, each printing one value.
fn program(rng: &mut Rng) -> String {
    let mut out = String::from("fn main() uses io {\n");
    for _ in 0..(1 + rng.below(4)) {
        let ty = [Ty::Int, Ty::Float, Ty::Bool, Ty::Str, Ty::Ints][rng.below(5)];
        out.push_str(&format!("    print(\"{{{}}}\")\n", expr(rng, ty, 3)));
    }
    out.push_str("}\n");
    out
}

/// Runs one program on both backends: `(output, panic)` for each.
fn both(source: &str) -> ((String, String), (String, String)) {
    let source = source.to_string();
    wizc::on_big_stack(move || {
        let modules =
            project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
        for module in &modules {
            let found = module.syntax_diagnostics();
            assert!(
                found.is_empty(),
                "the generator wrote bad syntax: {found:?}"
            );
        }
        let checked = project::check_modules(&modules, 0);
        for tables in &checked.module_tables {
            assert!(
                tables.diagnostics.is_empty(),
                "the generator wrote a program that does not check: {:?}",
                tables.diagnostics
            );
        }
        let units: Vec<ModuleUnit<'_>> = modules
            .iter()
            .map(|m| ModuleUnit {
                name: m.name.clone(),
                path: m.path.clone(),
                source: &m.source,
                ast: &m.lowered.module,
            })
            .collect();

        let args = vec!["main.wzi".to_string()];
        let mut walked = Vec::new();
        let walk_panic = interp::run_main(
            &checked,
            &units,
            args.clone(),
            interp::eval::TEST_SEED,
            &mut walked,
        )
        .err()
        .unwrap_or_default();
        let mut compiled = Vec::new();
        let vm_panic = vm::run_main(
            &checked,
            &units,
            args,
            interp::eval::TEST_SEED,
            &mut compiled,
        )
        .err()
        .unwrap_or_default();
        (
            (String::from_utf8(walked).expect("utf-8"), walk_panic),
            (String::from_utf8(compiled).expect("utf-8"), vm_panic),
        )
    })
}

/// Seeds, not a count: each names a run that can be re-run on its own.
const SEEDS: &[u64] = &[1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233];

#[test]
fn the_two_backends_agree_on_programs_nobody_wrote() {
    let mut trapped = 0;
    let mut ran = 0;
    for &seed in SEEDS {
        let mut rng = Rng(seed);
        for case in 0..30 {
            let source = program(&mut rng);
            let (walked, compiled) = both(&source);
            assert_eq!(
                walked.0, compiled.0,
                "seed {seed}, case {case}: output diverged\n{source}"
            );
            assert_eq!(
                walked.1, compiled.1,
                "seed {seed}, case {case}: panic diverged\n{source}"
            );
            ran += 1;
            if !walked.1.is_empty() {
                trapped += 1;
            }
        }
    }
    // Traps are the interesting half — division by zero and overflow are where
    // two backends most easily disagree — so a run that never reaches one is a
    // run that tested less than it looks like it did.
    assert!(ran >= 300, "only {ran} programs");
    assert!(
        trapped > 10,
        "only {trapped} of {ran} programs trapped: the generator has stopped \
         producing the case worth testing"
    );
}

/// Formatting a generated program does not change what it does.
///
/// `fmt` verifies its own output parses and says the same thing, and "the same
/// thing" is a token comparison. This is the stronger claim: it *runs* the
/// same.
#[test]
fn formatting_does_not_change_what_a_program_does() {
    for &seed in SEEDS {
        let mut rng = Rng(seed ^ 0x5EED);
        for case in 0..20 {
            let source = program(&mut rng);
            let formatted = wizc::fmt::format(&source).unwrap_or_else(|found| {
                panic!(
                    "seed {seed}, case {case}: {:?}\n{source}",
                    found.iter().map(|d| d.code).collect::<Vec<_>>()
                )
            });
            let before = both(&source).0;
            let after = both(&formatted).0;
            assert_eq!(
                before.0, after.0,
                "seed {seed}, case {case}: formatting changed what it printed\n\
                 --- before\n{source}\n--- after\n{formatted}"
            );
            // A panic names where it happened, and formatting moves code to
            // other lines, so the *location* is expected to differ — what must
            // not is which panic it is.
            assert_eq!(
                first_line(&before.1),
                first_line(&after.1),
                "seed {seed}, case {case}: formatting changed the panic\n\
                 --- before\n{source}\n--- after\n{formatted}"
            );
        }
    }
}

/// The panic itself, without the place it happened.
fn first_line(panic: &str) -> &str {
    panic.lines().next().unwrap_or("")
}
