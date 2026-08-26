use wizc::interp::{self, ModuleUnit};
use wizc::project;
use wizc::vm;

type Run = (String, String);

fn both(source: &str) -> (Run, Run) {
    let source = source.to_string();
    wizc::on_big_stack(move || {
        let modules =
            project::with_prelude(vec![project::analyze_source("main", "main.wzi", source)]);
        for module in &modules {
            let diagnostics = module.syntax_diagnostics();
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
        let checked = project::check_modules(&modules, 0);
        for tables in &checked.module_tables {
            let errors: Vec<_> = tables
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
                .collect();
            assert!(errors.is_empty(), "{errors:?}");
        }
        let units: Vec<_> = modules
            .iter()
            .map(|module| ModuleUnit {
                name: module.name.clone(),
                path: module.path.clone(),
                source: &module.source,
                ast: &module.lowered.module,
            })
            .collect();
        let args = vec!["main.wzi".to_string()];
        let seed = interp::eval::TEST_SEED;

        let mut walked = Vec::new();
        let walk_panic = interp::run_main(&checked, &units, args.clone(), seed, &mut walked)
            .err()
            .unwrap_or_default();
        let mut compiled = Vec::new();
        let vm_panic = vm::run_main(&checked, &units, args, seed, &mut compiled)
            .err()
            .unwrap_or_default();

        (
            (String::from_utf8(walked).expect("UTF-8 output"), walk_panic),
            (String::from_utf8(compiled).expect("UTF-8 output"), vm_panic),
        )
    })
}

fn output(source: &str) -> String {
    let (walked, compiled) = both(source);
    assert_eq!(walked, compiled);
    assert!(walked.1.is_empty(), "{}", walked.1);
    walked.0
}

fn traps(source: &str, message: &str, line: usize) {
    let (walked, compiled) = both(source);
    assert_eq!(walked, compiled);
    assert!(walked.0.is_empty());
    assert!(
        walked.1.starts_with(&format!("panic: {message}\n")),
        "{}",
        walked.1
    );
    assert!(
        walked.1.contains(&format!("--> main.wzi:{line}:")),
        "{}",
        walked.1
    );
}

#[test]
fn show_is_shortest_round_trip_text() {
    assert_eq!(
        output(include_str!("fixtures/float/show_round_trips.wzi")),
        "2.0\n\
         0.25\n\
         1e300\n\
         -0.0\n\
         5e-324\n\
         1.7976931348623157e308\n\
         0.30000000000000004\n\
         9007199254740992.0\n"
    );
}

#[test]
fn parse_float_rejects_every_non_finite_spelling_and_overflow() {
    assert_eq!(
        output(include_str!("fixtures/float/parse_float.wzi")),
        "true true true true true\n"
    );
}

#[test]
fn float_arithmetic_traps_before_a_non_finite_value_exists() {
    for (source, message, line) in [
        (
            include_str!("fixtures/float/add_overflow.wzi"),
            "Float overflow in `+`",
            2,
        ),
        (
            include_str!("fixtures/float/sub_overflow.wzi"),
            "Float overflow in `-`",
            2,
        ),
        (
            include_str!("fixtures/float/mul_overflow.wzi"),
            "Float overflow in `*`",
            2,
        ),
        (
            include_str!("fixtures/float/div_overflow.wzi"),
            "Float overflow in `/`",
            2,
        ),
        (
            include_str!("fixtures/float/compound_overflow.wzi"),
            "Float overflow in `*`",
            3,
        ),
        (
            include_str!("fixtures/float/div_zero.wzi"),
            "division by zero",
            2,
        ),
        (
            include_str!("fixtures/float/rem_zero.wzi"),
            "modulo by zero",
            2,
        ),
    ] {
        traps(source, message, line);
    }
}

#[test]
fn sqrt_of_a_negative_float_traps_on_both_backends() {
    traps(
        include_str!("fixtures/float/sqrt_negative.wzi"),
        "sqrt has no real result for -1.0",
        2,
    );
}
