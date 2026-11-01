use super::*;

use crate::check::definitions::components;

struct DirectAssemblyFixture {
    published: ModuleTables,
    source: ModuleTables,
    expected: ModuleTables,
    bindings: rebind::Bindings,
}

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
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = if boundary == 2 {
                Stops::new_charge(index, kind)
            } else {
                Stops::new(Some((boundary == 0, index, kind)))
            };
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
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
        session.edit("main.wzi", &source(edit)).unwrap();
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

fn assemble_main(
    budget: &dyn Budget,
    checked: &crate::check::Checked,
    module: &project::ModuleData,
) -> Result<ModuleTables, CompilerError> {
    let id = checked.main_fn().unwrap();
    let mut target = ModuleTables::default();
    let target_storage = infer::TableStorage::default();
    let ((), body) = BodyResult::check(budget, |tables, storage| {
        infer::check_fn_body(
            infer::BodyInput {
                budget,
                world: checked.world(),
                module_id: checked.world().fn_info(id).module,
                ast: module.ast(),
                const_tys: &checked.const_tys,
                tables,
                table_storage: storage,
                lookups: None,
            },
            id,
        )
        .map(|tables| ((), tables))
    })?;
    body.assemble(budget, &mut target, &target_storage)?;
    Ok(target)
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
        declaration: Span::new(3, 4),
        visible_from: 4,
        over: Span::new(0, 100),
        assignable: false,
        parameter: false,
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

fn prelude_only(prelude: usize) -> crate::check::StandardModules {
    crate::check::StandardModules {
        prelude,
        json: None,
    }
}

#[test]
fn frozen_phase_bills_cover_full_fields_shared_occurrences_and_expired_anchors() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut archive = None;
    let checked = project::check_loaded_recording_afresh(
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
                    globals::share_handle,
                    controls,
                );
            }
            if let Some(owner) = &entry.effects {
                totals[1] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::share_handle,
                    controls,
                );
            }
            if let Some(owner) = &entry.reach {
                totals[2] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::share_handle,
                    controls,
                );
            }
            if let Some(owner) = &entry.determinism {
                totals[3] += phase_bill(
                    owner,
                    owner.fields(),
                    owner.captured_work(),
                    globals::share_handle,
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

#[test]
fn immutable_archive_retirement_bills_payload_with_exact_and_abnormal_boundaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", "fn main() {}\n".into()).unwrap(),
    ])
    .unwrap();
    let initial = CompilerControl::new(CompilerProfile::default());
    let counters = InferenceCounters::default();
    let mut archive = None;
    let checked = project::check_loaded_recording_afresh(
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
            for kind in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = Stops::new(Some((admission, index, kind)));
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    archive.prepare_retirement(&budget)
                }));
                match (kind, result) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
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
    let checked = project::check_loaded_recording_afresh(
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
            components::BodySite {
                context: components::BindingContext {
                    world: checked.world(),
                    catalog,
                    coordinates,
                    bindings,
                },
                module: STD_MODULES,
                key: entry.result.key(),
                span: entry.span,
            },
            copied,
            crate::check::linear::ModuleOutput::rebound,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let effects = &entry.effects.as_ref().unwrap().result();
        let copied = effects.rebound(&rebinding)?;
        let mut dependencies = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut dependencies, &mut 0, effects.calls.len())?;
        for callee in &effects.calls {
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
            components::BodySite {
                context: components::BindingContext {
                    world: checked.world(),
                    catalog,
                    coordinates,
                    bindings,
                },
                module: STD_MODULES,
                key: entry.result.key(),
                span: entry.span,
            },
            copied,
            dependencies,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let copied = entry.reach.as_ref().unwrap().result().rebound(&rebinding)?;
        let (assembly, stored) = globals::StoredReach::prepare(
            budget,
            components::BodySite {
                context: components::BindingContext {
                    world: checked.world(),
                    catalog,
                    coordinates,
                    bindings,
                },
                module: STD_MODULES,
                key: entry.result.key(),
                span: entry.span,
            },
            copied,
            crate::check::determinism::ReachResult::rebound,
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
        for callee in &copied.reads.bodies {
            budget.nodes(1)?;
            let owner = RetirementPermit::new(budget, 2)?;
            let key = &catalog.keys.functions[callee.0 as usize];
            let position = archive.find_position(budget, key)?.unwrap();
            let body = body::StoredBody::share(budget, &archive.bodies[position].result)?;
            bodies.push(owner.create(|| (*callee, body)).into_inner());
        }
        let mut effects = retire::admit(budget, 1, Vec::new)?;
        reserve_vec(budget, &mut effects, &mut 0, copied.reads.effects.len())?;
        for callee in &copied.reads.effects {
            budget.nodes(2)?;
            let owner = RetirementPermit::new(budget, 2)?;
            let summary = checked.effects().fns[callee.0 as usize].copy_in(budget)?;
            effects.push(owner.create(|| (*callee, summary)).into_inner());
        }
        let (assembly, stored) = globals::StoredDiagnostics::prepare(
            budget,
            components::BodySite {
                context: components::BindingContext {
                    world: checked.world(),
                    catalog,
                    coordinates,
                    bindings,
                },
                module: STD_MODULES,
                key: entry.result.key(),
                span: entry.span,
            },
            copied,
            bodies,
            effects,
        )?;
        retire::finish(budget, assembly, Ok(()))?;
        retire::finish(budget, stored, Ok(()))?;
        let mut current = InferenceArchive::new(budget)?;
        let mut capacities = ArchiveCapacities::default();
        current.push(
            budget,
            body::StoredBody::share(budget, &entry.result)?,
            entry.span,
            &mut capacities,
        )?;
        current.bodies[0].linearity = Some(globals::share_handle(
            budget,
            entry.linearity.as_ref().unwrap(),
        )?);
        for callee in &entry.determinism.as_ref().unwrap().result().reads.bodies {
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
        let mut pass = globals::AnalysisPass {
            context: components::BindingContext {
                world: checked.world(),
                catalog,
                coordinates,
                bindings,
            },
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
        let formula = globals::AnalysisPass::shape_formula(budget, false, params)?;
        let empty = retire::admit(budget, 1, Vec::new)?;
        let dependency = globals::AnalysisPass::shape_formula(budget, false, empty)?;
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
        let catalog = Catalog::new_in(&setup, checked.world(), &sources, &checked.const_tys)?;
        let coordinates = Coordinates::new_in(&setup, checked.world(), &catalog.keys, &sources)?;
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
            for kind in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = Stops::new(Some((admission, index, kind)));
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget, warm)));
                match (kind, result) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected global rebinding outcome"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
        for index in 1..=trace.charges.get() {
            for kind in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = Stops::new_charge(index, kind);
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget, warm)));
                match (kind, result) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected global charge outcome"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
}

#[test]
fn immutable_body_reuse_rebinds_nominals_calls_defaults_patterns_and_spans() {
    fn sources(modules: &[project::ModuleData]) -> Vec<SourceModule<'_>> {
        modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect()
    }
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
        Catalog::new_in(&budget, left.world(), &left_sources, &left.const_tys).unwrap();
    let right_catalog =
        Catalog::new_in(&budget, right.world(), &right_sources, &right.const_tys).unwrap();
    let left_coordinates =
        Coordinates::new_in(&budget, left.world(), &left_catalog.keys, &left_sources).unwrap();
    let right_coordinates =
        Coordinates::new_in(&budget, right.world(), &right_catalog.keys, &right_sources).unwrap();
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
    let ((), body) = BodyResult::check(&budget, |tables, storage| {
        infer::check_fn_body(
            infer::BodyInput {
                budget: &budget,
                world: left.world(),
                module_id: ModuleId(STD_MODULES as u32),
                ast: left_modules[0].ast(),
                const_tys: &left.const_tys,
                tables,
                table_storage: storage,
                lookups: Some(&events),
            },
            FnId(left_index as u32),
        )
        .map(|tables| ((), tables))
    })
    .unwrap();
    let mut left_tables = ModuleTables::default();
    let stored = StoredBody::prepare(
        &budget,
        components::BodySite {
            context: components::BindingContext {
                world: left.world(),
                catalog: &left_catalog,
                coordinates: &left_coordinates,
                bindings: &identity,
            },
            module: STD_MODULES,
            key: &left_catalog.keys.functions[left_index],
            span: left.world().fns[left_index].span,
        },
        &left_modules[0].source,
        body::CheckedBody {
            body,
            events: events.finish(&budget).unwrap(),
            constant_ty: None,
        },
        &mut left_tables,
        &infer::TableStorage::default(),
    )
    .unwrap();

    let storage = infer::TableStorage::default();
    assert_eq!(
        left_tables,
        infer::check_fn_body(
            infer::BodyInput {
                budget: &budget,
                world: left.world(),
                module_id: ModuleId(STD_MODULES as u32),
                ast: left_modules[0].ast(),
                const_tys: &left.const_tys,
                tables: ModuleTables::default(),
                table_storage: &storage,
                lookups: None
            },
            FnId(left_index as u32)
        )
        .unwrap()
    );
    let mut actual = ModuleTables::default();
    stored
        .reuse(
            &budget,
            components::BindingContext {
                world: right.world(),
                catalog: &right_catalog,
                coordinates: &right_coordinates,
                bindings: &right_identity,
            },
            &right_modules[0].source,
            right.world().fns[right_index].span,
            &mut actual,
            &infer::TableStorage::default(),
        )
        .unwrap()
        .expect("unchanged body and semantic dependencies");
    let shared = StoredBody::share(&budget, &stored).unwrap();
    assert!(std::sync::Arc::ptr_eq(&stored, &shared));

    let storage = infer::TableStorage::default();
    let expected = infer::check_fn_body(
        infer::BodyInput {
            budget: &budget,
            world: right.world(),
            module_id: ModuleId(STD_MODULES as u32),
            ast: right_modules[0].ast(),
            const_tys: &right.const_tys,
            tables: ModuleTables::default(),
            table_storage: &storage,
            lookups: None,
        },
        FnId(right_index as u32),
    )
    .unwrap();
    assert_eq!(actual, expected);
    retire::finish(&budget, right_identity, Ok(())).unwrap();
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
                "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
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
    let storage = infer::TableStorage::default();
    let recorded = infer::check_fn_body(
        infer::BodyInput {
            budget: &budget,
            world,
            module_id: ModuleId(STD_MODULES as u32),
            ast: modules[0].ast(),
            const_tys: &checked.const_tys,
            tables: ModuleTables::default(),
            table_storage: &storage,
            lookups: Some(&lookups),
        },
        FnId(index as u32),
    )
    .unwrap();
    let storage = infer::TableStorage::default();
    let fresh = infer::check_fn_body(
        infer::BodyInput {
            budget: &budget,
            world,
            module_id: ModuleId(STD_MODULES as u32),
            ast: modules[0].ast(),
            const_tys: &checked.const_tys,
            tables: ModuleTables::default(),
            table_storage: &storage,
            lookups: None,
        },
        FnId(index as u32),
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
            outline::Catalog::new_in(&budget, world, &sources, &checked.const_tys).unwrap();
        let coordinates =
            components::Coordinates::new_in(&budget, world, &catalog.keys, &sources).unwrap();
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
                fn immutable_snapshot<T: Send + Sync>(_: &T) {}
                let remap = rebind::Rebinding {
                    observer: None,
                    budget: &budget,
                    bindings,
                    module: STD_MODULES + index,
                };
                let ((), body) = BodyResult::check(&budget, |mut tables, storage| {
                    remap.tables(expected, &mut tables, storage)?;
                    Ok(((), tables))
                })
                .unwrap();
                let frozen = body.freeze(&budget).unwrap();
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
fn independent_inference_results_equal_cumulative_tables() {
    for source in SOURCES {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", (*source).to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut cumulative = ModuleTables::default();
        let cumulative_storage = infer::TableStorage::default();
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
            let (expected, next) = infer::check_const_body(
                infer::BodyInput {
                    budget: &budget,
                    world,
                    module_id: module,
                    ast,
                    const_tys: &checked.const_tys,
                    tables: cumulative,
                    table_storage: &cumulative_storage,
                    lookups: None,
                },
                *id,
                info.value,
            )
            .unwrap();
            cumulative = next;
            let (actual, body) = BodyResult::check(&budget, |tables, storage| {
                infer::check_const_body(
                    infer::BodyInput {
                        budget: &budget,
                        world,
                        module_id: module,
                        ast,
                        const_tys: &checked.const_tys,
                        tables,
                        table_storage: storage,
                        lookups: None,
                    },
                    *id,
                    info.value,
                )
            })
            .unwrap();
            assert_eq!(actual.transfer(), expected.transfer());
            body.assemble(&budget, &mut assembled, &assembled_storage)
                .unwrap();
        }
        for (index, info) in world.fns.iter().enumerate() {
            if info.module != module {
                continue;
            }
            let id = FnId(index as u32);
            cumulative = infer::check_fn_body(
                infer::BodyInput {
                    budget: &budget,
                    world,
                    module_id: module,
                    ast,
                    const_tys: &checked.const_tys,
                    tables: cumulative,
                    table_storage: &cumulative_storage,
                    lookups: None,
                },
                id,
            )
            .unwrap();
            let ((), body) = BodyResult::check(&budget, |tables, storage| {
                infer::check_fn_body(
                    infer::BodyInput {
                        budget: &budget,
                        world,
                        module_id: module,
                        ast,
                        const_tys: &checked.const_tys,
                        tables,
                        table_storage: storage,
                        lookups: None,
                    },
                    id,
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
            cumulative = infer::check_test_body(
                infer::BodyInput {
                    budget: &budget,
                    world,
                    module_id: module,
                    ast,
                    const_tys: &checked.const_tys,
                    tables: cumulative,
                    table_storage: &cumulative_storage,
                    lookups: None,
                },
                index,
            )
            .unwrap();
            let ((), body) = BodyResult::check(&budget, |tables, storage| {
                infer::check_test_body(
                    infer::BodyInput {
                        budget: &budget,
                        world,
                        module_id: module,
                        ast,
                        const_tys: &checked.const_tys,
                        tables,
                        table_storage: storage,
                        lookups: None,
                    },
                    index,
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
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                assemble_main(&budget, &checked, &modules[0])
            }));
            match (kind, result) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected outcome at admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}

#[test]
fn determinism_diagnostic_modules_rebind_after_module_reordering() {
    let helper = include_str!("../../../../tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi").replace("fn helper", "pub fn helper").replace("fn main", "pub fn probe");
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
    let old = project::check_loaded_recording_afresh(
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
    let reused = project::check_loaded_recording_afresh(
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
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                direct_assembly_into_nonempty(&budget, &fixture, false)
            }));
            match (kind, result) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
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
    let checked = project::check_loaded_recording_afresh(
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
        let reused = project::check_loaded_recording(
            &budget,
            &next,
            0,
            None,
            project::PreviousCheck {
                archive: archive.as_ref(),
                world: Some((&checked, &modules)),
            },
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
            .reusable_world(budget, 0, prelude_only(modules.len() - 1))?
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
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((true, admission, stop)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&budget)));
            assert!(outcome.is_err() || outcome.unwrap().is_err());
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    for poll in 1..=measured.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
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
        old.module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty()),
        "{:?}",
        old.module_tables()
            .iter()
            .flat_map(|table| &table.diagnostics)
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
            .reusable_world(&budget, 0, prelude_only(modules.len() - 1))
            .unwrap()
            .is_none()
    );
    let fresh = project::check_modules(&next, 0).unwrap();
    let old = old.world().fns.iter().find(|v| v.name == "keep").unwrap();
    let new = fresh.world().fns.iter().find(|v| v.name == "keep").unwrap();
    assert!(old.params[0].nonescaping);
    assert!(!new.params[0].nonescaping);
}
