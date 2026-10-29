use super::*;
use crate::check::{ModuleTables, infer, types::FnId, world::STD_MODULES};
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
    LOGICAL_SLOT_BYTES,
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

fn phase_limits(work: u64, storage: u64) -> CompilerControl {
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

fn phase_abnormal(exercise: impl Fn(&dyn Budget) -> Result<(), CompilerError>) {
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    let targets = (1..=trace.admissions.get())
        .map(|index| (0, index))
        .chain((1..=trace.polls.get()).map(|index| (1, index)))
        .chain((1..=trace.charges.get()).map(|index| (2, index)));
    for (boundary, index) in targets {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = if boundary == 2 {
                Stops::new_charge(index, kind)
            } else {
                Stops::new(Some((boundary == 0, index, kind)))
            };
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected phase boundary {boundary}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(exercise(&cancelled), Err(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

fn phase_bill<T: retire::Retirement, const N: usize>(
    owner: &Arc<T>,
    fields: [&dyn retire::Retirement; N],
    captured: u64,
    share: impl Fn(&dyn Budget, &Arc<T>) -> Result<Arc<T>, CompilerError>,
    boundaries: bool,
) -> u64
where
    Arc<T>: retire::Retirement,
{
    use retire::Retirement;
    let walk = CompilerControl::new(CompilerProfile::default());
    let payload = retire::record(&walk, fields).unwrap();
    assert_eq!(captured, payload + 1);
    let measured = CompilerControl::new(CompilerProfile::default());
    assert_eq!(retire::prepare_frozen_work(&measured, fields), Ok(captured));
    let usage = measured.usage();
    assert_eq!(usage.work, walk.usage().work + 2);
    assert_eq!(usage.storage, walk.usage().storage + LOGICAL_SLOT_BYTES);
    if boundaries {
        for (work, storage, success) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let budget = phase_limits(work, storage);
            let result = retire::prepare_frozen_work(&budget, fields);
            if success {
                assert_eq!(result, Ok(captured));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        phase_abnormal(|budget| retire::prepare_frozen_work(budget, fields).map(|_| ()));
    }
    for (arc, inspection) in [(false, 2), (true, 3)] {
        let inspect = |budget: &dyn Budget| {
            if arc {
                owner.retirement_work_in(budget)
            } else {
                owner.as_ref().retirement_work_in(budget)
            }
        };
        for (work, success) in [(inspection, true), (inspection - 1, false)] {
            let budget = phase_limits(work, 0);
            let result = inspect(&budget);
            if success {
                assert_eq!(result, Ok(captured + if arc { 2 } else { 0 }));
                assert_eq!(budget.usage().work, inspection);
                assert_eq!(budget.usage().storage, 0);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        if boundaries {
            phase_abnormal(|budget| inspect(budget).map(|_| ()));
        }
    }
    if boundaries {
        let setup = CompilerControl::new(CompilerProfile::default());
        for (work, success) in [(captured + 5, true), (captured + 4, false)] {
            let shared = share(&setup, owner).unwrap();
            let budget = phase_limits(work, 0);
            let result = retire::finish(&budget, shared, Ok(()));
            if success {
                assert_eq!(result, Ok(()));
                assert_eq!(budget.usage().work, work);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert_eq!(owner.retirement_work_in(&setup), Ok(captured + 2));
        }
        phase_abnormal(|budget| retire::finish(budget, share(&setup, owner)?, Ok(())));
        let carrier = || {
            let mut values = retire::admit(&setup, 1, Vec::new).unwrap();
            reserve_vec(&setup, &mut values, &mut 0, 2).unwrap();
            for index in 0..2 {
                let pair = RetirementPermit::new(&setup, 2).unwrap();
                let shared = share(&setup, owner).unwrap();
                values.push(pair.create(|| (FnId(index), shared)).into_inner());
            }
            values
        };
        let values = carrier();
        assert_eq!(
            values.retirement_work_in(&setup),
            Ok(1 + 2 * (captured + 4))
        );
        let measure = CompilerControl::new(CompilerProfile::default());
        retire::finish(&measure, values, Ok(())).unwrap();
        for (work, success) in [
            (measure.usage().work, true),
            (measure.usage().work - 1, false),
        ] {
            let budget = phase_limits(work, 0);
            let result = retire::finish(&budget, carrier(), Ok(()));
            if success {
                assert_eq!(result, Ok(()));
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert_eq!(owner.retirement_work_in(&setup), Ok(captured + 2));
        }
        phase_abnormal(|budget| retire::finish(budget, carrier(), Ok(())));
    }
    payload
}

#[test]
fn frozen_phase_bills_cover_full_fields_shared_occurrences_and_expired_anchors() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut archive = None;
    let checked = project::check_modules_recording_inner(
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
    let archive = archive.unwrap();
    let world = Arc::downgrade(&checked.world);
    let mut owners = RetainedSemanticOwners::default();
    archive.retained_owners(&budget, &mut owners).unwrap();
    assert!(owners.inference_bodies > archive.bodies.len() as u64);
    assert!(archive.bodies.iter().any(|entry| {
        entry
            .effects
            .as_ref()
            .is_some_and(|owner| !owner.result().calls.is_empty())
    }));
    assert!(archive.bodies.iter().any(|entry| {
        entry.determinism.as_ref().is_some_and(|owner| {
            !owner.result().reads.bodies.is_empty() && !owner.result().reads.effects.is_empty()
        })
    }));
    let inspect = |boundaries| {
        let mut totals = [0; 4];
        for entry in &archive.bodies {
            let controls = boundaries && entry.result.key().name == "main";
            if let Some(owner) = &entry.linearity {
                totals[0] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::StoredLinear::share,
                    controls,
                );
            }
            if let Some(owner) = &entry.effects {
                totals[1] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::StoredEffects::share,
                    controls,
                );
            }
            if let Some(owner) = &entry.reach {
                totals[2] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::StoredReach::share,
                    controls,
                );
            }
            if let Some(owner) = &entry.determinism {
                totals[3] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::StoredDiagnostics::share,
                    controls,
                );
            }
        }
        assert!(totals.iter().all(|weight| *weight > 0));
        totals
    };
    assert!(
        archive
            .bodies
            .iter()
            .any(|entry| entry.result.key().name == "main"
                && entry.linearity.is_some()
                && entry.effects.is_some()
                && entry.reach.is_some()
                && entry.determinism.is_some())
    );
    let before = inspect(true);
    drop(checked);
    assert_eq!(world.strong_count(), 0);
    assert_eq!(inspect(false), before);
    for phase in 0..4 {
        let mut counts = RetainedSemanticOwners::default();
        let count = match phase {
            0 => &mut counts.linearity_retirement_bills,
            1 => &mut counts.effect_retirement_bills,
            2 => &mut counts.reach_retirement_bills,
            _ => &mut counts.determinism_retirement_bills,
        };
        *count = u64::MAX;
        let stopped = CompilerControl::new(CompilerProfile::default());
        assert!(matches!(
            archive.retained_owners(&stopped, &mut counts),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        let count = match phase {
            0 => counts.linearity_retirement_bills,
            1 => counts.effect_retirement_bills,
            2 => counts.reach_retirement_bills,
            _ => counts.determinism_retirement_bills,
        };
        assert_eq!(count, u64::MAX);
    }
}

fn phase_archive_bills(archive: &InferenceArchive) {
    let budget = CompilerControl::new(CompilerProfile::default());
    for entry in &archive.bodies {
        macro_rules! check {
            ($owner:expr) => {
                if let Some(owner) = $owner {
                    let payload = retire::record(&budget, owner.fields()).unwrap();
                    assert_eq!(owner.captured_work(), payload + 1);
                }
            };
        }
        check!(&entry.linearity);
        check!(&entry.effects);
        check!(&entry.reach);
        check!(&entry.determinism);
    }
}

#[test]
fn immutable_archive_retirement_bills_payload_with_exact_and_abnormal_boundaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", "fn main() {}\n".into()).unwrap(),
    ])
    .unwrap();
    let initial = CompilerControl::new(CompilerProfile::default());
    let counters = InferenceCounters::default();
    let mut archive = None;
    let checked = project::check_modules_recording_inner(
        &initial,
        &modules,
        0,
        None,
        None,
        &counters,
        &mut archive,
    )
    .unwrap();
    drop(checked.prepare_publish(&initial, Ok(())).unwrap().publish());
    let archive = archive.unwrap();
    assert!(
        archive
            .bodies
            .iter()
            .filter(|entry| entry.result.key().kind == identity::Kind::Function)
            .all(|entry| entry.linearity.is_some() && entry.effects.is_some())
    );
    drop(modules);
    let measured = CompilerControl::new(CompilerProfile::default());
    archive.prepare_retirement(&measured).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 2 * archive.bodies.len() as u64);
    assert_eq!(usage.storage, 0);
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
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
        let outcome = archive.prepare_retirement(&budget);
        if success {
            assert_eq!(outcome, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(outcome, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    archive.prepare_retirement(&trace).unwrap();
    assert_eq!(trace.admissions.get(), 0);
    for (admission, count) in [(true, trace.admissions.get()), (false, trace.polls.get())] {
        if count == 0 {
            assert!(admission);
            continue;
        }
        for index in [1, count] {
            for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = Stops::new(Some((admission, index, kind)));
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    archive.prepare_retirement(&budget)
                }));
                match (kind, result) {
                    (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (Stop::Panic, Err(_)) => {}
                    _ => panic!("unexpected retirement outcome"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
    archive
        .prepare_retirement(&CompilerControl::new(CompilerProfile::default()))
        .unwrap();
    phase_abnormal(|budget| archive.prepare_retirement(budget));
}

#[test]
fn immutable_global_rebinding_has_exact_and_abnormal_owner_boundaries() {
    use components::{Coordinates, Projection};
    use identity::SourceModule;
    use outline::Catalog;
    let text = "resource Marker { n: Int }\nstruct Carrier<T> { inner: T, marker: Marker }\nfn close(value: Marker) { match value { Marker(n: _) => () } }\nfn touch(value: inout Marker) {}\nfn use_it(n: Int = 1) -> Int {\nvar marker = Marker(n: n)\nlet read = fn() -> Int { n }\ntouch(&marker)\nread()\n}\nfn main() {}\n";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", text.to_owned()).unwrap(),
    ])
    .unwrap();
    let initial = CompilerControl::new(CompilerProfile::default());
    let counters = InferenceCounters::default();
    let mut archive = None;
    let checked = project::check_modules_recording_inner(
        &initial,
        &modules,
        0,
        None,
        None,
        &counters,
        &mut archive,
    )
    .unwrap();
    let checked = checked.prepare_publish(&initial, Ok(())).unwrap().publish();
    let archive = archive.unwrap();
    let sources = modules
        .iter()
        .map(|module| SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let entry = archive
        .bodies
        .iter()
        .find(|entry| entry.result.key().name == "use_it")
        .unwrap();
    let id = checked
        .world()
        .fns
        .iter()
        .position(|info| info.name == "use_it")
        .unwrap();
    let result = &entry.linearity.as_ref().unwrap().result();
    let exercise = |budget: &dyn Budget,
                    catalog: &Catalog,
                    coordinates: &Coordinates,
                    bindings: &rebind::Bindings| {
        let rebinding = rebind::Rebinding {
            budget,
            bindings,
            module: STD_MODULES,
            observer: None,
        };
        let copied = result.rebound(&rebinding)?;
        let (assembly, stored) = globals::StoredLinear::prepare(
            budget,
            checked.world(),
            catalog,
            coordinates,
            bindings,
            STD_MODULES,
            entry.result.key(),
            entry.span,
            copied,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let effects = &entry.effects.as_ref().unwrap().result();
        let copied = effects.rebound(&rebinding)?;
        let mut dependencies = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut dependencies, &mut 0, effects.calls.len())?;
        for callee in effects.calls.iter() {
            budget.work(1)?;
            budget.nodes(2)?;
            let summary = checked.effects().fns[callee.0 as usize].copy_in(budget)?;
            dependencies.push(
                RetirementPermit::new(budget, 2)?
                    .create(|| (*callee, summary))
                    .into_inner(),
            );
        }
        let (assembly, stored) = globals::StoredEffects::prepare(
            budget,
            checked.world(),
            catalog,
            coordinates,
            bindings,
            STD_MODULES,
            entry.result.key(),
            entry.span,
            copied,
            dependencies,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let copied = entry.reach.as_ref().unwrap().result().rebound(&rebinding)?;
        let (assembly, stored) = globals::StoredReach::prepare(
            budget,
            checked.world(),
            catalog,
            coordinates,
            bindings,
            STD_MODULES,
            entry.result.key(),
            entry.span,
            copied,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let copied = entry
            .determinism
            .as_ref()
            .unwrap()
            .result()
            .rebound(&rebinding)?;
        let mut bodies = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut bodies, &mut 0, copied.reads.bodies.len())?;
        for callee in copied.reads.bodies.iter() {
            budget.nodes(1)?;
            let owner = RetirementPermit::new(budget, 2)?;
            let key = &catalog.keys.functions[callee.0 as usize];
            let position = archive.find_position(budget, key)?.unwrap();
            let body = body::StoredBody::share(budget, &archive.bodies[position].result)?;
            bodies.push(owner.create(|| (*callee, body)).into_inner());
        }
        let mut effects = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut effects, &mut 0, copied.reads.effects.len())?;
        for callee in copied.reads.effects.iter() {
            budget.nodes(2)?;
            let owner = RetirementPermit::new(budget, 2)?;
            let summary = checked.effects().fns[callee.0 as usize].copy_in(budget)?;
            effects.push(owner.create(|| (*callee, summary)).into_inner());
        }
        let (assembly, stored) = globals::StoredDiagnostics::prepare(
            budget,
            checked.world(),
            catalog,
            coordinates,
            bindings,
            STD_MODULES,
            entry.result.key(),
            entry.span,
            copied,
            bodies,
            effects,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let mut current = InferenceArchive::new(budget)?;
        let mut capacities = [0, 0];
        current.push(
            budget,
            body::StoredBody::share(budget, &entry.result)?,
            entry.span,
            &mut capacities,
        )?;
        current.bodies[0].linearity = Some(globals::StoredLinear::share(
            budget,
            entry.linearity.as_ref().unwrap(),
        )?);
        for callee in entry
            .determinism
            .as_ref()
            .unwrap()
            .result()
            .reads
            .bodies
            .iter()
        {
            let key = &catalog.keys.functions[callee.0 as usize];
            if current.find_position(budget, key)?.is_some() {
                continue;
            }
            let position = archive.find_position(budget, key)?.unwrap();
            let dependency = &archive.bodies[position];
            current.push(
                budget,
                body::StoredBody::share(budget, &dependency.result)?,
                dependency.span,
                &mut capacities,
            )?;
        }
        let mut pass = globals::ReachPass {
            world: checked.world(),
            catalog,
            coordinates,
            bindings,
            current: &mut current,
            previous: Some(&archive),
            counters: &counters,
        };
        let loaded = pass
            .diagnostics_load(
                budget,
                crate::check::linear::Definition::Function(crate::check::types::FnId(id as u32)),
                checked.effects(),
                |_| false,
            )?
            .unwrap();
        retire::finish(budget, loaded, Ok(()))?;
        let marker = checked
            .world()
            .structs
            .iter()
            .position(|info| info.name == "Marker")
            .unwrap();
        let shape = checked
            .world()
            .structs
            .iter()
            .position(|info| info.name == "Carrier")
            .unwrap();
        let previous = pass.shape_previous(budget, shape)?.unwrap();
        assert!(pass.shape_valid(budget, shape, &previous, |_, formula| Ok(
            !formula.always && formula.params.is_empty()
        ))?);
        retire::finish(budget, previous, Ok(()))?;
        let mut params = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut params, &mut 0, 1)?;
        budget.nodes(1)?;
        params.push(retire::admit(budget, 1, || 0)?);
        let formula = pass.shape_formula(budget, false, params)?;
        let empty = retire::admit(budget, 1, Vec::new)?;
        let dependency = pass.shape_formula(budget, false, empty)?;
        let mut dependencies = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut dependencies, &mut 0, 1)?;
        budget.nodes(2)?;
        dependencies.push(retire::admit(budget, 2, || (marker, dependency))?);
        let outcome = pass.shape_store(budget, shape, formula, &dependencies);
        let stored = match outcome {
            Ok(stored) => {
                retire::finish(budget, dependencies, Ok(()))?;
                stored
            }
            Err(error) => return Err(retire::reject_owner(budget, dependencies, error)),
        };
        let mut shapes = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut shapes, &mut 0, 1)?;
        budget.nodes(1)?;
        shapes.push(retire::admit(budget, 1, || stored)?);
        pass.shapes_publish(budget, shapes)?;
        let results = current.shape_results(budget)?;
        retire::finish(budget, results, Ok(()))?;
        retire::finish(budget, current, Ok(()))
    };
    let run = |budget: &dyn Budget, warm: bool| {
        let setup = CompilerControl::new(CompilerProfile::default());
        let catalog = Catalog::create(&setup, checked.world(), &sources, &checked.const_tys)?;
        let coordinates = Coordinates::create(&setup, checked.world(), &catalog.keys, &sources)?;
        let bindings = Projection::identity_bindings(&setup, checked.world(), &coordinates)?;
        if warm {
            exercise(&setup, &catalog, &coordinates, &bindings)?;
        }
        let outcome = exercise(budget, &catalog, &coordinates, &bindings);
        retire::finish(&setup, bindings, Ok(()))?;
        retire::finish(&setup, coordinates, Ok(()))?;
        retire::finish(&setup, catalog, Ok(()))?;
        outcome
    };
    for warm in [false, true] {
        let measured = CompilerControl::new(CompilerProfile::default());
        run(&measured, warm).unwrap();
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
            let outcome = run(&budget, warm);
            if success {
                assert_eq!(outcome, Ok(()));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(outcome, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        let trace = Stops::new(None);
        run(&trace, warm).unwrap();
        for (admission, index) in (1..=trace.admissions.get())
            .map(|index| (true, index))
            .chain((1..=trace.polls.get()).map(|index| (false, index)))
        {
            for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = Stops::new(Some((admission, index, kind)));
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget, warm)));
                match (kind, result) {
                    (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (Stop::Panic, Err(_)) => {}
                    _ => panic!("unexpected global rebinding outcome"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
        for index in 1..=trace.charges.get() {
            for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = Stops::new_charge(index, kind);
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget, warm)));
                match (kind, result) {
                    (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (Stop::Panic, Err(_)) => {}
                    _ => panic!("unexpected global charge outcome"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
}

#[test]
fn immutable_body_reuse_rebinds_nominals_calls_defaults_patterns_and_spans() {
    use crate::check::types::ModuleId;
    use body::StoredBody;
    use components::{Coordinates, Projection};
    use identity::SourceModule;
    use outline::Catalog;
    let build = |source: &str| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        (modules, checked)
    };
    fn sources(modules: &[project::ModuleData]) -> Vec<SourceModule<'_>> {
        modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect()
    }
    let (left_modules, left) = build(
        "struct Item { n: Int }\nfn helper(x: Int = 7) -> Int { x }\nfn keep(x: Item) -> Int { helper() + x.n }\nfn main() {}\n",
    );
    let (right_modules, right) = build(
        "fn extra(x: Int) -> Int { x * 3 }\nstruct Padding { flag: Bool }\nstruct Item { n: Int }\nfn helper(x: Int = 7) -> Int { x + 1 }\nfn keep(x: Item) -> Int { helper() + x.n }\nfn main() {}\n",
    );
    let budget = CompilerControl::new(CompilerProfile::default());
    let left_sources = sources(&left_modules);
    let right_sources = sources(&right_modules);
    let left_catalog =
        Catalog::create(&budget, left.world(), &left_sources, &left.const_tys).unwrap();
    let right_catalog =
        Catalog::create(&budget, right.world(), &right_sources, &right.const_tys).unwrap();
    let left_coordinates =
        Coordinates::create(&budget, left.world(), &left_catalog.keys, &left_sources).unwrap();
    let right_coordinates =
        Coordinates::create(&budget, right.world(), &right_catalog.keys, &right_sources).unwrap();
    let identity = Projection::identity_bindings(&budget, left.world(), &left_coordinates).unwrap();
    let right_identity =
        Projection::identity_bindings(&budget, right.world(), &right_coordinates).unwrap();
    let left_index = left
        .world()
        .fns
        .iter()
        .position(|info| info.name == "keep")
        .unwrap();
    let right_index = right
        .world()
        .fns
        .iter()
        .position(|info| info.name == "keep")
        .unwrap();
    let events = LookupRecorder::new(&budget).unwrap();
    let (_, body) = BodyResult::check(&budget, |tables, storage| {
        infer::check_fn_body_recording_in(
            &budget,
            left.world(),
            ModuleId(STD_MODULES as u32),
            left_modules[0].ast(),
            FnId(left_index as u32),
            &left.const_tys,
            tables,
            storage,
            Some(&events),
        )
        .map(|tables| ((), tables))
    })
    .unwrap();
    let mut left_tables = ModuleTables::default();
    let stored = StoredBody::prepare(
        &budget,
        left.world(),
        &left_catalog,
        &left_coordinates,
        &identity,
        STD_MODULES,
        &left_catalog.keys.functions[left_index],
        left.world().fns[left_index].span,
        &left_modules[0].source,
        body,
        events.finish(&budget).unwrap(),
        None,
        &mut left_tables,
        &infer::TableStorage::default(),
    )
    .unwrap();

    let mut storage = infer::TableStorage::default();
    assert_eq!(
        left_tables,
        infer::check_fn_body_in(
            &budget,
            left.world(),
            ModuleId(STD_MODULES as u32),
            left_modules[0].ast(),
            FnId(left_index as u32),
            &left.const_tys,
            ModuleTables::default(),
            &mut storage
        )
        .unwrap()
    );
    let mut actual = ModuleTables::default();
    stored
        .reuse(
            &budget,
            right.world(),
            &right_catalog,
            &right_coordinates,
            &right_identity,
            &right_modules[0].source,
            right.world().fns[right_index].span,
            &mut actual,
            &infer::TableStorage::default(),
        )
        .unwrap()
        .expect("unchanged body and semantic dependencies");
    let shared = StoredBody::share(&budget, &stored).unwrap();
    assert!(std::sync::Arc::ptr_eq(&stored, &shared));

    let mut storage = infer::TableStorage::default();
    let expected = infer::check_fn_body_in(
        &budget,
        right.world(),
        ModuleId(STD_MODULES as u32),
        right_modules[0].ast(),
        FnId(right_index as u32),
        &right.const_tys,
        ModuleTables::default(),
        &mut storage,
    )
    .unwrap();
    assert_eq!(actual, expected);
    retire::finish(&budget, right_identity, Ok(())).unwrap();
}

fn assert_repeated_edits_retain(source: impl Fn(u32) -> String, changed: &str, kept: &str) {
    use crate::api::Session;
    use crate::compiler_control::CompilerRequest;
    use std::sync::Arc;
    let open = |text: String| {
        Session::from_modules(
            vec![project::analyze_source("main", "main.wzi", text).unwrap()],
            0,
        )
        .unwrap()
    };
    let mut session = open(source(0));
    let results = |session: &Session| {
        let request = CompilerRequest::new(CompilerProfile::default());
        let results = session.inference_results_with_request(&request).unwrap();
        request.try_publish().unwrap();
        results
    };
    let find = |results: &[InferenceResult], name: &str| {
        results
            .iter()
            .position(|result| result.module == "main" && result.name == name)
            .unwrap()
    };
    let first_client = results(&session);
    let second_client = results(&session);
    assert!(
        first_client
            .iter()
            .zip(&second_client)
            .all(|(left, right)| left.identity == right.identity)
    );
    let kept_first = &first_client[find(&first_client, kept)];
    let original = Arc::downgrade(&first_client[find(&first_client, changed)].identity.result);
    let mut displaced = Vec::new();
    let mut displaced_linearity = Vec::new();
    let mut displaced_effects = Vec::new();
    let mut displaced_reach = Vec::new();
    let mut displaced_determinism = Vec::new();
    for edit in 1..=16 {
        let before = session.semantic_query_counts();
        session.edit("main.wzi", source(edit)).unwrap();
        assert_eq!(
            session.semantic_query_counts().inference_executions - before.inference_executions,
            1
        );
        let fresh = open(source(edit));
        assert_eq!(
            session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
        assert_eq!(session.checked.effects().fns, fresh.checked.effects().fns);
        let current = results(&session);
        let kept_current = &current[find(&current, kept)];
        assert_eq!(kept_current.identity, kept_first.identity);
        assert!(kept_first.linearity_identity.is_some());
        assert_eq!(
            kept_current.linearity_identity,
            kept_first.linearity_identity
        );
        assert!(kept_first.effect_identity.is_some());
        assert_eq!(kept_current.effect_identity, kept_first.effect_identity);
        assert!(kept_first.reach_identity.is_some());
        assert_eq!(kept_current.reach_identity, kept_first.reach_identity);
        assert!(kept_first.determinism_identity.is_some());
        assert_eq!(
            kept_current.determinism_identity,
            kept_first.determinism_identity
        );
        let replaced = &current[find(&current, changed)];
        displaced.push(Arc::downgrade(&replaced.identity.result));
        displaced_linearity.push(Arc::downgrade(
            &replaced.linearity_identity.as_ref().unwrap().result,
        ));
        displaced_effects.push(Arc::downgrade(
            &replaced.effect_identity.as_ref().unwrap().result,
        ));
        displaced_reach.push(Arc::downgrade(
            &replaced.reach_identity.as_ref().unwrap().result,
        ));
        displaced_determinism.push(Arc::downgrade(
            &replaced.determinism_identity.as_ref().unwrap().result,
        ));
        drop(current);
        for old in displaced.iter().take(displaced.len().saturating_sub(2)) {
            assert!(old.upgrade().is_none());
        }
        for old in displaced_linearity
            .iter()
            .take(displaced_linearity.len().saturating_sub(2))
        {
            assert!(old.upgrade().is_none());
        }
        for old in displaced_effects
            .iter()
            .take(displaced_effects.len().saturating_sub(2))
        {
            assert!(old.upgrade().is_none());
        }
        for old in displaced_reach
            .iter()
            .take(displaced_reach.len().saturating_sub(2))
        {
            assert!(old.upgrade().is_none());
        }
        for old in displaced_determinism
            .iter()
            .take(displaced_determinism.len().saturating_sub(2))
        {
            assert!(old.upgrade().is_none());
        }
        assert!(original.upgrade().is_some());
    }
    drop(first_client);
    assert!(original.upgrade().is_some());
    drop(second_client);
    assert!(original.upgrade().is_none());
}

#[test]
fn repeated_edits_retain_only_active_spare_and_explicit_client_results() {
    assert_repeated_edits_retain(
        |value| {
            format!("fn change() -> Int {{ {value} }}\nfn keep() -> Int {{ 7 }}\nfn main() {{}}\n")
        },
        "change",
        "keep",
    );
}

#[test]
fn repeated_conformance_edits_retain_only_active_spare_and_explicit_client_results() {
    assert_repeated_edits_retain(
        |value| {
            include_str!(
                "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
            )
            .replace("value.value + 1", &format!("value.value + {value}"))
        },
        "measure",
        "independent",
    );
}

#[test]
fn failed_overload_probes_keep_actual_negative_lookup_events() {
    use crate::check::types::ModuleId;
    use dependencies::Lookup;
    let source = "fn choose(x: Int) -> Int { x }\nfn choose(x: Str) -> Str { x }\nfn main() { choose(absent_value) }\n";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let world = checked.world();
    let index = world
        .fns
        .iter()
        .position(|info| info.name == "main" && info.module == ModuleId(STD_MODULES as u32))
        .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let lookups = LookupRecorder::new(&budget).unwrap();
    let mut storage = infer::TableStorage::default();
    let recorded = infer::check_fn_body_recording_in(
        &budget,
        world,
        ModuleId(STD_MODULES as u32),
        modules[0].ast(),
        FnId(index as u32),
        &checked.const_tys,
        ModuleTables::default(),
        &mut storage,
        Some(&lookups),
    )
    .unwrap();
    let mut storage = infer::TableStorage::default();
    let fresh = infer::check_fn_body_in(
        &budget,
        world,
        ModuleId(STD_MODULES as u32),
        modules[0].ast(),
        FnId(index as u32),
        &checked.const_tys,
        ModuleTables::default(),
        &mut storage,
    )
    .unwrap();
    assert_eq!(recorded, fresh);
    let events = lookups.finish(&budget).unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Lookup::Value { name, .. } if name == "choose"))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Lookup::Value { name, .. } if name == "absent_value"))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Lookup::Suggestions { .. }))
    );
}

#[test]
fn resolved_outline_catalog_covers_existing_definition_kinds() {
    use identity::SourceModule;
    use outline::Catalog;
    let budget = CompilerControl::new(CompilerProfile::default());
    for source in SOURCES {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", (*source).to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let sources = modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect::<Vec<_>>();
        let catalog =
            Catalog::create(&budget, checked.world(), &sources, &checked.const_tys).unwrap();
        let coordinates =
            components::Coordinates::create(&budget, checked.world(), &catalog.keys, &sources)
                .unwrap();
        for module in &coordinates.modules {
            for (index, node) in module.expressions.iter().enumerate() {
                assert_eq!(
                    module
                        .expression(&budget, node.owner, node.span, node.ordinal)
                        .unwrap(),
                    Some(crate::ast::ExprId(index as u32))
                );
            }
            for (index, node) in module.patterns.iter().enumerate() {
                assert_eq!(
                    module
                        .pattern(&budget, node.owner, node.span, node.ordinal)
                        .unwrap(),
                    Some(crate::ast::PatId(index as u32))
                );
            }
        }

        for keys in [
            &catalog.keys.functions,
            &catalog.keys.constants,
            &catalog.keys.structs,
            &catalog.keys.enums,
            &catalog.keys.interfaces,
            &catalog.keys.conformances,
        ] {
            for (index, key) in keys.iter().enumerate() {
                let found = catalog
                    .find(&budget, key)
                    .unwrap()
                    .expect("unique fixture declaration");
                assert_eq!(found.index as usize, index);
                assert!(found.outline.same(&budget, &found.outline).unwrap());
            }
        }
    }
}

#[test]
fn resolved_outlines_ignore_implementation_edits_and_follow_reordered_declarations() {
    use identity::{DefinitionKeys, SourceModule};
    use outline::Outline;
    let build = |source: &str| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.module_tables().iter().any(|table| {
            table
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == crate::diagnostics::Severity::Error)
        }));
        (modules, checked)
    };
    let (left_modules, left) = build(
        "struct Unused { n: Int }\nstruct Item { n: Int }\nfn value(x: Item) -> Int { x.n }\nfn main() {}\n",
    );
    let (right_modules, right) = build(
        "struct Item { n: Int }\nstruct Unused { n: Int }\nfn value(x: Item) -> Int { x.n + 1 }\nfn main() {}\n",
    );
    let budget = CompilerControl::new(CompilerProfile::default());
    fn sources(modules: &[project::ModuleData]) -> Vec<SourceModule<'_>> {
        modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect::<Vec<_>>()
    }
    let left_sources = sources(&left_modules);
    let right_sources = sources(&right_modules);
    let left_keys = DefinitionKeys::create(&budget, left.world(), &left_sources).unwrap();
    let right_keys = DefinitionKeys::create(&budget, right.world(), &right_sources).unwrap();
    let left_fn = left
        .world()
        .fns
        .iter()
        .position(|info| info.name == "value")
        .unwrap();
    let right_fn = right
        .world()
        .fns
        .iter()
        .position(|info| info.name == "value")
        .unwrap();
    assert!(
        left_keys.functions[left_fn]
            .same(&budget, &right_keys.functions[right_fn])
            .unwrap()
    );
    let left_outline =
        Outline::function(&budget, left.world(), &left_keys, &left_sources, left_fn).unwrap();
    let right_outline = Outline::function(
        &budget,
        right.world(),
        &right_keys,
        &right_sources,
        right_fn,
    )
    .unwrap();
    assert!(left_outline.same(&budget, &right_outline).unwrap());
    let left_struct = left
        .world()
        .structs
        .iter()
        .position(|info| info.name == "Item")
        .unwrap();
    let right_struct = right
        .world()
        .structs
        .iter()
        .position(|info| info.name == "Item")
        .unwrap();
    assert!(
        Outline::structure(&budget, left.world(), &left_keys, left_struct)
            .unwrap()
            .same(
                &budget,
                &Outline::structure(&budget, right.world(), &right_keys, right_struct).unwrap()
            )
            .unwrap()
    );
}

#[test]
fn semantic_outlines_compare_nominal_identity_instead_of_dense_ids() {
    use crate::check::types::{StructId, Ty};
    use identity::{Identity, Kind};
    use outline::Outline;
    let budget = CompilerControl::new(CompilerProfile::default());
    let left_key = Identity::create(&budget, Kind::Struct, "model", "Record", "", "").unwrap();
    let other_key = Identity::create(&budget, Kind::Struct, "model", "Other", "", "").unwrap();
    let right_key = Identity::create(&budget, Kind::Struct, "model", "Record", "", "").unwrap();
    let mut left = Outline::new(&budget).unwrap();
    left.ty(
        &budget,
        &crate::check::world::World::new(),
        &Ty::List(Box::new(Ty::Struct(StructId(0), vec![Ty::Int]))),
        &[left_key],
        &[],
    )
    .unwrap();
    let mut right = Outline::new(&budget).unwrap();
    right
        .ty(
            &budget,
            &crate::check::world::World::new(),
            &Ty::List(Box::new(Ty::Struct(StructId(1), vec![Ty::Int]))),
            &[other_key, right_key],
            &[],
        )
        .unwrap();
    assert!(left.same(&budget, &right).unwrap());
    right.text(&budget, "added default").unwrap();
    assert!(!left.same(&budget, &right).unwrap());
}

/// A signature whose function type changes only its row changes its outline,
/// so a body that relied on the old row is checked again.
#[test]
fn a_function_types_row_is_part_of_its_outline() {
    use crate::check::types::{EffectRow, Row, Ty};
    use outline::Outline;
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut world = crate::check::world::World::new();
    let io = world.effects.declare("io");
    let outline_of = |row: Row| {
        let mut outline = Outline::new(&budget).unwrap();
        outline
            .ty(
                &budget,
                &world,
                &Ty::Fn(Vec::new(), Box::new(Ty::unit()), row),
                &[],
                &[],
            )
            .unwrap();
        outline
    };
    let free = outline_of(Row::free());
    let uses = outline_of(Row::Uses(EffectRow::of(&[io])));
    assert!(free.same(&budget, &outline_of(Row::free())).unwrap());
    assert!(!free.same(&budget, &uses).unwrap());
    assert!(!free.same(&budget, &outline_of(Row::Forwarded)).unwrap());
}

#[test]
fn semantic_outline_growth_stops_before_every_unadmitted_owner() {
    use crate::check::transaction::retire;
    use crate::check::types::{StructId, Ty};
    use identity::{Identity, Kind};
    use outline::Outline;
    let control = CompilerControl::new(CompilerProfile::default());
    let keys = [Identity::create(&control, Kind::Struct, "model", "Record", "", "").unwrap()];
    let ty = Ty::Tuple(vec![
        Ty::Struct(StructId(0), vec![Ty::Int]),
        Ty::List(Box::new(Ty::Str)),
    ]);
    let exercise = |budget: &dyn Budget| {
        let mut outline = Outline::new(budget)?;
        let outcome = (|| {
            outline.ty(budget, &crate::check::world::World::new(), &ty, &keys, &[])?;
            outline.text(budget, "parameter default")?;
            outline.scalar(budget, 3)?;
            Ok(())
        })();
        retire::finish(budget, outline, outcome)
    };
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, result) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected outline outcome at admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}

#[test]
fn stable_definition_identity_checks_bucket_collisions_and_owner_disambiguation() {
    use identity::{Identity, Kind};
    let budget = CompilerControl::new(CompilerProfile::default());
    for kind in [
        Kind::Function,
        Kind::Constant,
        Kind::Test,
        Kind::Struct,
        Kind::Enum,
        Kind::Interface,
        Kind::Conformance,
    ] {
        let original = Identity::create(&budget, kind, "module", "name", "owner", "Int").unwrap();
        let same = Identity::create(&budget, kind, "module", "name", "owner", "Int").unwrap();
        assert!(original.same(&budget, &same).unwrap());
        let shared = Identity::share(&budget, &original).unwrap();
        assert!(std::sync::Arc::ptr_eq(&original, &shared));
        for (owner, dispatch) in [("other", "Int"), ("owner", "Str")] {
            let mut other =
                Identity::create(&budget, kind, "module", "name", owner, dispatch).unwrap();
            std::sync::Arc::get_mut(&mut other).unwrap().fingerprint = original.fingerprint;
            assert!(!original.same(&budget, &other).unwrap());
        }
    }
}

#[test]
fn stable_identity_admits_each_owner_before_every_abnormal_exit() {
    use identity::{Identity, Kind};
    let trace = Stops::new(None);
    let original = Identity::create(&trace, Kind::Function, "main", "f", "", "Int").unwrap();
    assert!(original.same(&trace, &original).unwrap());
    let boundaries = (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)));
    for (admission, index) in boundaries {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let candidate = Identity::create(&budget, Kind::Function, "main", "f", "", "Int")?;
                candidate.same(&budget, &candidate)
            }));
            match (kind, result) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("identity boundary admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}

#[test]
fn complete_table_rebinding_preserves_batch_facts_at_identity() {
    use crate::ast::{ExprId, PatId};
    use crate::check::types::{ConformanceId, ConstId, EnumId, InterfaceId, StructId};
    use crate::span::Span;
    for source in SOURCES {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", (*source).to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let world = checked.world();
        let module_bindings = modules
            .iter()
            .enumerate()
            .map(|(index, module)| {
                let span = Span::new(0, module.source.len() as u32);
                (
                    STD_MODULES + index,
                    rebind::ModuleBinding {
                        target: STD_MODULES + index,
                        identity: None,
                        expr_capacity: 0,
                        pat_capacity: 0,
                        span_capacity: 0,
                        exprs: (0..module.ast().exprs.len())
                            .map(|id| (id as u32, ExprId(id as u32)))
                            .collect(),
                        pats: (0..module.ast().pats.len())
                            .map(|id| (id as u32, PatId(id as u32)))
                            .collect(),
                        spans: vec![rebind::SpanBinding {
                            source: span,
                            target: span,
                        }],
                    },
                )
            })
            .collect();
        let bindings = rebind::Bindings {
            effects: (0..world.effects.len())
                .map(|id| (id as u32, crate::check::effects::EffectId(id as u32)))
                .collect(),
            modules: module_bindings,
            functions: world
                .fns
                .iter()
                .enumerate()
                .map(|(index, info)| {
                    (
                        index as u32,
                        rebind::FunctionBinding {
                            id: FnId(index as u32),
                            source_module: info.module.0 as usize,
                        },
                    )
                })
                .collect(),
            constants: (0..world.consts.len())
                .map(|id| (id as u32, ConstId(id as u32)))
                .collect(),
            structs: (0..world.structs.len())
                .map(|id| (id as u32, StructId(id as u32)))
                .collect(),
            enums: (0..world.enums.len())
                .map(|id| (id as u32, EnumId(id as u32)))
                .collect(),
            interfaces: (0..world.interfaces.len())
                .map(|id| (id as u32, InterfaceId(id as u32)))
                .collect(),
            conformances: (0..world.conformances.len())
                .map(|id| (id as u32, ConformanceId(id as u32)))
                .collect(),
        };
        let budget = CompilerControl::new(CompilerProfile::default());
        let sources = modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect::<Vec<_>>();
        let catalog =
            outline::Catalog::create(&budget, world, &sources, &checked.const_tys).unwrap();
        let coordinates =
            components::Coordinates::create(&budget, world, &catalog.keys, &sources).unwrap();
        let direct =
            components::Projection::identity_bindings(&budget, world, &coordinates).unwrap();
        assert!(
            direct
                .modules
                .values()
                .all(|module| module.identity.is_some()
                    && module.exprs.is_empty()
                    && module.pats.is_empty()
                    && module.spans.is_empty())
        );
        for bindings in [&bindings, &direct] {
            for (index, expected) in checked.module_tables().iter().enumerate() {
                let remap = rebind::Rebinding {
                    observer: None,
                    budget: &budget,
                    bindings,
                    module: STD_MODULES + index,
                };
                let (_, body) = BodyResult::check(&budget, |mut tables, storage| {
                    remap.tables(expected, &mut tables, storage)?;
                    Ok(((), tables))
                })
                .unwrap();
                let frozen = body.freeze(&budget).unwrap();
                fn immutable_snapshot<T: Send + Sync>(_: &T) {}
                immutable_snapshot(&frozen);
                let body = frozen.rebound(&remap).unwrap();
                let mut actual = ModuleTables::default();
                body.assemble(&budget, &mut actual, &infer::TableStorage::default())
                    .unwrap();
                assert_eq!(&actual, expected);
            }
        }
    }
}

#[test]
fn identity_coordinates_have_exact_and_abnormal_boundaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", "fn main() { let value = 1 }\n".into())
            .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let initial = CompilerControl::new(CompilerProfile::default());
    let sources = modules
        .iter()
        .map(|module| SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let catalog =
        outline::Catalog::create(&initial, checked.world(), &sources, &checked.const_tys).unwrap();
    let coordinates =
        components::Coordinates::create(&initial, checked.world(), &catalog.keys, &sources)
            .unwrap();
    let exercise = |budget: &dyn Budget| {
        let bindings =
            components::Projection::identity_bindings(budget, checked.world(), &coordinates)?;
        let result = (|| {
            let rebinding = rebind::Rebinding {
                budget,
                bindings: &bindings,
                module: STD_MODULES,
                observer: None,
            };
            assert_eq!(
                rebinding.expr(crate::ast::ExprId(0))?,
                crate::ast::ExprId(0)
            );
            assert_eq!(rebinding.pat(crate::ast::PatId(0))?, crate::ast::PatId(0));
            assert_eq!(
                rebinding.span(crate::span::Span::new(0, 1))?,
                crate::span::Span::new(0, 1)
            );
            assert!(
                bindings
                    .modules
                    .values()
                    .all(|module| module.exprs.is_empty()
                        && module.pats.is_empty()
                        && module.spans.is_empty())
            );
            Ok(())
        })();
        retire::finish(budget, bindings, result)
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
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
        let outcome = exercise(&budget);
        if success {
            assert_eq!(outcome, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(outcome, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("identity coordinate boundary {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    let bindings =
        components::Projection::identity_bindings(&initial, checked.world(), &coordinates).unwrap();
    for invalid in 0..4 {
        let budget = CompilerControl::new(CompilerProfile::default());
        let rebinding = rebind::Rebinding {
            budget: &budget,
            bindings: &bindings,
            module: STD_MODULES,
            observer: None,
        };
        let result = match invalid {
            0 => rebinding
                .expr(crate::ast::ExprId(modules[0].ast().exprs.len() as u32))
                .map(|_| ()),
            1 => rebinding
                .pat(crate::ast::PatId(modules[0].ast().pats.len() as u32))
                .map(|_| ()),
            2 => rebinding
                .span(crate::span::Span::new(
                    0,
                    modules[0].source.len() as u32 + 1,
                ))
                .map(|_| ()),
            _ => rebinding
                .expr_in(STD_MODULES + modules.len(), crate::ast::ExprId(0))
                .map(|_| ()),
        };
        assert_eq!(result, Err(CompilerError::Invalidated));
    }
}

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
    charges: std::cell::Cell<usize>,
    charge_target: Option<(usize, Stop)>,
}

impl Stops {
    fn new(target: Option<(bool, usize, Stop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: std::cell::Cell::new(0),
            polls: std::cell::Cell::new(0),
            stopped: std::cell::Cell::new(None),
            charges: std::cell::Cell::new(0),
            charge_target: None,
        }
    }

    fn new_charge(index: usize, kind: Stop) -> Self {
        Self {
            charge_target: Some((index, kind)),
            ..Self::new(None)
        }
    }

    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((wanted_admission, wanted_index, kind)) = self.target else {
            return Ok(());
        };
        if admission != wanted_admission || index != wanted_index {
            return Ok(());
        }
        self.failure(kind)
    }

    fn failure(&self, kind: Stop) -> Result<(), CompilerError> {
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
        let index = self.charges.get() + 1;
        self.charges.set(index);
        if let Some((wanted, kind)) = self.charge_target
            && index == wanted
        {
            self.failure(kind)?;
        }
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

#[test]
fn determinism_diagnostic_modules_rebind_after_module_reordering() {
    let helper = include_str!("../../../tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi").replace("fn helper", "pub fn helper").replace("fn main", "pub fn probe");
    let build = |reordered: bool| {
        let main = project::analyze_source(
            "main",
            "main.wzi",
            "import helpers\nfn main() {}\n".to_owned(),
        )
        .unwrap();
        let helper = project::analyze_source("helpers", "helpers.wzi", helper.clone()).unwrap();
        project::with_prelude(if reordered {
            vec![helper, main]
        } else {
            vec![main, helper]
        })
        .unwrap()
    };
    let old_modules = build(false);
    let new_modules = build(true);
    let budget = CompilerControl::new(CompilerProfile::default());
    let counters = InferenceCounters::default();
    let mut old_archive = None;
    let old = project::check_modules_recording_inner(
        &budget,
        &old_modules,
        0,
        None,
        None,
        &counters,
        &mut old_archive,
    )
    .unwrap();
    let _old = old.prepare_publish(&budget, Ok(())).unwrap().publish();
    let old_archive = old_archive.unwrap();
    let mut new_archive = None;
    let reused = project::check_modules_recording_inner(
        &budget,
        &new_modules,
        1,
        None,
        Some(&old_archive),
        &counters,
        &mut new_archive,
    )
    .unwrap();
    let reused = reused.prepare_publish(&budget, Ok(())).unwrap().publish();
    let fresh = project::check_modules(&new_modules, 1).unwrap();
    assert_eq!(reused.module_tables(), fresh.module_tables());
    assert_eq!(reused.effects().fns, fresh.effects().fns);
    let new_archive = new_archive.unwrap();
    phase_archive_bills(&old_archive);
    phase_archive_bills(&new_archive);
    let old = old_archive
        .bodies
        .iter()
        .find(|entry| entry.result.key().module == "helpers" && entry.result.key().name == "probe")
        .unwrap();
    let new = new_archive
        .bodies
        .iter()
        .find(|entry| entry.result.key().module == "helpers" && entry.result.key().name == "probe")
        .unwrap();
    assert!(Arc::ptr_eq(
        old.determinism.as_ref().unwrap(),
        new.determinism.as_ref().unwrap()
    ));
    assert!(
        reused.module_tables()[0]
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "deterministic-channel-aliased")
    );
    assert!(reused.module_tables()[1].diagnostics.is_empty());
}

fn checked_nominal_shapes(
    source: &str,
    previous: Option<&InferenceArchive>,
    counters: &InferenceCounters,
) -> (crate::check::Checked, InferenceArchive) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut archive = None;
    let checked = project::check_modules_recording_inner(
        &budget,
        &modules,
        0,
        None,
        previous,
        counters,
        &mut archive,
    )
    .unwrap();
    let checked = checked.prepare_publish(&budget, Ok(())).unwrap().publish();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let archive = archive.unwrap();
    phase_archive_bills(&archive);
    (checked, archive)
}

#[test]
fn nominal_shape_components_reuse_actual_owners_and_shrink_to_bottom() {
    fn rows(archive: &InferenceArchive) -> Vec<ShapeResult> {
        archive
            .shape_results(&CompilerControl::new(CompilerProfile::default()))
            .unwrap()
    }
    fn same(left: &[ShapeResult], right: &[ShapeResult], name: &str) -> bool {
        left.iter()
            .find(|row| row.module == "main" && row.name == name)
            .unwrap()
            .identity
            == right
                .iter()
                .find(|row| row.module == "main" && row.name == name)
                .unwrap()
                .identity
    }
    let original = "struct Seed { value: Int }\nstruct A { b: List<B>, seed: Seed }\nstruct B { a: List<A> }\nstruct Always { value: Channel<Int>, a: A }\nstruct User { value: Always }\nfn change() -> Int { 1 }\nfn main() {}\n";
    let counters = InferenceCounters::default();
    let (_, mut archive) = checked_nominal_shapes(original, None, &counters);
    let mut old = rows(&archive);
    for (next, expected, replaced) in [
        (original.replace("{ 1 }", "{ 2 }"), 0, vec![]),
        (
            original.replace("value: Int", "value: Bool"),
            1,
            vec!["Seed"],
        ),
        (
            original.replace("value: Int", "value: Channel<Int>"),
            4,
            vec!["Seed", "A", "B", "Always"],
        ),
        (original.to_owned(), 4, vec!["Seed", "A", "B", "Always"]),
        (
            format!("struct Before {{ value: Int }}\n{original}"),
            1,
            vec![],
        ),
        (
            original.replace(
                "b: List<B>, seed: Seed",
                "b: List<B>, channel: Channel<Int>",
            ),
            3,
            vec!["A", "B", "Always"],
        ),
        (
            original.replace("b: List<B>, seed: Seed", "value: Int"),
            3,
            vec!["A", "B", "Always"],
        ),
    ] {
        let before = counters.shape_executions.load(Ordering::Relaxed);
        let (reused, next_archive) = checked_nominal_shapes(&next, Some(&archive), &counters);
        let (fresh, _) = checked_nominal_shapes(&next, None, &InferenceCounters::default());
        assert_eq!(reused.module_tables(), fresh.module_tables());
        assert_eq!(reused.effects().fns, fresh.effects().fns);
        assert_eq!(
            counters.shape_executions.load(Ordering::Relaxed) - before,
            expected
        );
        let new = rows(&next_archive);
        for name in ["Seed", "A", "B", "Always", "User"] {
            assert_eq!(same(&old, &new, name), !replaced.contains(&name), "{name}");
        }
        let a = next_archive
            .shapes
            .iter()
            .find(|stored| stored.version.key.module == "main" && stored.version.key.name == "A")
            .unwrap();
        assert_eq!(
            a.formula.always,
            next.contains("struct Seed { value: Channel<Int>")
                || next.contains("channel: Channel<Int>")
        );
        archive = next_archive;
        old = new;
    }
}

#[test]
fn displaced_nominal_owners_are_bounded_by_versions_and_explicit_clients() {
    let source = |index| {
        format!(
            "struct Change {{ field{index}: Int }}\nstruct Keep {{ value: Bool }}\nfn main() {{}}\n"
        )
    };
    let counters = InferenceCounters::default();
    let (_, mut active) = checked_nominal_shapes(&source(0), None, &counters);
    let budget = CompilerControl::new(CompilerProfile::default());
    let client = active.shape_results(&budget).unwrap();
    let original = Arc::downgrade(
        &client
            .iter()
            .find(|row| row.module == "main" && row.name == "Change")
            .unwrap()
            .identity
            .result,
    );
    let mut spare: Option<InferenceArchive> = None;
    let mut weak = Vec::new();
    for edit in 1..=16 {
        let (_, next) = checked_nominal_shapes(&source(edit), Some(&active), &counters);
        if let Some(displaced) = spare.take() {
            retire::finish(&budget, displaced, Ok(())).unwrap();
        }
        spare = Some(std::mem::replace(&mut active, next));
        let owner = active
            .shapes
            .iter()
            .find(|stored| {
                stored.version.key.module == "main" && stored.version.key.name == "Change"
            })
            .unwrap();
        weak.push(Arc::downgrade(owner));
        for old in weak.iter().take(weak.len().saturating_sub(2)) {
            assert!(old.upgrade().is_none());
        }
        assert!(original.upgrade().is_some());
    }
    retire::finish(&budget, client, Ok(())).unwrap();
    assert!(original.upgrade().is_none());
    retire::finish(&budget, active, Ok(())).unwrap();
    retire::finish(&budget, spare, Ok(())).unwrap();
    assert!(weak.iter().all(|owner| owner.upgrade().is_none()));
}

#[test]
fn generic_nominal_shape_dependencies_rebind_and_remove_parameter_bits() {
    let first = "struct Pick<A, B> { value: A }\nstruct Wrap<X, Y> { value: Pick<X, Y> }\nenum Node<T> { End, Next(Wrap<T, Int>, List<Node<T>>) }\nfn main() {}\n";
    let second = first.replace("value: A", "value: B");
    let counters = InferenceCounters::default();
    let (_, old) = checked_nominal_shapes(first, None, &counters);
    let before = counters.shape_executions.load(Ordering::Relaxed);
    let (reused, new) = checked_nominal_shapes(&second, Some(&old), &counters);
    let (fresh, _) = checked_nominal_shapes(&second, None, &InferenceCounters::default());
    assert_eq!(reused.module_tables(), fresh.module_tables());
    assert_eq!(reused.effects().fns, fresh.effects().fns);
    assert_eq!(
        counters.shape_executions.load(Ordering::Relaxed) - before,
        3
    );
    for (name, params) in [("Pick", vec![1]), ("Wrap", vec![1]), ("Node", vec![])] {
        let previous = old
            .shapes
            .iter()
            .find(|stored| stored.version.key.module == "main" && stored.version.key.name == name)
            .unwrap();
        let current = new
            .shapes
            .iter()
            .find(|stored| stored.version.key.module == "main" && stored.version.key.name == name)
            .unwrap();
        assert!(!Arc::ptr_eq(previous, current));
        assert!(!current.formula.always);
        assert_eq!(current.formula.params, params);
    }
    let shifted = format!("struct Before {{ value: Bool }}\n{second}");
    let before = counters.shape_executions.load(Ordering::Relaxed);
    let (reused, shifted_archive) = checked_nominal_shapes(&shifted, Some(&new), &counters);
    let (fresh, _) = checked_nominal_shapes(&shifted, None, &InferenceCounters::default());
    assert_eq!(reused.module_tables(), fresh.module_tables());
    assert_eq!(
        counters.shape_executions.load(Ordering::Relaxed) - before,
        1
    );
    for name in ["Pick", "Wrap", "Node"] {
        let previous = new
            .shapes
            .iter()
            .find(|stored| stored.version.key.module == "main" && stored.version.key.name == name)
            .unwrap();
        let current = shifted_archive
            .shapes
            .iter()
            .find(|stored| stored.version.key.module == "main" && stored.version.key.name == name)
            .unwrap();
        assert!(Arc::ptr_eq(previous, current));
    }
}

fn evaluation_fixture() -> (
    Vec<project::ModuleData>,
    crate::check::Checked,
    outline::Catalog,
) {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            "let value = true\nfn main() {}\n".to_owned(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let budget = CompilerControl::new(CompilerProfile::default());
    let catalog =
        outline::Catalog::create(&budget, checked.world(), &sources, &checked.const_tys).unwrap();
    (modules, checked, catalog)
}

#[test]
fn request_evaluations_compare_colliding_full_keys_and_reset_constant_proofs() {
    use dependencies::StableLookup;
    let (_, checked, mut catalog) = evaluation_fixture();
    let budget = CompilerControl::new(CompilerProfile::default());
    let existing = StableLookup::Value {
        module: "main".to_owned(),
        name: "value".to_owned(),
    };
    let absent = StableLookup::Value {
        module: "main".to_owned(),
        name: "missing".to_owned(),
    };
    let first = catalog
        .with_evaluations(&budget, |evaluations| {
            let first = outline::Outline::share(
                &budget,
                evaluations.snapshot_hashed(&budget, checked.world(), &catalog, &existing, 7)?,
            )?;
            let missing = outline::Outline::share(
                &budget,
                evaluations.snapshot_hashed(&budget, checked.world(), &catalog, &absent, 7)?,
            )?;
            assert!(!first.same(&budget, &missing)?);
            let hit =
                evaluations.snapshot_hashed(&budget, checked.world(), &catalog, &existing, 7)?;
            assert!(Arc::ptr_eq(&first, hit));
            assert_eq!(evaluations.sizes(), (2, 0));
            retire::finish(&budget, missing, Ok(()))?;
            Ok(first)
        })
        .unwrap();
    let weak = Arc::downgrade(&first);
    retire::finish(&budget, first, Ok(())).unwrap();
    let previous = outline::Version::share(
        &budget,
        catalog
            .find(&budget, &catalog.keys.constants[0])
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    catalog
        .with_evaluations(&budget, |evaluations| {
            assert!(evaluations.version(&budget, &catalog, &previous)?);
            assert!(evaluations.version(&budget, &catalog, &previous)?);
            assert_eq!(evaluations.sizes(), (2, 1));
            Ok(())
        })
        .unwrap();
    catalog
        .update_constant(&budget, checked.world(), 0, &crate::check::types::Ty::Int)
        .unwrap();
    assert!(weak.upgrade().is_none());
    let current = outline::Version::share(
        &budget,
        catalog
            .find(&budget, &catalog.keys.constants[0])
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    catalog
        .with_evaluations(&budget, |evaluations| {
            assert_eq!(evaluations.sizes(), (0, 0));
            assert!(!evaluations.version(&budget, &catalog, &previous)?);
            assert!(!evaluations.version(&budget, &catalog, &previous)?);
            assert!(evaluations.version(&budget, &catalog, &current)?);
            assert_eq!(evaluations.sizes(), (0, 2));
            Ok(())
        })
        .unwrap();
    retire::finish(&budget, previous, Ok(())).unwrap();
    retire::finish(&budget, current, Ok(())).unwrap();
    retire::finish(&budget, catalog, Ok(())).unwrap();
}

struct EvaluationCallbacks<'a> {
    budget: &'a dyn Budget,
    catalog: &'a outline::Catalog,
}
impl Budget for EvaluationCallbacks<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        assert!(self.catalog.evaluations_unborrowed());
        self.budget.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        assert!(self.catalog.evaluations_unborrowed());
        self.budget.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        assert!(self.catalog.evaluations_unborrowed());
        self.budget.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        assert!(self.catalog.evaluations_unborrowed());
        self.budget.overflow_error()
    }
    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        assert!(self.catalog.evaluations_unborrowed());
        self.budget.admit_retirement(work)
    }
}

fn evaluate_request_owners(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
    catalog: &outline::Catalog,
    previous: &Arc<outline::Version>,
) -> Result<(), CompilerError> {
    use dependencies::StableLookup;
    let budget = &EvaluationCallbacks { budget, catalog };
    let mut evaluations = dependencies::Evaluations::new(budget)?;
    for name in ["value", "missing", "value"] {
        let key = StableLookup::Value {
            module: "main".to_owned(),
            name: name.to_owned(),
        };
        let snapshot = evaluations.snapshot_hashed(budget, checked.world(), catalog, &key, 9)?;
        assert!(snapshot.same(budget, snapshot)?);
    }
    assert!(evaluations.version(budget, catalog, previous)?);
    assert!(evaluations.version(budget, catalog, previous)?);
    assert_eq!(evaluations.sizes(), (2, 1));
    retire::finish(budget, evaluations, Ok(()))
}

#[test]
fn request_evaluation_growth_and_retirement_have_exact_and_abnormal_boundaries() {
    let (_, checked, catalog) = evaluation_fixture();
    let setup = CompilerControl::new(CompilerProfile::default());
    let previous = outline::Version::share(
        &setup,
        catalog
            .find(&setup, &catalog.keys.constants[0])
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    evaluate_request_owners(&measured, &checked, &catalog, &previous).unwrap();
    let usage = measured.usage();
    let exact = CompilerControl::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    evaluate_request_owners(&exact, &checked, &catalog, &previous).unwrap();
    assert_eq!(exact.usage(), usage);
    for (work, storage) in [
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let limited = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            evaluate_request_owners(&limited, &checked, &catalog, &previous),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let trace = Stops::new(None);
    evaluate_request_owners(&trace, &checked, &catalog, &previous).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                evaluate_request_owners(&budget, &checked, &catalog, &previous)
            }));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("request evaluation failed at an unexpected boundary"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    retire::finish(&setup, previous, Ok(())).unwrap();
    retire::finish(&setup, catalog, Ok(())).unwrap();
}

fn capture_evaluation_transaction(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
    modules: &[project::ModuleData],
) -> Result<(), CompilerError> {
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut catalog =
        outline::Catalog::create(&setup, checked.world(), &sources, &checked.const_tys)?;
    let capture = || {
        let recorder = LookupRecorder::new(budget)?;
        recorder.value(
            budget,
            crate::check::types::ModuleId(STD_MODULES as u32),
            "value",
        )?;
        recorder.value(
            budget,
            crate::check::types::ModuleId(STD_MODULES as u32),
            "missing",
        )?;
        dependencies::Dependencies::capture(
            budget,
            checked.world(),
            &catalog,
            recorder.finish(budget)?,
            &[],
        )?
        .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))
    };
    let first = capture()?;
    let second = capture()?;
    assert!(Arc::ptr_eq(first.lookup_owner(0), second.lookup_owner(0)));
    assert!(Arc::ptr_eq(first.lookup_owner(1), second.lookup_owner(1)));
    assert!(first.valid(budget, checked.world(), &catalog)?);
    assert!(second.valid(budget, checked.world(), &catalog)?);
    catalog.update_constant(budget, checked.world(), 0, &crate::check::types::Ty::Int)?;
    assert!(!first.valid(budget, checked.world(), &catalog)?);
    assert!(!second.valid(budget, checked.world(), &catalog)?);
    retire::finish(budget, first, Ok(()))?;
    retire::finish(budget, second, Ok(()))?;
    retire::finish(budget, catalog, Ok(()))
}

#[test]
fn shared_capture_and_constant_epoch_replacement_stop_before_every_unowned_fact() {
    let (modules, checked, catalog) = evaluation_fixture();
    let setup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&setup, catalog, Ok(())).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    capture_evaluation_transaction(&measured, &checked, &modules).unwrap();
    let usage = measured.usage();
    let exact = CompilerControl::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    capture_evaluation_transaction(&exact, &checked, &modules).unwrap();
    assert_eq!(exact.usage(), usage);
    for (work, storage) in [
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let limited = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            capture_evaluation_transaction(&limited, &checked, &modules),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let trace = Stops::new(None);
    capture_evaluation_transaction(&trace, &checked, &modules).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                capture_evaluation_transaction(&budget, &checked, &modules)
            }));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("capture transaction failed at an unexpected boundary"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    assert_eq!(checked.const_tys, [crate::check::types::Ty::Bool]);
}

struct DirectAssemblyFixture {
    published: ModuleTables,
    source: ModuleTables,
    expected: ModuleTables,
    bindings: rebind::Bindings,
}

fn direct_assembly_fixture() -> DirectAssemblyFixture {
    use crate::ast::ExprId;
    use crate::check::types::Ty;
    use crate::span::Span;
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut bindings = rebind::Bindings::new(&budget).unwrap();
    let mut module = rebind::ModuleBinding::new(&budget, STD_MODULES).unwrap();
    module.exprs.extend([(0, ExprId(0)), (99, ExprId(99))]);
    module.spans.push(rebind::SpanBinding {
        source: Span::new(0, 100),
        target: Span::new(0, 100),
    });
    bindings.modules.insert(STD_MODULES, module);
    let mut published = ModuleTables::default();
    published.expr_tys.insert(ExprId(99), Ty::Int);
    published.float_exprs.insert(ExprId(99));
    published
        .diagnostics
        .push(crate::diagnostics::Diagnostic::error(
            "old",
            Span::new(1, 2),
            "published",
        ));
    let mut source = ModuleTables::default();
    source.expr_tys.insert(ExprId(0), Ty::Float);
    source.float_exprs.extend([ExprId(0), ExprId(99)]);
    source
        .diagnostics
        .push(crate::diagnostics::Diagnostic::error(
            "new",
            Span::new(3, 4),
            "candidate",
        ));
    source.bindings.push(crate::check::Binding {
        name: "value".to_owned(),
        ty: Ty::Float,
        decl: Span::new(3, 4),
        visible_from: 4,
        over: Span::new(0, 100),
        assignable: false,
        is_param: false,
    });
    source.holes.push(crate::check::Hole {
        expr: ExprId(0),
        span: Span::new(3, 4),
        ty: Ty::Float,
        expected: Some("Float".to_string()),
    });
    let mut expected = ModuleTables::default();
    expected.expr_tys.extend(published.expr_tys.clone());
    expected
        .float_exprs
        .extend(published.float_exprs.iter().copied());
    expected.diagnostics.extend(published.diagnostics.clone());
    expected.expr_tys.extend(source.expr_tys.clone());
    expected
        .float_exprs
        .extend(source.float_exprs.iter().copied());
    expected.diagnostics.extend(source.diagnostics.clone());
    expected.bindings.extend(source.bindings.clone());
    expected.holes.extend(source.holes.clone());
    DirectAssemblyFixture {
        published,
        source,
        expected,
        bindings,
    }
}

fn direct_assembly_into_nonempty(
    budget: &dyn Budget,
    fixture: &DirectAssemblyFixture,
    collision: bool,
) -> Result<(), CompilerError> {
    let mut target = crate::check::output::module_table(budget)?;
    let storage = crate::check::output::table_storage(budget)?;
    let rebinding = rebind::Rebinding {
        budget,
        bindings: &fixture.bindings,
        module: STD_MODULES,
        observer: None,
    };
    let outcome = (|| {
        rebinding.tables(&fixture.published, target.as_mut(), storage.as_ref())?;
        let source = if collision {
            &fixture.published
        } else {
            &fixture.source
        };
        rebinding.tables(source, target.as_mut(), storage.as_ref())?;
        assert_eq!(target.as_ref(), &fixture.expected);
        Ok(())
    })();
    match outcome {
        Ok(()) => {
            storage.retire_in(budget)?;
            target.retire_in(budget)
        }
        Err(error) => {
            let error = storage.reject_in(budget, error);
            Err(target.reject_in(budget, error))
        }
    }
}

#[test]
fn direct_assembly_preserves_nonempty_targets_and_rejects_map_collisions() {
    let fixture = direct_assembly_fixture();
    let published = direct_assembly_fixture().published;
    let measured = CompilerControl::new(CompilerProfile::default());
    direct_assembly_into_nonempty(&measured, &fixture, false).unwrap();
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
        let result = direct_assembly_into_nonempty(&budget, &fixture, false);
        assert_eq!(result.is_ok(), success);
        if success {
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert_eq!(fixture.published, published);
    }
    let collision = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        direct_assembly_into_nonempty(&collision, &fixture, true),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(fixture.published, published);
    let trace = Stops::new(None);
    direct_assembly_into_nonempty(&trace, &fixture, false).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|i| (true, i))
        .chain((1..=trace.polls.get()).map(|i| (false, i)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                direct_assembly_into_nonempty(&budget, &fixture, false)
            }));
            match (kind, result) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("direct assembly boundary admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            assert_eq!(fixture.published, published);
        }
    }
}

#[test]
fn previous_world_is_shared_only_after_complete_body_coordinate_proof() {
    let source = "fn answer() -> Int { 1 }\nfn main() { let _: Int = answer() }\n";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let counters = InferenceCounters::default();
    let mut archive = None;
    let checked = project::check_modules_recording_inner(
        &budget,
        &modules,
        0,
        None,
        None,
        &counters,
        &mut archive,
    )
    .unwrap()
    .prepare_publish(&budget, Ok(()))
    .unwrap()
    .publish();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty())
    );
    for (replacement, shared) in [
        (source.replace("{ 1 }", "{ 2 }"), true),
        (source.replace("{ 1 }", "{ 12 }"), false),
        (source.replace("-> Int { 1 }", "-> Str { \"x\" }"), false),
        (source.replace("answer() ->", "renamed() ->"), false),
    ] {
        let mut next = modules.clone();
        next[0] = project::analyze_source("main", "main.wzi", replacement).unwrap();
        let mut next_archive = None;
        let reused = project::check_modules_recording_with_world_inner(
            &budget,
            &next,
            0,
            None,
            (archive.as_ref(), Some((&checked, &modules))),
            &counters,
            &mut next_archive,
        )
        .unwrap()
        .prepare_publish(&budget, Ok(()))
        .unwrap()
        .publish();
        assert_eq!(Arc::ptr_eq(&checked.world, &reused.world), shared);
        let fresh = project::check_modules(&next, 0).unwrap();
        assert_eq!(reused.module_tables(), fresh.module_tables());
        assert_eq!(reused.effects().fns, fresh.effects().fns);
    }
}

#[test]
fn world_reuse_proof_has_exact_and_abnormal_boundaries() {
    let source = "fn answer() -> Int { 1 }\nfn main() {}\n";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let mut next = modules.clone();
    next[0] =
        project::analyze_source("main", "main.wzi", source.replace("{ 1 }", "{ 2 }")).unwrap();
    let previous = WorldReuse {
        checked: &checked,
        previous_modules: &modules,
        modules: &next,
        fallback: None,
    };
    let run = |budget: &dyn Budget| {
        let world = previous
            .prepare(budget, 0, prelude_only(modules.len() - 1))?
            .unwrap();
        assert!(Arc::ptr_eq(&world, &checked.world));
        world.prepare_drop(&crate::check::types::materialize::Controlled(budget))?;
        budget.work(2)?;
        budget.poll()?;
        drop(world);
        Ok::<_, CompilerError>(())
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    run(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, succeeds) in [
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
        assert_eq!(run(&budget).is_ok(), succeeds);
    }
    let measured = Stops::new(None);
    run(&measured).unwrap();
    for admission in 1..=measured.admissions.get() {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((true, admission, stop)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget)));
            assert!(outcome.is_err() || outcome.unwrap().is_err());
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    for poll in 1..=measured.polls.get() {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((false, poll, stop)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget)));
            assert!(outcome.is_err() || outcome.unwrap().is_err());
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty())
    );
}

#[test]
fn changed_parameter_escape_property_refuses_world_reuse_at_identical_coordinates() {
    let source =
        "fn keep(f: fn() -> Int) -> fn() -> Int { g }\nfn g() -> Int { 1 }\nfn main() {}\n";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let old = project::check_modules(&modules, 0).unwrap();
    assert!(
        old.module_tables().iter().all(|v| v.diagnostics.is_empty()),
        "{:?}",
        old.module_tables()
            .iter()
            .flat_map(|v| &v.diagnostics)
            .collect::<Vec<_>>()
    );
    let mut next = modules.clone();
    next[0] =
        project::analyze_source("main", "main.wzi", source.replace("{ g }", "{ f }")).unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let previous = WorldReuse {
        checked: &old,
        previous_modules: &modules,
        modules: &next,
        fallback: None,
    };
    assert!(
        previous
            .prepare(&budget, 0, prelude_only(modules.len() - 1))
            .unwrap()
            .is_none()
    );
    let fresh = project::check_modules(&next, 0).unwrap();
    let old = old.world().fns.iter().find(|v| v.name == "keep").unwrap();
    let new = fresh.world().fns.iter().find(|v| v.name == "keep").unwrap();
    assert!(old.params[0].nonescaping);
    assert!(!new.params[0].nonescaping);
}

#[test]
fn stable_identity_same_owner_preserves_exact_and_distinct_owner_bills() {
    use identity::{Identity, Kind};
    let create = CompilerControl::new(CompilerProfile::default());
    let fields = ["m\u{f3}dulo", "name", "owner", "Int"];
    assert!(fields[0].len() > fields[0].chars().count());
    let left = Identity::create(
        &create,
        Kind::Function,
        fields[0],
        fields[1],
        fields[2],
        fields[3],
    )
    .unwrap();
    let right = Identity::create(
        &create,
        Kind::Function,
        fields[0],
        fields[1],
        fields[2],
        fields[3],
    )
    .unwrap();
    assert!(!std::sync::Arc::ptr_eq(&left, &right));
    let distinct_work = 1 + 4 + 2 * fields.iter().map(|field| field.len() as u64).sum::<u64>();
    for (other, work) in [(&left, 1), (&right, distinct_work)] {
        for (limit, succeeds) in [(work, true), (work - 1, false)] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work: limit,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = left.same(&budget, other);
            if succeeds {
                assert_eq!(result, Ok(true));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                let stopped = budget.usage();
                assert!(left.same(&budget, other).is_err());
                assert_eq!(budget.usage(), stopped);
            }
        }
    }
}

#[test]
fn stable_identity_comparison_preserves_every_charge_failure_boundary() {
    use identity::{Identity, Kind};
    struct ComparisonStops {
        control: CompilerControl,
        calls: std::cell::Cell<usize>,
        target: Option<(usize, Stop)>,
        stopped: std::cell::Cell<Option<CompilerUsage>>,
    }
    impl Budget for ComparisonStops {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            let index = self.calls.get() + 1;
            self.calls.set(index);
            if let Some((wanted, kind)) = self.target
                && index == wanted
            {
                self.stopped.set(Some(self.control.usage()));
                match kind {
                    Stop::Error => {
                        return Err(self.control.stop_error(CompilerError::Invalidated));
                    }
                    Stop::Cancel => {
                        self.control.cancel_handle().cancel();
                        return self.control.poll();
                    }
                    Stop::Panic => panic!("injected identity comparison stop"),
                }
            }
            self.control.charge(usage)
        }
        fn poll(&self) -> Result<(), CompilerError> {
            self.control.poll()
        }
        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }
        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }
    let create = CompilerControl::new(CompilerProfile::default());
    let left = Identity::create(
        &create,
        Kind::Function,
        "m\u{f3}dulo",
        "name",
        "owner",
        "Int",
    )
    .unwrap();
    let right = Identity::create(
        &create,
        Kind::Function,
        "m\u{f3}dulo",
        "name",
        "owner",
        "Int",
    )
    .unwrap();
    for other in [&left, &right] {
        let trace = ComparisonStops {
            control: CompilerControl::new(CompilerProfile::default()),
            calls: std::cell::Cell::new(0),
            target: None,
            stopped: std::cell::Cell::new(None),
        };
        assert_eq!(left.same(&trace, other), Ok(true));
        if std::sync::Arc::ptr_eq(&left, other) {
            assert_eq!(trace.calls.get(), 1);
        } else {
            assert!(trace.calls.get() > 1);
        }
        for index in 1..=trace.calls.get() {
            for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = ComparisonStops {
                    control: CompilerControl::new(CompilerProfile::default()),
                    calls: std::cell::Cell::new(0),
                    target: Some((index, kind)),
                    stopped: std::cell::Cell::new(None),
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    left.same(&budget, other)
                }));
                match (kind, result) {
                    (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (Stop::Panic, Err(_)) => {}
                    _ => panic!("unexpected identity comparison outcome at charge {index}"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
}
#[test]
fn request_mapping_reuses_only_the_same_retained_identity() {
    use identity::{Identity, Kind, Mappings};
    let budget = CompilerControl::new(CompilerProfile::default());
    let original = Identity::create(&budget, Kind::Function, "main", "f", "", "Int").unwrap();
    let equal = Identity::create(&budget, Kind::Function, "main", "f", "", "Int").unwrap();
    let mappings = Mappings::<usize>::new(&budget).unwrap();
    let calls = std::cell::Cell::new(0);
    for key in [&original, &original, &equal, &equal] {
        assert_eq!(
            mappings
                .resolve(&budget, key, || {
                    calls.set(calls.get() + 1);
                    Ok(Some(7))
                })
                .unwrap(),
            Some(7)
        );
    }
    assert_eq!(calls.get(), 2);
    let missing = Identity::create(&budget, Kind::Function, "main", "missing", "", "").unwrap();
    for _ in 0..2 {
        assert_eq!(
            mappings
                .resolve(&budget, &missing, || {
                    calls.set(calls.get() + 1);
                    Ok(None)
                })
                .unwrap(),
            None
        );
    }
    assert_eq!(calls.get(), 3);
    retire::finish(&budget, mappings, Ok(())).unwrap();
}

#[test]
fn request_mapping_restores_detached_storage_at_every_abnormal_boundary() {
    use identity::{Identity, Kind, Mappings};
    let setup = CompilerControl::new(CompilerProfile::default());
    let key = Identity::create(&setup, Kind::Function, "main", "f", "", "Int").unwrap();
    let trace = Stops::new(None);
    let mappings = Mappings::<usize>::new(&trace).unwrap();
    assert_eq!(
        mappings.resolve(&trace, &key, || Ok(Some(7))).unwrap(),
        Some(7)
    );
    assert_eq!(
        mappings
            .resolve(&trace, &key, || panic!("cached mapping recomputed"))
            .unwrap(),
        Some(7)
    );
    let _ = mappings.retirement_work_in(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|i| (true, i))
        .chain((1..=trace.polls.get()).map(|i| (false, i)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let mut retained = None;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                retained = Some(Mappings::<usize>::new(&budget)?);
                let mappings = retained.as_ref().unwrap();
                mappings.resolve(&budget, &key, || Ok(Some(7)))?;
                mappings.resolve(&budget, &key, || panic!("cached mapping recomputed"))?;
                mappings.retirement_work_in(&budget)?;
                Ok::<_, CompilerError>(())
            }));
            match (kind, result) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("mapping boundary admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            if let Some(mappings) = retained {
                assert_eq!(
                    mappings.resolve(&setup, &key, || Ok(Some(7))).unwrap(),
                    Some(7)
                );
                retire::finish(&setup, mappings, Ok(())).unwrap();
            }
        }
    }
}

#[test]
fn request_mapping_reentry_refuses_without_borrowing_across_work() {
    use identity::{Identity, Kind, Mappings};
    let budget = CompilerControl::new(CompilerProfile::default());
    let key = Identity::create(&budget, Kind::Function, "main", "f", "", "").unwrap();
    let mappings = Mappings::<usize>::new(&budget).unwrap();
    assert_eq!(
        mappings
            .resolve(&budget, &key, || {
                assert!(matches!(
                    mappings.resolve(
                        &CompilerControl::new(CompilerProfile::default()),
                        &key,
                        || Ok(Some(9))
                    ),
                    Err(CompilerError::Invalidated)
                ));
                Ok(Some(7))
            })
            .unwrap(),
        Some(7)
    );
    let fresh = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        mappings
            .resolve(&fresh, &key, || panic!("mapping lost after reentry"))
            .unwrap(),
        Some(7)
    );
    retire::finish(&fresh, mappings, Ok(())).unwrap();
}

#[test]
fn request_catalog_mapping_follows_constant_replacement_and_collision_checks() {
    let (_, checked, mut catalog) = evaluation_fixture();
    let budget = CompilerControl::new(CompilerProfile::default());
    let key = identity::Identity::share(&budget, &catalog.keys.constants[0]).unwrap();
    let previous = outline::Version::share(
        &budget,
        catalog.find_shared(&budget, &key).unwrap().unwrap(),
    )
    .unwrap();
    catalog
        .update_constant(&budget, checked.world(), 0, &crate::check::types::Ty::Int)
        .unwrap();
    let current = catalog.find_shared(&budget, &key).unwrap().unwrap();
    assert!(!Arc::ptr_eq(&previous, current));
    assert!(Arc::ptr_eq(
        current,
        catalog.find(&budget, &key).unwrap().unwrap()
    ));
    let mut collision =
        identity::Identity::create(&budget, key.kind, &key.module, "absent", "", "").unwrap();
    Arc::get_mut(&mut collision).unwrap().fingerprint = key.fingerprint;
    for _ in 0..2 {
        assert!(catalog.find_shared(&budget, &collision).unwrap().is_none());
    }
    retire::finish(&budget, previous, Ok(())).unwrap();
    retire::finish(&budget, catalog, Ok(())).unwrap();
}

#[test]
fn request_mapping_cold_warm_and_growth_have_exact_limits() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let keys = (0..12)
        .map(|i| {
            identity::Identity::create(
                &setup,
                identity::Kind::Function,
                "main",
                &i.to_string(),
                "",
                "",
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let run = |budget: &dyn Budget| {
        let mappings = identity::Mappings::<(usize, usize)>::new(budget)?;
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(
                mappings.resolve(budget, key, || Ok(Some((0, i))))?,
                Some((0, i))
            );
            assert_eq!(
                mappings.resolve(budget, key, || panic!("warm mapping recomputed"))?,
                Some((0, i))
            );
        }
        retire::finish(budget, mappings, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    run(&measured).unwrap();
    let usage = measured.usage();
    let exact = CompilerControl::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    run(&exact).unwrap();
    assert_eq!(exact.usage(), usage);
    for (work, storage) in [
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let limited = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        assert!(matches!(
            run(&limited),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn namespace_proofs_preserve_constant_versions_and_unbound_fallback() {
    let (modules, checked, unbound) = evaluation_fixture();
    let budget = CompilerControl::new(CompilerProfile::default());
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let mut bound =
        outline::Catalog::create_bound(&budget, &checked.world, &sources, &checked.const_tys)
            .unwrap();
    let capture = |catalog: &outline::Catalog| {
        let recorder = LookupRecorder::new(&budget).unwrap();
        recorder.value(&budget, checked.entry, "value").unwrap();
        recorder.value(&budget, checked.entry, "missing").unwrap();
        dependencies::Dependencies::capture(
            &budget,
            checked.world(),
            catalog,
            recorder.finish(&budget).unwrap(),
            &[&catalog.keys.constants[0]],
        )
        .unwrap()
        .unwrap()
    };
    let previous = capture(&bound);
    assert!(std::ptr::eq(
        previous.namespace_owner().unwrap().as_ptr(),
        checked.world()
    ));
    let anchor = bound.share_namespace(&budget, checked.world()).unwrap();
    assert!(
        bound
            .same_namespace(&budget, checked.world(), &anchor)
            .unwrap()
    );
    assert!(
        !unbound
            .same_namespace(&budget, checked.world(), &anchor)
            .unwrap()
    );
    let reuse = CompilerControl::new(CompilerProfile::default());
    assert!(previous.valid(&reuse, checked.world(), &bound).unwrap());
    let fallback = CompilerControl::new(CompilerProfile::default());
    assert!(
        previous
            .valid(&fallback, checked.world(), &unbound)
            .unwrap()
    );
    assert!(fallback.usage().work > reuse.usage().work);
    bound
        .update_constant(&budget, checked.world(), 0, &crate::check::types::Ty::Int)
        .unwrap();
    assert!(
        bound
            .same_namespace(&budget, checked.world(), &anchor)
            .unwrap()
    );
    assert!(!previous.valid(&budget, checked.world(), &bound).unwrap());
    let current = capture(&bound);
    assert!(current.valid(&budget, checked.world(), &bound).unwrap());
    let fresh = project::check_modules(&modules, 0).unwrap();
    assert!(
        bound
            .share_namespace(&budget, fresh.world())
            .unwrap()
            .is_none()
    );
    let recorder = LookupRecorder::new(&budget).unwrap();
    recorder.value(&budget, fresh.entry, "value").unwrap();
    let mismatched = dependencies::Dependencies::capture(
        &budget,
        fresh.world(),
        &bound,
        recorder.finish(&budget).unwrap(),
        &[],
    )
    .unwrap()
    .unwrap();
    assert!(mismatched.namespace_owner().is_none());
    assert!(mismatched.valid(&budget, fresh.world(), &bound).unwrap());
    retire::finish(&budget, mismatched, Ok(())).unwrap();
    retire::finish(&budget, anchor, Ok(())).unwrap();
    retire::finish(&budget, previous, Ok(())).unwrap();
    retire::finish(&budget, current, Ok(())).unwrap();
    retire::finish(&budget, bound, Ok(())).unwrap();
    retire::finish(&budget, unbound, Ok(())).unwrap();
}

#[test]
fn namespace_proofs_revalidate_negative_lookups_on_a_new_world() {
    let build = |source: &str| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.into()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        (modules, checked)
    };
    let (old_modules, old) = build(include_str!(
        "../../../tests/fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-01.wzi"
    ));
    let (new_modules, new) = build(include_str!(
        "../../../tests/fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-02.wzi"
    ));
    let budget = CompilerControl::new(CompilerProfile::default());
    let catalog = |modules: &[project::ModuleData], checked: &crate::check::Checked| {
        let sources = modules
            .iter()
            .map(|module| identity::SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect::<Vec<_>>();
        outline::Catalog::create_bound(&budget, &checked.world, &sources, &checked.const_tys)
            .unwrap()
    };
    let before = catalog(&old_modules, &old);
    let after = catalog(&new_modules, &new);
    let recorder = LookupRecorder::new(&budget).unwrap();
    recorder.value(&budget, old.entry, "missing").unwrap();
    let previous = dependencies::Dependencies::capture(
        &budget,
        old.world(),
        &before,
        recorder.finish(&budget).unwrap(),
        &[],
    )
    .unwrap()
    .unwrap();
    let anchor = before.share_namespace(&budget, old.world()).unwrap();
    assert!(!after.same_namespace(&budget, new.world(), &anchor).unwrap());
    assert!(previous.valid(&budget, old.world(), &before).unwrap());
    assert!(!previous.valid(&budget, new.world(), &after).unwrap());
    drop(old);
    assert_eq!(anchor.as_ref().unwrap().strong_count(), 0);
    assert!(!after.same_namespace(&budget, new.world(), &anchor).unwrap());
    retire::finish(&budget, anchor, Ok(())).unwrap();
    retire::finish(&budget, previous, Ok(())).unwrap();
    retire::finish(&budget, before, Ok(())).unwrap();
    retire::finish(&budget, after, Ok(())).unwrap();
}

#[test]
fn namespace_weak_owners_have_exact_and_abnormal_boundaries() {
    let (modules, checked, unbound) = evaluation_fixture();
    let setup = CompilerControl::new(CompilerProfile::default());
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let bound =
        outline::Catalog::create_bound(&setup, &checked.world, &sources, &checked.const_tys)
            .unwrap();
    let exercise = |budget: &dyn Budget| {
        let original = outline::bind_namespace(budget, Some(&checked.world))?;
        let empty = outline::bind_namespace(budget, None)?;
        assert!(empty.is_none());
        assert!(bound.same_namespace(budget, checked.world(), &original)?);
        let shared = bound.share_namespace(budget, checked.world())?;
        assert!(bound.same_namespace(budget, checked.world(), &shared)?);
        let absent = unbound.share_namespace(budget, checked.world())?;
        assert!(!bound.same_namespace(budget, checked.world(), &absent)?);
        retire::finish(budget, original, Ok(()))?;
        retire::finish(budget, shared, Ok(()))?;
        retire::finish(budget, absent, Ok(())).and_then(|()| retire::finish(budget, empty, Ok(())))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: (2 + 1 + 3 + 2) + 3 + (4 + 4 + 2 + 2),
            storage: 4 * crate::compiler_control::LOGICAL_NODE_BYTES
                + 2 * crate::compiler_control::LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );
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
        let result = exercise(&budget);
        if success {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected namespace owner boundary {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    retire::finish(&setup, bound, Ok(())).unwrap();
    retire::finish(&setup, unbound, Ok(())).unwrap();
}

#[test]
fn semantic_owner_increment_rejects_overflow_without_changing_the_count() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut count = u64::MAX;
    assert!(matches!(
        count_owner(&budget, &mut count),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(count, u64::MAX);
    assert_eq!(budget.usage().work, 1);
}

#[test]
fn semantic_owner_counts_keep_expired_weak_allocations_and_nested_bodies() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", include_str!("../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi").to_owned()).unwrap(),
    ])
    .unwrap();
    let setup = CompilerControl::new(CompilerProfile::default());
    let counters = InferenceCounters::default();
    let mut archive = None;
    let prepared = project::check_modules_recording_inner(
        &setup,
        &modules,
        0,
        None,
        None,
        &counters,
        &mut archive,
    )
    .unwrap();
    let checked = prepared.prepare_publish(&setup, Ok(())).unwrap().publish();
    let world = std::sync::Arc::downgrade(&checked.world);
    let archive = archive.unwrap();
    let mut before = RetainedSemanticOwners::default();
    archive.retained_owners(&setup, &mut before).unwrap();
    assert_eq!(before.archives, 1);
    assert_eq!(before.assembly_world_anchors, 1);
    assert!(before.namespace_anchors > 0);
    assert!(
        before.inference_bodies > archive.bodies.len() as u64,
        "determinism records own inference body handles too"
    );
    assert_eq!(before.frozen_bodies, before.inference_bodies);
    assert_eq!(before.inference_retirement_bills, before.inference_bodies);
    assert_eq!(before.linearity_retirement_bills, before.linearity_results);
    assert_eq!(before.effect_retirement_bills, before.effect_results);
    assert_eq!(before.reach_retirement_bills, before.reach_results);
    assert_eq!(
        before.determinism_retirement_bills,
        before.determinism_results
    );
    assert_eq!(
        before.projections,
        before.inference_bodies
            + before.linearity_results
            + before.effect_results
            + before.reach_results
            + before.determinism_results
    );
    drop(checked);
    assert_eq!(world.strong_count(), 0);
    let mut expired = RetainedSemanticOwners::default();
    archive.retained_owners(&setup, &mut expired).unwrap();
    assert_eq!(expired, before);
    archive.prepare_retirement(&setup).unwrap();
}

#[test]
fn projection_bindings_borrow_only_exact_live_world_and_coordinates() {
    use components::{BindingCollector, Coordinates, Projection};
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let budget = CompilerControl::new(CompilerProfile::default());
    let catalog =
        outline::Catalog::create_bound(&budget, &checked.world, &sources, &checked.const_tys)
            .unwrap();
    let coordinates =
        Coordinates::create(&budget, checked.world(), &catalog.keys, &sources).unwrap();
    let identity = Projection::identity_bindings(&budget, checked.world(), &coordinates).unwrap();
    let collector = BindingCollector::new(&budget).unwrap();
    let observer = |value| collector.observe(&budget, value);
    let copying = rebind::Rebinding {
        budget: &budget,
        bindings: &identity,
        module: STD_MODULES,
        observer: Some(&observer),
    };
    let mut copied = ModuleTables::default();
    copying
        .tables(
            &checked.module_tables()[0],
            &mut copied,
            &infer::TableStorage::default(),
        )
        .unwrap();
    let projection = collector
        .finish(
            &budget,
            checked.world(),
            &catalog,
            &coordinates,
            &catalog.keys.modules[STD_MODULES],
            crate::span::Span::new(0, source.len() as u32),
        )
        .unwrap();
    assert_eq!(copied, checked.module_tables()[0]);
    let copy = |view: &rebind::Bindings| {
        let copying = rebind::Rebinding {
            budget: &budget,
            bindings: view,
            module: STD_MODULES,
            observer: None,
        };
        let mut copied = ModuleTables::default();
        copying
            .tables(
                &checked.module_tables()[0],
                &mut copied,
                &infer::TableStorage::default(),
            )
            .unwrap();
        copied
    };
    let borrowed = projection
        .resolve_bindings(&budget, checked.world(), &catalog, &coordinates, &identity)
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(&*borrowed, &identity));
    assert_eq!(copy(&borrowed), checked.module_tables()[0]);
    let owned = projection
        .bindings(&budget, &catalog, &coordinates)
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&owned, &identity));
    assert_eq!(copy(&owned), copy(&borrowed));
    let new_coordinates =
        Coordinates::create(&budget, checked.world(), &catalog.keys, &sources).unwrap();
    let new_identity =
        Projection::identity_bindings(&budget, checked.world(), &new_coordinates).unwrap();
    let different_coordinates = projection
        .resolve_bindings(
            &budget,
            checked.world(),
            &catalog,
            &new_coordinates,
            &new_identity,
        )
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&*different_coordinates, &new_identity));
    assert_eq!(copy(&different_coordinates), checked.module_tables()[0]);
    let unbound =
        outline::Catalog::create(&budget, checked.world(), &sources, &checked.const_tys).unwrap();
    let absent = projection
        .resolve_bindings(&budget, checked.world(), &unbound, &coordinates, &identity)
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&*absent, &identity));
    assert_eq!(copy(&absent), checked.module_tables()[0]);
    let fresh = project::check_modules(&modules, 0).unwrap();
    let fresh_catalog =
        outline::Catalog::create_bound(&budget, &fresh.world, &sources, &fresh.const_tys).unwrap();
    let fresh_coordinates =
        Coordinates::create(&budget, fresh.world(), &fresh_catalog.keys, &sources).unwrap();
    let fresh_identity =
        Projection::identity_bindings(&budget, fresh.world(), &fresh_coordinates).unwrap();
    let different_world = projection
        .resolve_bindings(
            &budget,
            fresh.world(),
            &fresh_catalog,
            &fresh_coordinates,
            &fresh_identity,
        )
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&*different_world, &fresh_identity));
    assert_eq!(copy(&different_world), fresh.module_tables()[0]);
    retire::finish(&budget, borrowed, Ok(())).unwrap();
    retire::finish(&budget, owned, Ok(())).unwrap();
    retire::finish(&budget, different_coordinates, Ok(())).unwrap();
    retire::finish(&budget, absent, Ok(())).unwrap();
    retire::finish(&budget, different_world, Ok(())).unwrap();
    retire::finish(&budget, coordinates, Ok(())).unwrap();
    let expired_coordinates = projection
        .resolve_bindings(
            &budget,
            checked.world(),
            &catalog,
            &new_coordinates,
            &new_identity,
        )
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&*expired_coordinates, &new_identity));
    assert_eq!(copy(&expired_coordinates), checked.module_tables()[0]);
    retire::finish(&budget, expired_coordinates, Ok(())).unwrap();
    let weak = std::sync::Arc::downgrade(&checked.world);
    drop(checked);
    assert_eq!(weak.strong_count(), 0);
    let expired = projection
        .resolve_bindings(
            &budget,
            fresh.world(),
            &fresh_catalog,
            &fresh_coordinates,
            &fresh_identity,
        )
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&*expired, &fresh_identity));
    retire::finish(&budget, expired, Ok(())).unwrap();
    retire::finish(&budget, projection, Ok(())).unwrap();
    retire::finish(&budget, catalog, Ok(())).unwrap();
    retire::finish(&budget, unbound, Ok(())).unwrap();
    retire::finish(&budget, new_coordinates, Ok(())).unwrap();
    retire::finish(&budget, identity, Ok(())).unwrap();
    retire::finish(&budget, new_identity, Ok(())).unwrap();
    retire::finish(&budget, fresh_catalog, Ok(())).unwrap();
    retire::finish(&budget, fresh_coordinates, Ok(())).unwrap();
    retire::finish(&budget, fresh_identity, Ok(())).unwrap();
}

#[test]
fn projection_weak_capture_and_borrowed_or_owned_carriers_have_exact_abnormal_boundaries() {
    use components::{BindingCollector, Coordinates, Projection};
    let (modules, checked, unbound) = evaluation_fixture();
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let setup = CompilerControl::new(CompilerProfile::default());
    let catalog =
        outline::Catalog::create_bound(&setup, &checked.world, &sources, &checked.const_tys)
            .unwrap();
    let coordinates =
        Coordinates::create(&setup, checked.world(), &catalog.keys, &sources).unwrap();
    let identity = Projection::identity_bindings(&setup, checked.world(), &coordinates).unwrap();
    for bound in [true, false] {
        let catalog = if bound { &catalog } else { &unbound };
        let exercise = |budget: &dyn Budget| {
            let collector = BindingCollector::new(budget)?;
            let projection = collector.finish(
                budget,
                checked.world(),
                catalog,
                &coordinates,
                &catalog.keys.modules[STD_MODULES],
                crate::span::Span::new(0, modules[0].source.len() as u32),
            )?;
            let view = projection
                .resolve_bindings(budget, checked.world(), catalog, &coordinates, &identity)?
                .expect("empty projections always bind");
            assert_eq!(std::ptr::eq(&*view, &identity), bound);
            retire::finish(budget, view, Ok(()))?;
            retire::finish(budget, projection, Ok(()))
        };
        let measured = CompilerControl::new(CompilerProfile::default());
        exercise(&measured).unwrap();
        let usage = measured.usage();
        assert_eq!(
            usage,
            CompilerUsage {
                work: if bound { 29 } else { 55 },
                storage: (if bound { 7 } else { 17 }) * crate::compiler_control::LOGICAL_NODE_BYTES
                    + 2 * crate::compiler_control::LOGICAL_SLOT_BYTES,
                ..CompilerUsage::default()
            }
        );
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
            let result = exercise(&budget);
            if success {
                assert_eq!(result, Ok(()));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        let trace = Stops::new(None);
        exercise(&trace).unwrap();
        for (admission, index) in (1..=trace.admissions.get())
            .map(|index| (true, index))
            .chain((1..=trace.polls.get()).map(|index| (false, index)))
        {
            for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = Stops::new(Some((admission, index, kind)));
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
                match (kind, outcome) {
                    (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (Stop::Panic, Err(_)) => {}
                    _ => panic!("unexpected projection owner exit {admission}/{index}"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
    retire::finish(&setup, catalog, Ok(())).unwrap();
    retire::finish(&setup, unbound, Ok(())).unwrap();
    retire::finish(&setup, coordinates, Ok(())).unwrap();
    retire::finish(&setup, identity, Ok(())).unwrap();
}

#[test]
fn initial_catalogs_reuse_only_live_world_coordinates_and_complete_initial_types() {
    use crate::check::types::Ty;
    use components::Coordinates;
    let (modules, checked, unbound) = evaluation_fixture();
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut catalog =
        outline::Catalog::create_bound(&budget, &checked.world, &sources, &checked.const_tys)
            .unwrap();
    let coordinates =
        Coordinates::create(&budget, checked.world(), &catalog.keys, &sources).unwrap();
    let data = coordinates.share_data(&budget).unwrap();
    let captured = catalog
        .capture_initial(&budget, checked.world(), &coordinates)
        .unwrap()
        .unwrap();
    let constant = catalog
        .keys
        .constants
        .iter()
        .position(|key| key.name == "value")
        .unwrap();
    let key = identity::Identity::share(&budget, &catalog.keys.constants[constant]).unwrap();
    let original = outline::Version::share(
        &budget,
        catalog.find_shared(&budget, &key).unwrap().unwrap(),
    )
    .unwrap();
    catalog
        .update_constant(&budget, checked.world(), constant, &Ty::Int)
        .unwrap();
    assert!(
        !original
            .outline
            .same(
                &budget,
                &catalog.find_shared(&budget, &key).unwrap().unwrap().outline
            )
            .unwrap()
    );
    let mut reused = captured
        .reuse(&budget, checked.world(), &data, &checked.const_tys)
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(&catalog.keys, &reused.keys));
    assert!(Arc::ptr_eq(
        &original,
        reused.find_shared(&budget, &key).unwrap().unwrap()
    ));
    reused
        .update_constant(&budget, checked.world(), constant, &Ty::Int)
        .unwrap();
    assert!(!Arc::ptr_eq(
        &original,
        reused.find_shared(&budget, &key).unwrap().unwrap()
    ));
    assert!(
        catalog
            .find_shared(&budget, &key)
            .unwrap()
            .unwrap()
            .outline
            .same(
                &budget,
                &reused.find_shared(&budget, &key).unwrap().unwrap().outline
            )
            .unwrap()
    );
    let again = captured
        .reuse(&budget, checked.world(), &data, &checked.const_tys)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(
        &original,
        again.find_shared(&budget, &key).unwrap().unwrap()
    ));
    let mut wrong_types = checked
        .const_tys
        .iter()
        .map(|ty| ty.copy_in(&budget).unwrap())
        .collect::<Vec<_>>();
    let previous = std::mem::replace(&mut wrong_types[constant], Ty::Int);
    retire::finish(&budget, previous, Ok(())).unwrap();
    assert!(
        captured
            .reuse(&budget, checked.world(), &data, &wrong_types)
            .unwrap()
            .is_none()
    );
    assert!(
        captured
            .reuse(&budget, checked.world(), &data, &[])
            .unwrap()
            .is_none()
    );
    assert!(
        unbound
            .capture_initial(&budget, checked.world(), &coordinates)
            .unwrap()
            .is_none()
    );
    let fresh_coordinates =
        Coordinates::create(&budget, checked.world(), &catalog.keys, &sources).unwrap();
    let fresh_data = fresh_coordinates.share_data(&budget).unwrap();
    assert!(
        captured
            .reuse(&budget, checked.world(), &fresh_data, &checked.const_tys)
            .unwrap()
            .is_none()
    );
    let fresh = project::check_modules(&modules, 0).unwrap();
    assert!(
        catalog
            .capture_initial(&budget, fresh.world(), &coordinates)
            .unwrap()
            .is_none()
    );
    assert!(
        captured
            .reuse(&budget, fresh.world(), &data, &checked.const_tys)
            .unwrap()
            .is_none()
    );
    retire::finish(&budget, data, Ok(())).unwrap();
    retire::finish(&budget, coordinates, Ok(())).unwrap();
    assert!(
        captured
            .reuse(&budget, checked.world(), &fresh_data, &checked.const_tys)
            .unwrap()
            .is_none()
    );
    let mut before = RetainedSemanticOwners::default();
    captured.retained_owners(&budget, &mut before).unwrap();
    assert!(before.initial_catalog_versions > 0);
    let weak = Arc::downgrade(&checked.world);
    drop(checked);
    assert_eq!(weak.strong_count(), 0);
    let mut expired = RetainedSemanticOwners::default();
    captured.retained_owners(&budget, &mut expired).unwrap();
    assert_eq!(before, expired);
    assert!(
        captured
            .reuse(&budget, fresh.world(), &fresh_data, &fresh.const_tys)
            .unwrap()
            .is_none()
    );
    for catalog in [catalog, reused, again, unbound] {
        retire::finish(&budget, catalog, Ok(())).unwrap();
    }
    retire::finish(&budget, captured, Ok(())).unwrap();
    retire::finish(&budget, original, Ok(())).unwrap();
    retire::finish(&budget, key, Ok(())).unwrap();
    retire::finish(&budget, wrong_types, Ok(())).unwrap();
    retire::finish(&budget, fresh_coordinates, Ok(())).unwrap();
    retire::finish(&budget, fresh_data, Ok(())).unwrap();
}

#[test]
fn initial_catalog_construction_capture_and_reuse_have_exact_abnormal_boundaries() {
    use crate::check::types::Ty;
    use components::Coordinates;
    let world = Arc::new(crate::check::world::World::default());
    let setup = CompilerControl::new(CompilerProfile::default());
    let types = vec![Ty::Bool, Ty::List(Box::new(Ty::Int))];
    let original = outline::Catalog::create_bound(&setup, &world, &[], &types).unwrap();
    let coordinates = Coordinates::create(&setup, &world, &original.keys, &[]).unwrap();
    let data = coordinates.share_data(&setup).unwrap();
    for bound in [true, false] {
        let exercise = |budget: &dyn Budget| {
            let catalog = if bound {
                outline::Catalog::create_bound(budget, &world, &[], &types)?
            } else {
                outline::Catalog::create(budget, &world, &[], &types)?
            };
            let captured = catalog.capture_initial(budget, &world, &coordinates)?;
            assert_eq!(captured.is_some(), bound);
            if let Some(captured) = &captured {
                let reused = captured.reuse(budget, &world, &data, &types)?.unwrap();
                let mut counts = RetainedSemanticOwners::default();
                captured.retained_owners(budget, &mut counts)?;
                assert_eq!(counts.initial_catalogs, 1);
                assert_eq!(counts.catalog_facts, 1);
                assert_eq!(counts.catalog_world_anchors, 1);
                assert_eq!(counts.catalog_coordinate_anchors, 1);
                retire::finish(budget, reused, Ok(()))?;
            }
            retire::finish(budget, captured, Ok(()))?;
            retire::finish(budget, catalog, Ok(()))
        };
        let measured = CompilerControl::new(CompilerProfile::default());
        exercise(&measured).unwrap();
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
            let result = exercise(&budget);
            if success {
                assert_eq!(result, Ok(()));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        let trace = Stops::new(None);
        exercise(&trace).unwrap();
        for (admission, index) in (1..=trace.admissions.get())
            .map(|index| (true, index))
            .chain((1..=trace.polls.get()).map(|index| (false, index)))
        {
            for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = Stops::new(Some((admission, index, kind)));
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
                match (kind, outcome) {
                    (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (Stop::Panic, Err(_)) => {}
                    _ => panic!("unexpected initial catalog owner exit {admission}/{index}"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
    let captured = original
        .capture_initial(&setup, &world, &coordinates)
        .unwrap()
        .unwrap();
    let wrong = vec![Ty::Bool, Ty::List(Box::new(Ty::Bool))];
    assert!(
        captured
            .reuse(&setup, &world, &data, &wrong)
            .unwrap()
            .is_none()
    );
    retire::finish(&setup, original, Ok(())).unwrap();
    retire::finish(&setup, captured, Ok(())).unwrap();
    retire::finish(&setup, data, Ok(())).unwrap();
    retire::finish(&setup, coordinates, Ok(())).unwrap();
}

#[test]
fn initial_catalog_request_replacements_preserve_versions_on_all_abnormal_exits() {
    use crate::check::types::Ty;
    use components::Coordinates;
    let (modules, checked, unbound) = evaluation_fixture();
    let sources = modules
        .iter()
        .map(|module| identity::SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let setup = CompilerControl::new(CompilerProfile::default());
    let catalog =
        outline::Catalog::create_bound(&setup, &checked.world, &sources, &checked.const_tys)
            .unwrap();
    let coordinates =
        Coordinates::create(&setup, checked.world(), &catalog.keys, &sources).unwrap();
    let data = coordinates.share_data(&setup).unwrap();
    let captured = catalog
        .capture_initial(&setup, checked.world(), &coordinates)
        .unwrap()
        .unwrap();
    let constant = catalog
        .keys
        .constants
        .iter()
        .position(|key| key.name == "value")
        .unwrap();
    let key = &catalog.keys.constants[constant];
    let original = catalog.find_shared(&setup, key).unwrap().unwrap();
    let exercise = |budget: &dyn Budget| {
        let mut request = captured
            .reuse(budget, checked.world(), &data, &checked.const_tys)?
            .unwrap();
        request.update_constant(budget, checked.world(), constant, &Ty::Int)?;
        assert!(!Arc::ptr_eq(
            original,
            request.find_shared(budget, key)?.unwrap()
        ));
        assert!(
            !original
                .outline
                .same(budget, &request.find_shared(budget, key)?.unwrap().outline)?
        );
        request.update_constant(budget, checked.world(), constant, &Ty::Bool)?;
        assert!(
            original
                .outline
                .same(budget, &request.find_shared(budget, key)?.unwrap().outline)?
        );
        assert!(!Arc::ptr_eq(
            original,
            request.find_shared(budget, key)?.unwrap()
        ));
        retire::finish(budget, request, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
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
        let result = exercise(&budget);
        if success {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (Stop::Panic, Err(_)) => {}
                _ => panic!("unexpected replacement owner exit {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            assert!(Arc::ptr_eq(
                original,
                catalog.find_shared(&setup, key).unwrap().unwrap()
            ));
        }
    }
    let fresh = captured
        .reuse(&setup, checked.world(), &data, &checked.const_tys)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(
        original,
        fresh.find_shared(&setup, key).unwrap().unwrap()
    ));
    retire::finish(&setup, fresh, Ok(())).unwrap();
    retire::finish(&setup, catalog, Ok(())).unwrap();
    retire::finish(&setup, captured, Ok(())).unwrap();
    retire::finish(&setup, unbound, Ok(())).unwrap();
    retire::finish(&setup, coordinates, Ok(())).unwrap();
    retire::finish(&setup, data, Ok(())).unwrap();
}

fn prelude_only(prelude: usize) -> crate::check::StandardModules {
    crate::check::StandardModules {
        prelude,
        json: None,
    }
}
