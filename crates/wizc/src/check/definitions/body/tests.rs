use super::*;

use std::cell::Cell;

use crate::check::definitions::{InferenceArchive, InferenceCounters};
use crate::check::transaction::retire::Retirement;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

struct Stops {
    control: CompilerControl,
    counts: [Cell<usize>; 3],
    target: Option<(usize, usize, InjectedStop)>,
    stopped: Cell<Option<CompilerUsage>>,
}

impl Stops {
    fn new(target: Option<(usize, usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            counts: [const { Cell::new(0) }; 3],
            target,
            stopped: Cell::new(None),
        }
    }

    fn visit(&self, kind: usize) -> Result<(), CompilerError> {
        let index = self.counts[kind].get() + 1;
        self.counts[kind].set(index);
        let Some((wanted_kind, wanted_index, stop)) = self.target else {
            return Ok(());
        };
        if kind != wanted_kind || index != wanted_index {
            return Ok(());
        }
        self.stopped.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected frozen-body retirement stop"),
        }
    }
}

impl Budget for Stops {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.visit(0)?;
        self.control.charge(usage)
    }
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.visit(1)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.visit(2)?;
        self.control.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn archive(source: &str) -> (crate::check::Checked, InferenceArchive) {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut archive = None;
    let checked = crate::project::check_loaded_recording_afresh(
        &budget,
        &modules,
        0,
        None,
        None,
        &InferenceCounters::default(),
        &mut archive,
    )
    .unwrap()
    .prepare_publish(&budget, Ok(()))
    .unwrap()
    .publish();
    assert!(!checked.has_errors());
    (checked, archive.unwrap())
}

fn fields(body: &StoredBody) -> [&dyn Retirement; 6] {
    [
        &body.key,
        &body.source,
        &body.result,
        &body.projection,
        &body.dependencies,
        &body.constant_ty,
    ]
}

fn limits(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn abnormal(exercise: impl Fn(&dyn Budget) -> Result<(), CompilerError>) {
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for kind in 0..3 {
        for index in 1..=trace.counts[kind].get() {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = Stops::new(Some((kind, index, stop)));
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
                match (stop, result) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected body retirement boundary {kind}/{index}"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(exercise(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn frozen_body_bills_cover_full_fields_constants_and_expired_anchors() {
    for source in [
        include_str!(
            "../../../../tests/fixtures/embedded/programs/vm/constants_that_depend_on_each_other_agree-01.wzi"
        ),
        include_str!(
            "../../../../tests/fixtures/embedded/programs/vm/defaults_labels_and_writebacks_agree-01.wzi"
        ),
        include_str!(
            "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
        ),
    ] {
        let (checked, archive) = archive(source);
        let budget = CompilerControl::new(CompilerProfile::default());
        let before: Vec<_> = archive
            .bodies
            .iter()
            .map(|entry| {
                let payload = retire::record(&budget, fields(&entry.result)).unwrap();
                assert_eq!(entry.result.retirement_work, payload + 1);
                assert_eq!(
                    entry.result.retirement_work_in(&budget).unwrap(),
                    payload + 3
                );
                payload
            })
            .collect();
        assert!(
            archive
                .bodies
                .iter()
                .any(|entry| !entry.result.result.tables.expr_tys.is_empty())
        );
        if source.contains("let base") {
            assert!(
                archive
                    .bodies
                    .iter()
                    .any(|entry| entry.result.constant_ty.is_some())
            );
        }
        let world = Arc::downgrade(&checked.world);
        drop(checked);
        assert_eq!(world.strong_count(), 0);
        for (entry, payload) in archive.bodies.iter().zip(before) {
            assert_eq!(
                retire::record(&budget, fields(&entry.result)).unwrap(),
                payload
            );
            assert_eq!(
                entry.result.retirement_work_in(&budget).unwrap(),
                payload + 3
            );
        }
    }
}

#[test]
fn frozen_body_bill_capture_has_exact_limits_and_all_abnormal_boundaries() {
    let (_checked, archive) = archive(include_str!(
        "../../../../tests/fixtures/embedded/programs/vm/constants_that_depend_on_each_other_agree-01.wzi"
    ));
    let body = &archive
        .bodies
        .iter()
        .find(|entry| entry.result.key().name == "origin")
        .unwrap()
        .result;
    let measured = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        prepare_frozen_work(&measured, fields(body)).unwrap(),
        body.retirement_work
    );
    let usage = measured.usage();
    let walk = CompilerControl::new(CompilerProfile::default());
    retire::record(&walk, fields(body)).unwrap();
    assert_eq!(usage.work, walk.usage().work + 2);
    assert_eq!(usage.storage, walk.usage().storage + LOGICAL_SLOT_BYTES);
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = limits(work, storage);
        let result = prepare_frozen_work(&budget, fields(body));
        if success {
            assert_eq!(result, Ok(body.retirement_work));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    abnormal(|budget| prepare_frozen_work(budget, fields(body)).map(|_| ()));
    assert_eq!(
        prepare_frozen_work(&measured, fields(body)).unwrap(),
        body.retirement_work
    );
}

#[test]
fn frozen_body_inspection_and_actual_retirement_bill_each_shared_occurrence() {
    let (_checked, archive) = archive(include_str!(
        "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
    ));
    let body = &archive.bodies[0].result;
    let payload = body.retirement_work + 2;
    for (arc, inspection) in [(false, 2), (true, 3)] {
        let inspect = |budget: &dyn Budget| {
            if arc {
                body.retirement_work_in(budget)
            } else {
                body.as_ref().retirement_work_in(budget)
            }
        };
        for (work, success) in [(inspection, true), (inspection - 1, false)] {
            let budget = limits(work, 0);
            let result = inspect(&budget);
            if success {
                assert_eq!(result, Ok(if arc { payload } else { body.retirement_work }));
                assert_eq!(budget.usage().work, inspection);
                assert_eq!(budget.usage().storage, 0);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        abnormal(|budget| inspect(budget).map(|_| ()));
    }
    let setup = CompilerControl::new(CompilerProfile::default());
    for work in [payload + 3, payload + 2, payload + 3] {
        let shared = StoredBody::share(&setup, body).unwrap();
        let budget = limits(work, 0);
        let result = retire::finish(&budget, shared, Ok(()));
        if work == payload + 3 {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage().work, payload + 3);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert_eq!(body.retirement_work_in(&setup).unwrap(), payload);
    }
    abnormal(|budget| retire::finish(budget, StoredBody::share(&setup, body)?, Ok(())));
    let mut references = retire::admit(&setup, 1, Vec::new).unwrap();
    reserve_vec(&setup, &mut references, &mut 0, 2).unwrap();
    for index in 0..2 {
        let pair = RetirementPermit::new(&setup, 2).unwrap();
        let shared = StoredBody::share(&setup, body).unwrap();
        references.push(
            pair.create(|| (crate::check::types::FnId(index), shared))
                .into_inner(),
        );
    }
    assert_eq!(
        references.retirement_work_in(&setup).unwrap(),
        1 + 2 * (payload + 2)
    );
    retire::finish(&setup, references, Ok(())).unwrap();
}

#[test]
fn frozen_body_bills_remain_complete_across_reuse_and_coordinate_fallback() {
    use crate::api::Session;
    use crate::compiler_control::CompilerRequest;
    let first = include_str!(
        "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
    );
    let second = include_str!(
        "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-02.wzi"
    );
    let open = |source: &str| {
        Session::from_modules(
            vec![crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap()],
            0,
        )
        .unwrap()
    };
    let mut session = open(first);
    let old_world = Arc::clone(&session.checked.world);
    let request = CompilerRequest::new(CompilerProfile::default());
    let retained = session.inference_results_with_request(&request).unwrap();
    request.try_publish().unwrap();
    let keep = &retained
        .iter()
        .find(|result| result.module == "main" && result.name == "independent")
        .unwrap()
        .identity;
    for (index, replacement) in [second.to_owned(), format!("\n{second}"), first.to_owned()]
        .into_iter()
        .enumerate()
    {
        let before = session.semantic_query_counts();
        session.edit("main.wzi", &replacement).unwrap();
        if index == 0 {
            assert!(Arc::ptr_eq(&old_world, &session.checked.world));
            assert!(session.semantic_query_counts().inference_reuses > before.inference_reuses);
        } else if index == 1 {
            assert!(!Arc::ptr_eq(&old_world, &session.checked.world));
        }
        let fresh = open(&replacement);
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert_eq!(session.checked.effects().fns, fresh.checked.effects().fns);
        let request = CompilerRequest::new(CompilerProfile::default());
        let current = session.inference_results_with_request(&request).unwrap();
        request.try_publish().unwrap();
        assert_eq!(
            &current
                .iter()
                .find(|result| result.module == "main" && result.name == "independent")
                .unwrap()
                .identity,
            keep
        );
        let budget = CompilerControl::new(CompilerProfile::default());
        for result in current.iter().chain(&retained) {
            let body = &result.identity.result;
            let payload = retire::record(&budget, fields(body)).unwrap();
            assert_eq!(body.retirement_work, payload + 1);
            assert_eq!(body.retirement_work_in(&budget).unwrap(), payload + 3);
        }
    }
}

#[test]
fn frozen_body_metadata_observation_has_exact_abnormal_and_overflow_boundaries() {
    use crate::check::definitions::RetainedSemanticOwners;
    let (_checked, archive) = archive(include_str!(
        "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
    ));
    let body = &archive.bodies[0].result;
    let observe = |budget: &dyn Budget| {
        let mut counts = RetainedSemanticOwners::default();
        body.retained_owners(budget, &mut counts)?;
        assert_eq!(counts.inference_retirement_bills, 1);
        assert_eq!(counts.inference_retirement_bills, counts.inference_bodies);
        assert_eq!(counts.inference_retirement_bills, counts.frozen_bodies);
        Ok(())
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    observe(&measured).unwrap();
    let usage = measured.usage();
    assert_eq!(usage.storage, 0);
    for (work, success) in [(usage.work, true), (usage.work - 1, false)] {
        let budget = limits(work, 0);
        let result = observe(&budget);
        if success {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    abnormal(observe);
    let mut counts = RetainedSemanticOwners {
        inference_retirement_bills: u64::MAX,
        ..RetainedSemanticOwners::default()
    };
    assert!(matches!(
        body.retained_owners(&measured, &mut counts),
        Err(CompilerError::MeterOverflow { .. })
    ));
    assert_eq!(counts.inference_retirement_bills, u64::MAX);
}

#[test]
fn frozen_body_bill_capture_rejects_record_and_metadata_overflow() {
    struct Weight(u64);
    impl Retirement for Weight {
        fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
            budget.work(1)?;
            budget.poll()?;
            Ok(self.0)
        }
    }
    for weight in [u64::MAX, u64::MAX - 1] {
        let value = Weight(weight);
        let zero = Weight(0);
        let budget = CompilerControl::new(CompilerProfile::default());
        assert!(matches!(
            prepare_frozen_work(&budget, [&value, &zero, &zero, &zero, &zero, &zero]),
            Err(CompilerError::MeterOverflow { .. })
        ));
        assert_eq!(value.0, weight);
    }
}
