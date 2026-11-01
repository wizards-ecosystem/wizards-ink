use wizc::interp;
use wizc::project;
use wizc::vm;
use wizc::vm::code::{Callee, Op};

fn both(source: &str) -> ((String, String), (String, String)) {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        for module in &modules {
            let diagnostics = module.syntax_diagnostics();
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            let errors: Vec<_> = tables
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
                .collect();
            assert!(errors.is_empty(), "{errors:?}");
        }
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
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
    .join()
    .expect("the compiler thread finishes")
}

fn output(source: &str) -> String {
    let (walked, compiled) = both(source);
    assert_eq!(walked, compiled);
    assert!(walked.1.is_empty(), "{}", walked.1);
    walked.0
}

fn main_range_constructions(source: &str) -> usize {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            let errors: Vec<_> = tables
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
                .collect();
            assert!(errors.is_empty(), "{errors:?}");
        }
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let range = checked.world().range;
        let main = checked.main_fn().expect("main");
        let program = vm::compile(&checked, &units).expect("program is executable");
        let body = program.fn_body(main).expect("compiled function body");
        program
            .body(body)
            .code
            .iter()
            .filter(|op| matches!(op, Op::Call(_, Callee::Struct(id), ..) if *id == range))
            .count()
    })
    .join()
    .expect("the compiler thread finishes")
}

#[test]
fn range_is_an_ordinary_structural_value() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/range/range_is_an_ordinary_structural_value-01.wzi"
        )),
        "1 4 false\n\
         1:4:false\n\
         Range(start: 1, end: 4, inclusive: false)\n\
         true true\n\
         first default\n\
         4 6 true Range(start: 1, end: 4, inclusive: false)\n"
    );
}

#[test]
fn literal_and_stored_range_loops_share_all_boundaries() {
    assert_eq!(
        output(include_str!(
            "fixtures/embedded/programs/range/literal_and_stored_range_loops_share_all_boundaries-01.wzi"
        )),
        "3 4 0 0 0 1 1 3\n"
    );
}

#[test]
fn a_literal_range_loop_does_not_construct_a_range_value() {
    let literal = include_str!(
        "fixtures/embedded/programs/range/a_literal_range_loop_does_not_construct_a_range_value-01.wzi"
    );
    assert_eq!(main_range_constructions(literal), 0);

    let value = include_str!(
        "fixtures/embedded/programs/range/range_is_an_ordinary_structural_value-01.wzi"
    );
    assert!(main_range_constructions(value) > 0);
}
