use wizc::execution::ExecutionProfile;
use wizc::project;
use wizc::runtime::{RuntimeDriver, SimulationDriver};
use wizc::vm::{self, Vm};

#[test]
fn coverage_preserves_execution_and_counts_actual_branch_edges() {
    let source = include_str!("fixtures/embedded/programs/coverage/branch_sites.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables()[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let mut plain = SimulationDriver::new(47);
    let mut observed = SimulationDriver::new(47);
    Vm::new(&program, &checked, &mut plain)
        .unwrap()
        .call_test(0)
        .unwrap();
    let report = {
        let mut machine = Vm::new(&program, &checked, &mut observed).unwrap();
        machine.enable_coverage().unwrap();
        machine.call_test(0).unwrap();
        machine.take_coverage(&units).unwrap().unwrap()
    };
    plain.finish();
    observed.finish();
    assert_eq!(plain.recording(), observed.recording());
    assert_eq!(plain.stdout, observed.stdout);
    assert!(
        report
            .sites
            .iter()
            .any(|site| site.branch && site.counts.taken > 0 && site.counts.not_taken > 0)
    );
    assert_eq!(
        report.total_instructions,
        program
            .bodies()
            .iter()
            .map(|body| body.code.len())
            .sum::<usize>()
    );
    assert_eq!(report.sources[0].source, units[0].source);
    assert_eq!(ExecutionProfile::default(), observed.profile());
}

#[test]
fn every_site_joins_its_canonical_source_including_other_modules_and_prelude() {
    let modules = project::with_prelude(
        [
            (
                "main",
                include_str!("fixtures/embedded/programs/coverage/selected_tests.wzi"),
            ),
            (
                "recursive_calls",
                include_str!("fixtures/embedded/programs/coverage/recursive_calls.wzi"),
            ),
        ]
        .into_iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
        })
        .collect(),
    )
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let mut driver = SimulationDriver::new(47);
    let report = {
        let mut machine = Vm::new(&program, &checked, &mut driver).unwrap();
        machine.enable_coverage().unwrap();
        machine.call_test(0).unwrap();
        machine.take_coverage(&units).unwrap().unwrap()
    };
    assert_eq!(report.sources.len(), 3);
    for site in &report.sites {
        let body = &program.bodies()[site.body as usize];
        let source = report
            .sources
            .iter()
            .find(|source| source.module == site.module)
            .expect("every instruction has its canonical source");
        let unit = &units[site.module as usize - wizc::check::world::STD_MODULES];
        assert_eq!(source.name, unit.name);
        assert_eq!(source.path, unit.path);
        assert_eq!(source.source, unit.source);
        assert_eq!(site.module, body.module.0);
        assert_eq!(site.span, body.spans[site.pc as usize]);
        assert!(
            source
                .source
                .get(site.span.start as usize..site.span.end as usize)
                .is_some(),
            "site {site:?} has a source-aligned UTF-8 span"
        );
    }
    for name in ["main", "recursive_calls"] {
        let source = report
            .sources
            .iter()
            .find(|source| source.name == name)
            .unwrap();
        assert!(
            report
                .sites
                .iter()
                .any(|site| site.module == source.module && site.counts.executions > 0)
        );
    }
    let prelude = report
        .sources
        .iter()
        .find(|source| source.path == "<prelude>")
        .unwrap();
    assert!(
        report
            .sites
            .iter()
            .any(|site| site.module == prelude.module)
    );
}

#[test]
fn coverage_refuses_foreign_stale_and_reordered_units_without_losing_counts() {
    let source = include_str!("fixtures/embedded/programs/coverage/branch_sites.wzi");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    let mut driver = SimulationDriver::new(47);
    let mut machine = Vm::new(&program, &checked, &mut driver).unwrap();
    machine.enable_coverage().unwrap();
    machine.call_test(0).unwrap();

    let stale_source = source.replace("choose", "select");
    assert_eq!(stale_source.len(), source.len());
    let mut stale: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    stale[0].source = &stale_source;
    assert!(matches!(
        machine.take_coverage(&stale),
        Err(wizc::interp::ExecutionError::UnitMismatch { index: 0, .. })
    ));
    let foreign = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let mut foreign_units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    foreign_units[0] = foreign.unit();
    assert!(matches!(
        machine.take_coverage(&foreign_units),
        Err(wizc::interp::ExecutionError::UnitMismatch { index: 0, .. })
    ));
    let mut reordered: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    reordered.swap(0, 1);
    assert!(matches!(
        machine.take_coverage(&reordered),
        Err(wizc::interp::ExecutionError::UnitMismatch { index: 0, .. })
    ));
    let report = machine.take_coverage(&units).unwrap().unwrap();
    assert!(report.executed_instructions > 0);
    assert!(
        report
            .sites
            .iter()
            .any(|site| site.branch && site.counts.taken > 0 && site.counts.not_taken > 0)
    );
    assert_eq!(report.sources[0].source, source);
    assert!(machine.take_coverage(&units).unwrap().is_none());
    assert!(
        vm::fault_matrix::run(
            &program,
            &checked,
            &stale,
            vm::fault_matrix::MatrixRequest {
                test: 0,
                seed: 47,
                profile: Default::default(),
                world: &Default::default(),
                options: Default::default(),
                assess_publication: None,
            }
        )
        .is_err()
    );
}
