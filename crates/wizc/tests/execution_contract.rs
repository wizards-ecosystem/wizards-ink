use wizc::interp::{self, ExecutionError, ModuleUnit};
use wizc::project::{self, ModuleData};
use wizc::vm;

fn program(sources: &[(&str, &str)]) -> Vec<ModuleData> {
    project::with_prelude(
        sources
            .iter()
            .map(|(name, source)| {
                project::analyze_source(name, &format!("{name}.wzi"), (*source).to_string())
                    .unwrap()
            })
            .collect(),
    )
    .unwrap()
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

#[test]
fn neither_backend_executes_a_program_with_checking_errors() {
    let modules = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/programs/execution_contract/neither_backend_executes_a_program_with_checking_errors-01.wzi"
        ),
    )]);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.has_errors());
    let units = units(&modules);

    let mut walked = Vec::new();
    let walk = interp::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut walked,
    );
    let mut compiled = Vec::new();
    let bytecode = vm::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut compiled,
    );
    assert!(walk.unwrap_err().contains("checking errors"));
    assert!(bytecode.unwrap_err().contains("checking errors"));
    assert!(walked.is_empty() && compiled.is_empty());
    assert!(matches!(
        interp::run_tests(&checked, &units, interp::eval::TEST_SEED, None),
        Err(ExecutionError::CheckingErrors)
    ));
    assert!(matches!(
        vm::run_tests(&checked, &units, interp::eval::TEST_SEED, None),
        Err(ExecutionError::CheckingErrors)
    ));
}

#[test]
fn syntax_errors_are_an_execution_error_even_when_recovery_makes_an_ast() {
    let modules = program(&[(
        "main",
        include_str!(
            "fixtures/embedded/syntax-errors/properties/the_checker_survives_a_program_that_did_not_parse-01.wzi"
        ),
    )]);
    let checked = project::check_modules(&modules, 0).unwrap();
    let units = units(&modules);
    assert!(matches!(
        vm::compile(&checked, &units),
        Err(ExecutionError::SyntaxErrors { .. })
    ));
}

#[test]
fn a_missing_or_reordered_unit_is_refused_before_compilation() {
    let modules = program(&[
        (
            "main",
            include_str!("fixtures/embedded/programs/execution_contract/empty_main-01.wzi"),
        ),
        (
            "helper",
            include_str!(
                "fixtures/embedded/programs/execution_contract/a_missing_or_reordered_unit_is_refused_before_compilation-01.wzi"
            ),
        ),
    ]);
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let mut units = units(&modules);

    assert!(matches!(
        vm::compile(&checked, &units[..units.len() - 1]),
        Err(ExecutionError::UnitCount { .. })
    ));
    units.swap(0, 1);
    assert!(matches!(
        vm::compile(&checked, &units),
        Err(ExecutionError::UnitMismatch { index: 0, .. })
    ));
}

#[test]
fn source_text_and_recovered_ast_are_both_exact() {
    let source = include_str!("fixtures/embedded/programs/execution_contract/empty_main-01.wzi");
    let mut modules = program(&[("main", source)]);
    let checked = project::check_modules(&modules, 0).unwrap();

    modules[0].source.push_str("// edited after checking\n");
    assert!(matches!(
        vm::compile(&checked, &units(&modules)),
        Err(ExecutionError::UnitMismatch { index: 0, .. })
    ));

    let replacement = program(&[("main", source)]);
    let mut foreign_units = units(&modules);
    foreign_units[0].source = source;
    foreign_units[0].ast = replacement[0].ast();
    assert!(matches!(
        vm::compile(&checked, &foreign_units),
        Err(ExecutionError::UnitMismatch { index: 0, .. })
    ));
}

#[test]
fn replacing_an_in_place_module_cannot_reuse_its_ast_address() {
    let source = include_str!("fixtures/embedded/programs/execution_contract/empty_main-01.wzi");
    let mut modules = program(&[("main", source)]);
    let checked = project::check_modules(&modules, 0).unwrap();

    let mut replacement = project::analyze_source(
        "main",
        "main.wzi",
        "fn main() uses io { print(\"unchecked\") }".to_string(),
    )
    .unwrap();
    replacement.source = source.to_string();
    modules[0] = replacement;

    assert!(matches!(
        vm::compile(&checked, &units(&modules)),
        Err(ExecutionError::UnitMismatch { index: 0, .. })
    ));
}

#[test]
fn a_raw_ast_check_is_not_an_executable_module_assembly() {
    let module = project::analyze_source(
        "main",
        "main.wzi",
        include_str!("fixtures/embedded/programs/execution_contract/empty_main-01.wzi").to_string(),
    )
    .unwrap();
    let checked = wizc::check::check_program(&[("main".to_string(), module.ast())], 0).unwrap();
    let units = [ModuleUnit::unbound(
        module.name.clone(),
        module.path.clone(),
        &module.source,
        module.ast(),
    )];
    assert!(matches!(
        vm::compile(&checked, &units),
        Err(ExecutionError::NotAssembled)
    ));
}

#[test]
fn an_invalid_entry_index_is_a_diagnostic_not_an_index_panic() {
    let modules = program(&[(
        "main",
        include_str!("fixtures/embedded/programs/execution_contract/empty_main-01.wzi"),
    )]);
    let checked = project::check_modules(&modules, usize::MAX).unwrap();
    assert!(checked.module_tables().iter().any(|tables| {
        tables
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "invalid-entry-module")
    }));
    assert!(matches!(
        vm::compile(&checked, &units(&modules)),
        Err(ExecutionError::CheckingErrors)
    ));
}

#[test]
fn bytecode_can_only_run_with_the_check_that_produced_it() {
    let source = include_str!("fixtures/embedded/programs/execution_contract/empty_main-01.wzi");
    let first_modules = program(&[("main", source)]);
    let first = project::check_modules(&first_modules, 0).unwrap();
    let first_units = units(&first_modules);
    let bytecode = vm::compile(&first, &first_units).expect("first program compiles");

    let second_modules = program(&[("main", source)]);
    let second = project::check_modules(&second_modules, 0).unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = wizc::runtime::ProductionDriver::new(
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    assert!(matches!(
        vm::Vm::new(&bytecode, &second, &mut driver),
        Err(ExecutionError::ProgramMismatch)
    ));

    #[cfg(not(target_family = "wasm"))]
    {
        let native = wizc::native::NativeProgram::compile(&bytecode)
            .expect("first bytecode compiles natively");
        let second_units = units(&second_modules);
        let second_bytecode = vm::compile(&second, &second_units).expect("second program compiles");
        assert!(matches!(
            vm::Vm::new_native(&second_bytecode, &second, &mut driver, &native),
            Err(ExecutionError::ProgramMismatch)
        ));
    }
}
