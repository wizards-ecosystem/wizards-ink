use wizc::interp::ModuleUnit;
use wizc::project;
use wizrt_target_witness::BufferPlatform;

const PORTABLE: &str = include_str!(
    "../../wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
);

#[test]
fn allocation_only_adapter_runs_the_compiler_fixture() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", PORTABLE.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();

    let mut expected = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        Vec::new(),
        wizc::interp::eval::TEST_SEED,
        &mut expected,
    )
    .unwrap();

    let bytes = wizc::artifact::build(&checked, &units).unwrap();
    let mut target = BufferPlatform::default();
    wizrt::run(&bytes, &mut target).unwrap();
    assert_eq!(target.stdout().as_bytes(), expected);
    assert_eq!(target.stdout(), "portable\n");
    assert_eq!(target.stderr(), "");
}
