use super::*;
use crate::check::{ModuleTables, infer, types::FnId, world::STD_MODULES};
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
};
use crate::project;

const SOURCES: &[&str] = &[
    include_str!("../../../tests/fixtures/embedded/programs/incremental/session_edit-01.wzi"),
    include_str!("../../../tests/fixtures/embedded/programs/vm/constants_agree-01.wzi"),
    include_str!(
        "../../../tests/fixtures/embedded/programs/vm/defaults_labels_and_writebacks_agree-01.wzi"
    ),
    include_str!("../../../tests/fixtures/embedded/programs/vm/closures_agree-01.wzi"),
    include_str!(
        "../../../tests/fixtures/embedded/programs/effects/test_blocks_need_no_clause-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/interfaces/a_conditional_generic_conformance_needs_its_bound-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/check/escaping_closures_cannot_mutate_captures-01.wzi"
    ),
    include_str!(
        "../../../tests/fixtures/embedded/programs/check/assigning_unknown_name_suggests-01.wzi"
    ),
];

#[test]
fn independent_inference_results_equal_cumulative_tables() {
    for source in SOURCES {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", (*source).to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut cumulative = ModuleTables::default();
        let mut cumulative_storage = infer::TableStorage::default();
        let mut assembled = ModuleTables::default();
        let assembled_storage = infer::TableStorage::default();
        let world = checked.world();
        let module = crate::check::types::ModuleId(STD_MODULES as u32);
        let ast = modules[0].ast();
        for id in &checked.const_graph.order {
            let info = &world.consts[id.0 as usize];
            if info.module != module {
                continue;
            }
            let (expected, next) = infer::check_const_body_in(
                &budget,
                world,
                module,
                ast,
                *id,
                info.value,
                &checked.const_tys,
                cumulative,
                &mut cumulative_storage,
            )
            .unwrap();
            cumulative = next;
            let (actual, body) = BodyResult::check(&budget, |tables, storage| {
                infer::check_const_body_in(
                    &budget,
                    world,
                    module,
                    ast,
                    *id,
                    info.value,
                    &checked.const_tys,
                    tables,
                    storage,
                )
            })
            .unwrap();
            assert_eq!(expected.transfer(), actual.transfer());
            body.assemble(&budget, &mut assembled, &assembled_storage)
                .unwrap();
        }
        for (index, info) in world.fns.iter().enumerate() {
            if info.module != module {
                continue;
            }
            let id = FnId(index as u32);
            cumulative = infer::check_fn_body_in(
                &budget,
                world,
                module,
                ast,
                id,
                &checked.const_tys,
                cumulative,
                &mut cumulative_storage,
            )
            .unwrap();
            let (_, body) = BodyResult::check(&budget, |tables, storage| {
                infer::check_fn_body_in(
                    &budget,
                    world,
                    module,
                    ast,
                    id,
                    &checked.const_tys,
                    tables,
                    storage,
                )
                .map(|tables| ((), tables))
            })
            .unwrap();
            body.assemble(&budget, &mut assembled, &assembled_storage)
                .unwrap();
        }
        for (index, info) in world.tests.iter().enumerate() {
            if info.module != module {
                continue;
            }
            cumulative = infer::check_test_body_in(
                &budget,
                world,
                module,
                ast,
                index,
                &checked.const_tys,
                cumulative,
                &mut cumulative_storage,
            )
            .unwrap();
            let (_, body) = BodyResult::check(&budget, |tables, storage| {
                infer::check_test_body_in(
                    &budget,
                    world,
                    module,
                    ast,
                    index,
                    &checked.const_tys,
                    tables,
                    storage,
                )
                .map(|tables| ((), tables))
            })
            .unwrap();
            body.assemble(&budget, &mut assembled, &assembled_storage)
                .unwrap();
        }
        assert_eq!(assembled, cumulative);
        assert!(assembled_storage.settled());
        assert!(cumulative_storage.settled());
    }
}

fn assemble_main(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
    module: &project::ModuleData,
) -> Result<ModuleTables, CompilerError> {
    let id = checked.main_fn().unwrap();
    let mut target = ModuleTables::default();
    let target_storage = infer::TableStorage::default();
    let (_, body) = BodyResult::check(budget, |tables, storage| {
        infer::check_fn_body_in(
            budget,
            checked.world(),
            checked.world().fn_info(id).module,
            module.ast(),
            id,
            &checked.const_tys,
            tables,
            storage,
        )
        .map(|tables| ((), tables))
    })?;
    body.assemble(budget, &mut target, &target_storage)?;
    Ok(target)
}

#[test]
fn body_result_assembly_has_exact_limits_and_stops_at_every_failure_boundary() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCES[0].to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    let expected = assemble_main(&measured, &checked, &modules[0]).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = assemble_main(&budget, &checked, &modules[0]);
        if success {
            assert_eq!(result.unwrap(), expected);
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    assert_eq!(
        assemble_main(&trace, &checked, &modules[0]).unwrap(),
        expected
    );
    let boundaries = (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)));
    for (admission, index) in boundaries {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                assemble_main(&budget, &checked, &modules[0])
            }));
            match (kind, result) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected outcome at admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Error,
    Cancel,
    Panic,
}

struct Stops {
    control: CompilerControl,
    target: Option<(bool, usize, Stop)>,
    admissions: std::cell::Cell<usize>,
    polls: std::cell::Cell<usize>,
    stopped: std::cell::Cell<Option<CompilerUsage>>,
}

impl Stops {
    fn new(target: Option<(bool, usize, Stop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: std::cell::Cell::new(0),
            polls: std::cell::Cell::new(0),
            stopped: std::cell::Cell::new(None),
        }
    }

    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((wanted_admission, wanted_index, kind)) = self.target else {
            return Ok(());
        };
        if admission != wanted_admission || index != wanted_index {
            return Ok(());
        }
        self.stopped.set(Some(self.control.usage()));
        match kind {
            Stop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            Stop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            Stop::Panic => panic!("injected body-result stop"),
        }
    }
}

impl Budget for Stops {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        let index = self.polls.get() + 1;
        self.polls.set(index);
        self.stop(false, index)?;
        self.control.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        let index = self.admissions.get() + 1;
        self.admissions.set(index);
        self.stop(true, index)
    }
}
