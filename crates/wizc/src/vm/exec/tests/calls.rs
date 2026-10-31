use super::*;

#[test]
fn repeated_return_delivery_uses_the_actual_owner_activation() {
    let source =
        include_str!("../../../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    let transfer = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "transfer_marker")
            .unwrap() as u32,
    );
    let recursive = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "recursive_return")
            .unwrap() as u32,
    );
    let recursive_body = program.fns[recursive.0 as usize];
    let (pc, list_slot) = program
        .body(recursive_body)
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| {
            if let Op::Call(_, Callee::Fn(id), _, _, table) = *op
                && id == transfer
            {
                let Root::Local(slot) = program.writebacks[table as usize][0].source.place.root
                else {
                    panic!("local list owns the writeback");
                };
                return Some((pc, slot));
            }
            None
        })
        .unwrap();
    for test in [5, 6] {
        let mut records = Vec::new();
        for observed in [false, true] {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut driver =
                crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
            let (failure, report) = {
                let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let body = program.tests[test];
                let info = program.body(body);
                let site = Site {
                    module: info.module,
                    span: info.spans[0],
                };
                vm.push_frame(
                    body,
                    Vec::new(),
                    Vec::new(),
                    Ret {
                        dst: 0,
                        caller_base: usize::MAX,
                        writebacks: 0,
                        named: false,
                        cache_const: None,
                    },
                    site,
                    CallAdmission::Guest,
                )
                .unwrap();
                let mut invalidations = 0;
                let failure = loop {
                    if vm.frames.last().is_some_and(|frame| {
                        frame.body == program.fns[transfer.0 as usize]
                            && frame.entry_params.is_some()
                    }) {
                        let caller = vm.frames.len() - 2;
                        assert_eq!(vm.frames[caller].body, recursive_body);
                        let base = vm.frames[caller].base;
                        vm.set_reg(
                            base,
                            list_slot,
                            Value::List(WzList::from_values(std::iter::empty())),
                        );
                        invalidations += 1;
                    }
                    match vm.step() {
                        Ok(Some(value)) if vm.frames.is_empty() && vm.current != 0 => {
                            vm.finish_task(value, site).unwrap();
                        }
                        Ok(_) => {}
                        Err(failure) => break failure,
                    }
                };
                assert_eq!(invalidations, 4);
                assert!(failure.message.contains("out of bounds"), "{failure:?}");
                let report = vm.take_coverage(&units).unwrap();
                (failure.to_json(), report)
            };
            driver.finish();
            let recording = driver.effect_trace().to_vec();
            drop(driver);
            records.push((failure, stdout, recording));
            if let Some(report) = report {
                assert!(
                    report.origin_errors.is_empty(),
                    "{:?}",
                    report.origin_errors
                );
                assert!(report.cleanup_complete, "{:?}", report.cleanups);
                let call = report
                    .failures
                    .iter()
                    .find(|site| {
                        site.body == recursive_body.0
                            && site.kind == "panic"
                            && site.bindings.contains(&Some(pc as u32))
                    })
                    .unwrap();
                assert_eq!(call.counts.consultations, 4);
                assert_eq!(call.counts.failed_boundaries, 4);
                let propagation = report
                    .failures
                    .iter()
                    .find(|site| {
                        site.body == program.fns[transfer.0 as usize].0
                            && site.kind == "tryPropagation"
                            && site.counts.attempts > 0
                    })
                    .unwrap();
                assert_eq!(propagation.counts.attempts, 4);
                assert_eq!(propagation.counts.signals, 0);
            }
        }
        assert_eq!(records[0], records[1]);
    }
}
