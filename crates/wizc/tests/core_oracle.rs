#[path = "core_oracle/captures.rs"]
mod captures;
#[path = "core_oracle/cleanup.rs"]
mod cleanup;
mod core_reference;
#[path = "core_oracle/observations.rs"]
mod observations;
#[path = "core_oracle/suspension.rs"]
mod suspension;

use std::collections::BTreeSet;

use wizc::{interp, project, vm};

use core_reference::calls::{self, Arg, Expr, Program, Stmt, Taken};
use core_reference::loops::Loop;
use core_reference::{Case, ReturnKind};

const TEMPLATE: &str = include_str!("fixtures/embedded/templates/core_oracle/program-01.wzi");

#[derive(Clone, Copy, Debug)]
enum Spelling {
    Operators,
    Conditional,
}

fn render(case: &Case, spelling: Spelling) -> String {
    let [a, b, c] = case.booleans;
    let guard = match spelling {
        Spelling::Operators => {
            format!("(note_bool(4, {a}) && note_bool(5, {b})) || note_bool(6, {c})")
        }
        Spelling::Conditional => format!(
            "if if note_bool(4, {a}) {{ note_bool(5, {b}) }} else {{ false }} {{ true }} else {{ note_bool(6, {c}) }}"
        ),
    };
    let replacements = [
        ("@L0@", case.initial[0][0].to_string()),
        ("@L1@", case.initial[0][1].to_string()),
        ("@R0@", case.initial[1][0].to_string()),
        ("@R1@", case.initial[1][1].to_string()),
        ("@A@", case.arguments[0].to_string()),
        ("@B@", case.arguments[1].to_string()),
        ("@GUARD@", guard),
        ("@MODE@", case.return_kind.mode().to_string()),
        ("@LEFT_INDEX@", case.indices[0].to_string()),
        ("@RIGHT_INDEX@", case.indices[1].to_string()),
    ];
    let mut source = TEMPLATE.to_owned();
    for (marker, value) in replacements {
        assert_eq!(source.matches(marker).count(), 1, "{marker}");
        source = source.replace(marker, &value);
    }
    assert!(!source.contains('@'));
    source
}

fn execute(source: &str) -> [String; 2] {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "oracle program syntax: {:?}\n{source}",
            module.syntax_diagnostics()
        );
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    for table in checked.module_tables() {
        assert!(
            table.diagnostics.is_empty(),
            "oracle program diagnostics: {:?}\n{source}",
            table.diagnostics
        );
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut walked = Vec::new();
    let mut compiled = Vec::new();
    let arguments = vec!["main.wzi".to_owned()];
    let tree_result = interp::run_main(
        &checked,
        &units,
        arguments.clone(),
        interp::eval::TEST_SEED,
        &mut walked,
    );
    let vm_result = vm::run_main(
        &checked,
        &units,
        arguments,
        interp::eval::TEST_SEED,
        &mut compiled,
    );
    assert!(
        tree_result.is_ok() && vm_result.is_ok(),
        "ordinary oracle program must return: tree={tree_result:?}, VM={vm_result:?}\n{source}"
    );
    [
        String::from_utf8(walked).expect("UTF-8 tree output"),
        String::from_utf8(compiled).expect("UTF-8 VM output"),
    ]
}

fn retain(rows: &[serde_json::Value]) {
    if let Some(path) = std::env::var_os("WIZZY_CORE_ORACLE_CAPTURE") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(rows).expect("oracle evidence JSON"),
        )
        .expect("retain oracle evidence");
    }
}

/// A generated program in Wizzy, the function at index `k` named `fk`.
fn render_program(program: &Program) -> String {
    let mut out = String::new();
    for (index, function) in program.functions.iter().enumerate() {
        let params: Vec<String> = function
            .params
            .iter()
            .map(|param| {
                let mode = if param.inout { "inout " } else { "" };
                format!("{}: {mode}Int", param.name)
            })
            .collect();
        line(
            &mut out,
            0,
            &format!("fn f{index}({}) -> Int uses io {{", params.join(", ")),
        );
        statements(&mut out, 1, &function.body);
        line(&mut out, 1, &expr(&function.result));
        line(&mut out, 0, "}");
        out.push('\n');
    }
    line(&mut out, 0, "fn main() uses io {");
    statements(&mut out, 1, &program.main);
    line(&mut out, 0, "}");
    out
}

fn line(out: &mut String, depth: usize, text: &str) {
    out.push_str(&"    ".repeat(depth));
    out.push_str(text);
    out.push('\n');
}

fn statements(out: &mut String, depth: usize, body: &[Stmt]) {
    for statement in body {
        match statement {
            Stmt::Let(name, value) => line(out, depth, &format!("let {name} = {}", expr(value))),
            Stmt::Var(name, value) => line(out, depth, &format!("var {name} = {}", expr(value))),
            Stmt::Assign(name, value) => line(out, depth, &format!("{name} = {}", expr(value))),
            Stmt::AddAssign(name, value) => {
                line(out, depth, &format!("{name} += {}", expr(value)));
            }
            Stmt::Print(label, value) => {
                line(
                    out,
                    depth,
                    &format!("print(\"{label}:{{{}}}\")", expr(value)),
                );
            }
            Stmt::If(test, yes, no) => {
                line(out, depth, &format!("if {} {{", expr(test)));
                statements(out, depth + 1, yes);
                if !no.is_empty() {
                    line(out, depth, "} else {");
                    statements(out, depth + 1, no);
                }
                line(out, depth, "}");
            }
            Stmt::Loop(Loop::For {
                index,
                start,
                end,
                body,
            }) => {
                line(
                    out,
                    depth,
                    &format!("for {index} in {}..{} {{", operand(start), operand(end)),
                );
                statements(out, depth + 1, body);
                line(out, depth, "}");
            }
            Stmt::Loop(Loop::While { test, body }) => {
                line(out, depth, &format!("while {} {{", expr(test)));
                statements(out, depth + 1, body);
                line(out, depth, "}");
            }
            Stmt::Break => line(out, depth, "break"),
            Stmt::Continue => line(out, depth, "continue"),
            Stmt::Return(value) => line(out, depth, &format!("return {}", expr(value))),
        }
    }
}

fn expr(value: &Expr) -> String {
    match value {
        Expr::Int(value) => value.to_string(),
        Expr::Local(name) => name.clone(),
        Expr::Add(left, right) => format!("{} + {}", operand(left), operand(right)),
        Expr::Sub(left, right) => format!("{} - {}", operand(left), operand(right)),
        Expr::Less(left, right) => format!("{} < {}", operand(left), operand(right)),
        Expr::Equal(left, right) => format!("{} == {}", operand(left), operand(right)),
        Expr::Call(callee, arguments) => {
            let arguments: Vec<String> = arguments
                .iter()
                .map(|argument| match argument {
                    Arg::Value(value) => expr(value),
                    Arg::Place(place) => format!("&{place}"),
                })
                .collect();
            format!("f{callee}({})", arguments.join(", "))
        }
    }
}

/// `value` where it is an operand: parenthesized when it is itself an
/// operation.
fn operand(value: &Expr) -> String {
    match value {
        Expr::Add(..) | Expr::Sub(..) | Expr::Less(..) | Expr::Equal(..) => {
            format!("({})", expr(value))
        }
        Expr::Int(_) | Expr::Local(_) | Expr::Call(..) => expr(value),
    }
}

/// What `main` prints with native regions, how many of the generated functions
/// hold a region native code can enter, and how many regions the run started.
#[cfg(not(target_family = "wasm"))]
fn execute_natively(source: &str) -> (String, usize, u64) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("the oracle program compiles");
    let native = wizc::native::NativeProgram::compile(&program).expect("native lowering");
    let generated = |name: &str| {
        name.strip_prefix('f')
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
    };
    let holding = program
        .bodies()
        .iter()
        .enumerate()
        .filter(|(_, body)| generated(&body.name))
        .filter(|(index, body)| {
            let id = vm::code::BodyId(*index as u32);
            (0..body.code.len()).any(|pc| native.supports_region(id, pc))
        })
        .count();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    wizc::native::reset_transitions();
    let outcome = {
        let mut driver = wizc::runtime::ProductionDriver::new(
            vec!["main.wzi".to_owned()],
            interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let launch = wizc::authority::Launch::unflagged(&checked);
        vm::run_main_on(
            &checked,
            &units,
            &launch,
            &mut driver,
            wizc::execution::ExecutionProfile::default(),
            Some(vm::NativeTier {
                program: &program,
                native: &native,
            }),
        )
    };
    let starts = wizc::native::transitions().region_starts;
    assert!(
        outcome.failure.is_none(),
        "native run failed: {:?}\n{source}",
        outcome.failure
    );
    (
        String::from_utf8(stdout).expect("UTF-8 native output"),
        holding,
        starts,
    )
}

#[test]
fn literal_and_empty_block_unit_values_have_the_same_cross_backend_equality() {
    for run in observations::sequential(include_str!("fixtures/g023/native-translation.wzi"), 32) {
        assert_eq!(run.observation.stdout, "true\n", "{:?}", run.backend);
        assert!(run.observation.failure.is_none());
    }
}

#[test]
fn ordinary_calls_match_an_independent_core_reference() {
    let mut rows = Vec::new();
    for case in core_reference::cases() {
        let expected = core_reference::evaluate(&case);
        let expected_output = expected.output();
        for spelling in [Spelling::Operators, Spelling::Conditional] {
            let source = render(&case, spelling);
            let observed = execute(&source);
            rows.push(serde_json::json!({
                "seed": case.seed,
                "booleans": case.booleans,
                "returnKind": format!("{:?}", case.return_kind),
                "indices": case.indices,
                "arguments": case.arguments,
                "initial": case.initial,
                "spelling": format!("{spelling:?}"),
                "source": source,
                "expected": {"output": expected_output, "events": expected.events, "packed": expected.packed, "guard": expected.guard, "returned": expected.returned, "store": expected.store, "copy": expected.copy},
                "tree": observed[0],
                "vm": observed[1],
            }));
            if observed.iter().any(|output| output != &expected_output) {
                retain(&rows);
                panic!(
                    "Core oracle mismatch: {case:?}, {spelling:?}\n{source}\nexpected: {expected_output:?}\ntree: {:?}\nVM: {:?}",
                    observed[0], observed[1]
                );
            }
        }
    }
    assert_eq!(rows.len(), 96);
    retain(&rows);
}

#[test]
fn the_case_population_covers_each_contract_boundary() {
    let cases = core_reference::cases();
    assert_eq!(cases.len(), 48);
    let combinations: BTreeSet<_> = cases
        .iter()
        .map(|case| (case.booleans, case.return_kind, case.indices))
        .collect();
    assert_eq!(combinations.len(), 48);
    assert_eq!(
        cases
            .iter()
            .map(|case| case.booleans)
            .collect::<BTreeSet<_>>()
            .len(),
        8
    );
    for kind in [ReturnKind::Tail, ReturnKind::EarlyOk, ReturnKind::EarlyErr] {
        assert_eq!(
            cases.iter().filter(|case| case.return_kind == kind).count(),
            16
        );
    }
    for indices in [[0, 1], [1, 0]] {
        assert_eq!(
            cases.iter().filter(|case| case.indices == indices).count(),
            24
        );
    }
    let expectations: Vec<_> = cases.iter().map(core_reference::evaluate).collect();
    assert_eq!(
        expectations
            .iter()
            .filter(|expected| expected.events.contains(&5))
            .count(),
        24
    );
    assert_eq!(
        expectations
            .iter()
            .filter(|expected| expected.events.contains(&6))
            .count(),
        36
    );
}

#[test]
fn loops_and_calls_between_generated_functions_match_an_independent_core_reference() {
    for seed in 0..calls::PROGRAMS {
        let program = calls::program(seed);
        let expected = calls::evaluate(&program).output;
        let source = render_program(&program);
        let [tree, vm] = execute(&source);
        assert!(
            tree == expected && vm == expected,
            "seed {seed}: a backend disagrees with the Core reference\n{source}\n\
             expected: {expected:?}\ntree walker: {tree:?}\nVM: {vm:?}"
        );
    }
}

#[test]
fn the_loop_and_call_population_reaches_each_transition() {
    let taken: Vec<Taken> = (0..calls::PROGRAMS)
        .map(|seed| calls::evaluate(&calls::program(seed)).taken)
        .collect();
    let total = |field: fn(&Taken) -> usize| taken.iter().map(field).sum::<usize>();
    let calls = total(|taken| taken.calls);
    let writebacks = total(|taken| taken.writebacks);
    let place_reads = total(|taken| taken.place_reads);
    let passes = total(|taken| taken.passes);
    let empty = total(|taken| taken.empty_loops);
    let breaks = total(|taken| taken.breaks);
    let continues = total(|taken| taken.continues);
    let returns = total(|taken| taken.loop_returns);
    let deepest = taken.iter().map(|taken| taken.deepest).max().unwrap_or(0);
    // Half of each count the 96 programs reached when this test was written.
    assert!(
        calls >= 849
            && writebacks >= 68
            && place_reads >= 9
            && passes >= 190
            && empty >= 36
            && breaks >= 14
            && continues >= 16
            && returns >= 22
            && deepest >= 4,
        "{calls} calls, {writebacks} writebacks, {place_reads} place reads, {passes} passes, {empty} empty loops, \
         {breaks} breaks, {continues} continues, {returns} returns from a loop, \
         {deepest} calls deep"
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn loops_and_calls_between_generated_functions_match_the_core_reference_natively() {
    let (mut holding, mut starts, mut started) = (0, 0, 0);
    for seed in 0..calls::PROGRAMS {
        let program = calls::program(seed);
        let expected = calls::evaluate(&program).output;
        let source = render_program(&program);
        let (observed, regions, region_starts) = execute_natively(&source);
        assert_eq!(
            observed, expected,
            "seed {seed}: native execution disagrees with the Core reference\n{source}"
        );
        holding += regions;
        starts += region_starts;
        started += usize::from(region_starts > 0);
    }
    // Half of what the 96 programs reached when this test was written: 53 generated
    // functions holding a native region, and runs starting one 67 times in 32 programs.
    assert!(
        holding >= 26 && starts >= 33 && started >= 16,
        "{holding} generated functions hold a native region; runs started one {starts} \
         times, in {started} programs"
    );
}
