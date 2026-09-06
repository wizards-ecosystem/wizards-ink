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

use wizc::RootDatabase;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};
use wizc::interp::{self, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::span::Span;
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
    /// The two declared types every generated program carries, so the
    /// generator never has to invent a name: a struct with a field of each
    /// interesting kind, and an enum with an empty variant and two payloads.
    Rec,
    Tag,
}

/// The declarations every program starts with.
const PRELUDE: &str = include_str!("fixtures/embedded/programs/differential/below-01.wzi");

/// An expression of exactly this type. Type-first, so the program compiles by
/// construction rather than by luck.
fn expr(rng: &mut Rng, ty: Ty, depth: usize, scope: &Scope) -> String {
    // A name already in scope, sometimes, when one of the right type exists.
    // Reading a binding is the whole reason to have written it.
    let of_type: Vec<&String> = scope
        .iter()
        .filter(|(_, held)| *held == ty)
        .map(|(name, _)| name)
        .collect();
    if !of_type.is_empty() && rng.below(3) == 0 {
        return of_type[rng.below(of_type.len())].clone();
    }
    // Leaves only, past the bound: the tree has to end somewhere, and a
    // generator with no floor writes programs nothing can hold.
    let leaf = depth == 0;
    match ty {
        Ty::Int => {
            let choice = if leaf { 0 } else { rng.below(14) };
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
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                2 => format!(
                    "({} - {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                3 => format!(
                    "({} * {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                // Division and remainder trap on zero, which is where two
                // backends most easily disagree.
                4 => format!(
                    "({} / {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                5 => format!(
                    "({} % {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                6 => format!("{}.len()", expr(rng, Ty::Ints, depth - 1, scope)),
                // A field, and a match over every variant: the two ways an Int
                // comes out of a declared type.
                9 => format!("{}.a", expr(rng, Ty::Rec, depth - 1, scope)),
                // A call to a function written in Wizzy, and one taking a
                // closure, which is the position `check::escape` decides
                // about. `apply` only calls its parameter, so the closure is
                // non-escaping and may capture.
                11 => format!("twice({})", expr(rng, Ty::Int, depth - 1, scope)),
                12 => format!(
                    "apply({}, fn(n) {{ n + {} }})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                // The same call the other way round: `a.f(b)` *is* `f(a, b)`,
                // so both spellings have to reach the same code. Parenthesised,
                // because postfix binds tighter than a prefix `-`: `-1.twice()`
                // is `-(1.twice())`, which puts a negative literal's magnitude
                // out of range.
                13 => format!("({}).twice()", expr(rng, Ty::Int, depth - 1, scope)),
                10 => format!(
                    "match {} {{ E.Zero => {}, E.One(x) => x, E.Two(x, _) => x }}",
                    expr(rng, Ty::Tag, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                7 => format!(
                    "if {} {{ {} }} else {{ {} }}",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                _ => format!(
                    "{}({}, {})",
                    rng.pick(&["min", "max"]),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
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
                    expr(rng, Ty::Float, depth - 1, scope),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                2 => format!(
                    "({} * {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                3 => format!(
                    "({} / {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                _ => format!("Float({})", expr(rng, Ty::Int, depth - 1, scope)),
            }
        }
        Ty::Bool => {
            let choice = if leaf { 0 } else { rng.below(9) };
            match choice {
                0 => rng.pick(&["true", "false"]).to_string(),
                1 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    rng.pick(&["<", "<=", ">", ">=", "==", "!="]),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                2 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Float, depth - 1, scope),
                    rng.pick(&["<", "<=", ">", ">=", "==", "!="]),
                    expr(rng, Ty::Float, depth - 1, scope)
                ),
                3 => format!("!{}", expr(rng, Ty::Bool, depth - 1, scope)),
                4 => format!(
                    "({} && {})",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Bool, depth - 1, scope)
                ),
                5 => format!(
                    "({} || {})",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Bool, depth - 1, scope)
                ),
                6 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Rec, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Rec, depth - 1, scope)
                ),
                7 => format!(
                    "({} {} {})",
                    expr(rng, Ty::Tag, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Tag, depth - 1, scope)
                ),
                _ => format!(
                    "({} {} {})",
                    expr(rng, Ty::Ints, depth - 1, scope),
                    rng.pick(&["==", "!="]),
                    expr(rng, Ty::Ints, depth - 1, scope)
                ),
            }
        }
        Ty::Str => {
            let choice = if leaf { 0 } else { rng.below(7) };
            match choice {
                0 => format!("\"{}\"", rng.pick(&["a", "", "x y", "\\n", "{{"])),
                1 => format!("\"<{{{}}}>\"", expr(rng, Ty::Int, depth - 1, scope)),
                2 => format!("\"<{{{}}}>\"", expr(rng, Ty::Float, depth - 1, scope)),
                // A hole holding something that takes its own lines everywhere
                // else. A string cannot hold a newline, so these are where the
                // formatter has to find another way to say it, and where it
                // once said something that did not parse.
                3 => format!(
                    "\"<{{match {} {{ 0 => {}, _ => {} }}}}>\"",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                4 => format!("label({})", expr(rng, Ty::Rec, depth - 1, scope)),
                // Rendering a declared value is what `render_debug` is for, and
                // the two backends share it, so what this catches is a
                // disagreement about the value that reaches it.
                5 => format!(
                    "\"<{{{}}}|{{{}}}>\"",
                    expr(rng, Ty::Rec, depth - 1, scope),
                    expr(rng, Ty::Tag, depth - 1, scope)
                ),
                _ => format!(
                    "\"<{{if {} {{ {} }} else {{ {} }}}}>\"",
                    expr(rng, Ty::Bool, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope)
                ),
            }
        }
        Ty::Rec => {
            if leaf {
                return "P(a: 1, b: \"p\")".to_string();
            }
            format!(
                "P(a: {}, b: {})",
                expr(rng, Ty::Int, depth - 1, scope),
                expr(rng, Ty::Str, depth - 1, scope)
            )
        }
        Ty::Tag => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => "E.Zero".to_string(),
                1 => format!("E.One({})", expr(rng, Ty::Int, depth - 1, scope)),
                _ => format!(
                    "E.Two({}, {})",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Str, depth - 1, scope)
                ),
            }
        }
        Ty::Ints => {
            let choice = if leaf { 0 } else { rng.below(3) };
            match choice {
                0 => "[1, 2, 3]".to_string(),
                1 => format!(
                    "[{}, {}]",
                    expr(rng, Ty::Int, depth - 1, scope),
                    expr(rng, Ty::Int, depth - 1, scope)
                ),
                _ => format!(
                    "{}.map(fn(v) {{ v }})",
                    expr(rng, Ty::Ints, depth - 1, scope)
                ),
            }
        }
    }
}

/// Names in scope, and what each holds. A generator that writes a name it did
/// not bind writes a program that does not check, and this one is not allowed
/// to do that.
type Scope = Vec<(String, Ty)>;

/// One statement per `push`, which is how the generator already writes them:
/// a `for` or an `if` arrives as one multi-line piece, and that piece is the
/// unit the shrinker may keep or drop.
struct Statements(Vec<String>);

impl Statements {
    fn push(&mut self, statement: &str) {
        self.0.push(statement.to_string());
    }
}

/// A program from statements: the declarations every one of them shares, and a
/// `main` holding these.
fn assemble(statements: &[String]) -> String {
    let mut out = String::from(PRELUDE);
    out.push_str(include_str!(
        "fixtures/embedded/templates/differential/assemble-01.wzi"
    ));
    for statement in statements {
        out.push_str(statement);
    }
    out.push_str("}\n");
    out
}

/// The body of `main`, one statement per element.
///
/// A list rather than a string because that is what the shrinker takes apart:
/// a failure that arrives as a whole program is a puzzle, and the same failure
/// with everything irrelevant deleted is a bug report.
fn program(rng: &mut Rng) -> Vec<String> {
    let mut out = Statements(Vec::new());
    let mut scope: Scope = Vec::new();
    for _ in 0..(2 + rng.below(5)) {
        match rng.below(8) {
            // A binding, which later statements may read.
            0 | 1 => {
                let ty = ANY[rng.below(ANY.len())];
                let name = format!("v{}", scope.len());
                out.push(&format!(
                    include_str!("fixtures/embedded/templates/differential/program-01.wzi"),
                    expr(rng, ty, 2, &scope),
                    name = name
                ));
                scope.push((name, ty));
            }
            // A counted loop accumulating into a `var`, which is the shape
            // both backends compile most differently.
            2 => {
                let name = format!("v{}", scope.len());
                let bound = rng.below(4);
                out.push(&format!(
                    include_str!("fixtures/embedded/templates/differential/program-02.wzi"),
                    expr(rng, Ty::Int, 1, &scope),
                    name = name,
                    bound = bound
                ));
                scope.push((name, Ty::Int));
            }
            // An `inout` call: `f(&x)` moves `x` out of its place, runs, and
            // writes the result back, so nothing else in the call may touch it.
            // The place is a name nothing has bound yet, and the argument is
            // generated before it enters scope, so the exclusivity rule holds
            // by construction rather than by filtering afterwards.
            5 => {
                let name = format!("v{}", scope.len());
                out.push(&format!(
                    include_str!("fixtures/embedded/templates/differential/program-03.wzi"),
                    expr(rng, Ty::Int, 1, &scope),
                    expr(rng, Ty::Int, 1, &scope),
                    name = name
                ));
                scope.push((name, Ty::Int));
            }
            // A copy, mutated, with both printed. Value semantics is the
            // language's central promise (a mutation is never visible through
            // another variable) and it is where an ownership-threading VM and
            // a tree-walker most easily part company: one may reuse a buffer in
            // place where the other copies.
            4 => {
                let original = format!("v{}", scope.len());
                let copy = format!("v{}", scope.len() + 1);
                out.push(&format!(
                    include_str!("fixtures/embedded/templates/differential/program-04.wzi"),
                    expr(rng, Ty::Rec, 2, &scope),
                    expr(rng, Ty::Int, 1, &scope),
                    original = original,
                    copy = copy
                ));
                scope.push((original, Ty::Rec));
                scope.push((copy, Ty::Rec));
            }
            // An `if` statement, so a branch that is not taken is compiled
            // and not run.
            3 => {
                out.push(&format!(
                    "    if {} {{\n        print({})\n    }} else {{\n        print({})\n    }}\n",
                    expr(rng, Ty::Bool, 2, &scope),
                    expr(rng, Ty::Str, 2, &scope),
                    expr(rng, Ty::Str, 2, &scope)
                ));
            }
            _ => {
                let ty = ANY[rng.below(ANY.len())];
                out.push(&format!(
                    "    print(\"{{{}}}\")\n",
                    expr(rng, ty, 3, &scope)
                ));
            }
        }
    }
    // Always print something, so a program that only binds still says so.
    let ty = ANY[rng.below(ANY.len())];
    out.push(&format!(
        "    print(\"{{{}}}\")\n",
        expr(rng, ty, 3, &scope)
    ));
    out.0
}

const ANY: &[Ty] = &[
    Ty::Int,
    Ty::Float,
    Ty::Bool,
    Ty::Str,
    Ty::Ints,
    Ty::Rec,
    Ty::Tag,
];

/// What one program did on each backend: `(output, panic)`.
type Ran = ((String, String), (String, String));

#[cfg(not(target_family = "wasm"))]
type NativeObserved = (String, String, String);

#[cfg(not(target_family = "wasm"))]
type NativeRan = (NativeObserved, NativeObserved);

/// Runs one program on both backends, or says why it never ran.
///
/// Fallible because the shrinker asks about programs the generator did not
/// write: deleting a statement can leave a name unbound, and a candidate that
/// no longer compiles is one the shrinker must reject rather than one the test
/// should die on.
fn outcome(source: &str) -> Result<Ran, String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        for module in &modules {
            let found = module.syntax_diagnostics();
            if !found.is_empty() {
                return Err(format!("bad syntax: {found:?}"));
            }
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            // Errors only. A warning says the program is unfinished, not that
            // it does not check, and a generator that binds a name it then
            // chooses not to read has written an unfinished program, which
            // still runs and is still worth running on both backends.
            let refused: Vec<&wizc::diagnostics::Diagnostic> = tables
                .diagnostics
                .iter()
                .filter(|d| d.severity == wizc::diagnostics::Severity::Error)
                .collect();
            if !refused.is_empty() {
                return Err(format!("does not check: {refused:?}"));
            }
        }
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();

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
        Ok((
            (String::from_utf8(walked).expect("utf-8"), walk_panic),
            (String::from_utf8(compiled).expect("utf-8"), vm_panic),
        ))
    })
    .join()
    .expect("the compiler thread finishes")
}

#[cfg(not(target_family = "wasm"))]
fn native_outcome(source: &str) -> Result<NativeRan, String> {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        for module in &modules {
            let found = module.syntax_diagnostics();
            if !found.is_empty() {
                return Err(format!("bad syntax: {found:?}"));
            }
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            let refused: Vec<&wizc::diagnostics::Diagnostic> = tables
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
                .collect();
            if !refused.is_empty() {
                return Err(format!("does not check: {refused:?}"));
            }
        }
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
        let native = wizc::native::NativeProgram::compile(&program)?;
        let twice = program
            .bodies()
            .iter()
            .position(|body| body.name == "twice")
            .map(|index| vm::code::BodyId(index as u32))
            .ok_or_else(|| "generated program has no `twice` body".to_string())?;
        if !native.supports(twice) {
            return Err("generated scalar helper has no complete native lowering".to_string());
        }
        let main = checked
            .main_fn()
            .ok_or_else(|| "generated program has no main".to_string())?;

        let mut outcomes = Vec::new();
        for use_native in [false, true] {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let result = {
                let mut driver = wizc::runtime::ProductionDriver::new(
                    vec!["main.wzi".to_string()],
                    interp::eval::TEST_SEED,
                    &mut stdout,
                    &mut stderr,
                );
                if use_native {
                    let mut machine = vm::Vm::new_native(&program, &checked, &mut driver, &native)
                        .map_err(|error| error.to_string())?;
                    machine.call_named_fn(main)
                } else {
                    let mut machine = vm::Vm::new(&program, &checked, &mut driver)
                        .map_err(|error| error.to_string())?;
                    machine.call_named_fn(main)
                }
            };
            let panic = result
                .err()
                .map(|panic| interp::render_panic(&panic, &units))
                .unwrap_or_default();
            outcomes.push((
                String::from_utf8(stdout).expect("guest stdout is UTF-8"),
                String::from_utf8(stderr).expect("guest stderr is UTF-8"),
                panic,
            ));
        }
        let native = outcomes.pop().expect("native outcome");
        let bytecode = outcomes.pop().expect("bytecode outcome");
        Ok((bytecode, native))
    })
    .join()
    .expect("the compiler thread finishes")
}

/// The same, for a program the generator wrote, where anything but a run is
/// a generator bug and the test says so rather than skipping it.
fn both(source: &str) -> Ran {
    outcome(source).unwrap_or_else(|why| panic!("the generator wrote a program that {why}"))
}

/// The smallest program from these statements that still fails.
fn shrink(statements: &[String], fails: impl Fn(&str) -> bool) -> String {
    assemble(&shrink::smallest(statements, |kept| fails(&assemble(kept))))
}

/// The shrunk program and what it did, ready to print in a failure.
fn report(statements: &[String], seed: u64, case: usize, what: &str) -> String {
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
fn native_report(statements: &[String], seed: u64, case: usize) -> String {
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

/// Seeds, not a count: each names a run that can be re-run on its own.
const SEEDS: &[u64] = &[1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233];

#[test]
fn the_two_backends_agree_on_programs_nobody_wrote() {
    let mut trapped = 0;
    let mut ran = 0;
    for &seed in SEEDS {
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
    }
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
    for &seed in SEEDS {
        let mut rng = Rng(seed ^ 0x4e41_5449_5645);
        for case in 0..cases {
            let mut statements = program(&mut rng);
            statements.push("    print(\"{twice(21)}\")\n".to_string());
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
    }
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
    for &seed in SEEDS {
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
    }
}

/// The panic itself, without the place it happened.
fn first_line(panic: &str) -> &str {
    panic.lines().next().unwrap_or("")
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
    let mut ran = 0;
    let mut trapped = 0;
    for seed in 0..400u64 {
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
    }
    println!("{ran} programs, {trapped} of them trapped");
}

/// The shrinker keeps what fails and drops everything else.
///
/// A shrinker nobody checks is a shrinker that quietly returns its input, and
/// the failure it was supposed to make readable arrives as a whole program
/// anyway.
#[test]
fn a_failure_shrinks_to_the_statement_that_caused_it() {
    let statements: Vec<String> = (0..16)
        .map(|n| {
            format!(
                "    print(\"{}\")\n",
                if n == 11 { "boom" } else { "quiet" }
            )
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
    let mut statements = vec![include_str!("fixtures/embedded/templates/differential/shrinking_will_not_break_the_program_it_is_shrinking-01.wzi").to_string()];
    for n in 0..8 {
        statements.push(format!("    print(\"{n}\")\n"));
    }
    statements.push("    print(\"{v0}\")\n".to_string());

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
    request.try_publish()?;
    Ok(checked
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .map(|diagnostic| (diagnostic.code, diagnostic.span, diagnostic.message.clone()))
        .collect())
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
    let mut measured = 0;
    for &seed in SEEDS {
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
            Ok(_) => assert!(request.try_publish().is_ok() || signalled),
            Err(CompilerError::Cancelled) => {
                assert!(signalled, "seed {seed}: only a signal cancels");
                assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
            }
            Err(other) => panic!("seed {seed}: a cancellation race ended in {other:?}"),
        }
        measured += 1;
    }
    assert_eq!(measured, SEEDS.len());
}
