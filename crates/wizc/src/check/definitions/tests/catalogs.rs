use super::*;

use crate::check::definitions::components;

struct EvaluationCallbacks<'budget> {
    budget: &'budget dyn Budget,
    catalog: &'budget outline::Catalog,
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
    catalog.replace_constant(budget, checked.world(), 0, &crate::check::types::Ty::Int)?;
    assert!(!first.valid(budget, checked.world(), &catalog)?);
    assert!(!second.valid(budget, checked.world(), &catalog)?);
    retire::finish(budget, first, Ok(()))?;
    retire::finish(budget, second, Ok(()))?;
    retire::finish(budget, catalog, Ok(()))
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
        .replace_constant(&budget, checked.world(), 0, &crate::check::types::Ty::Int)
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
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                evaluate_request_owners(&budget, &checked, &catalog, &previous)
            }));
            match (kind, outcome) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("request evaluation failed at an unexpected boundary"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    retire::finish(&setup, previous, Ok(())).unwrap();
    retire::finish(&setup, catalog, Ok(())).unwrap();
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
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                capture_evaluation_transaction(&budget, &checked, &modules)
            }));
            match (kind, outcome) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("capture transaction failed at an unexpected boundary"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    assert_eq!(checked.const_tys, [crate::check::types::Ty::Bool]);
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
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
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
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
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
        .replace_constant(&budget, checked.world(), 0, &crate::check::types::Ty::Int)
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
        .map(|index| {
            identity::Identity::create(
                &setup,
                identity::Kind::Function,
                "main",
                &index.to_string(),
                "",
                "",
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let run = |budget: &dyn Budget| {
        let mappings = identity::Mappings::<(usize, usize)>::new(budget)?;
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(
                mappings.resolve(budget, key, || Ok(Some((0, index))))?,
                Some((0, index))
            );
            assert_eq!(
                mappings.resolve(budget, key, || panic!("warm mapping recomputed"))?,
                Some((0, index))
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
        outline::Catalog::new_bound(&budget, &checked.world, &sources, &checked.const_tys).unwrap();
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
        .replace_constant(&budget, checked.world(), constant, &Ty::Int)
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
    assert!(std::ptr::eq(
        &raw const catalog.keys,
        &raw const reused.keys
    ));
    assert!(Arc::ptr_eq(
        &original,
        reused.find_shared(&budget, &key).unwrap().unwrap()
    ));
    reused
        .replace_constant(&budget, checked.world(), constant, &Ty::Int)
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
    let original = outline::Catalog::new_bound(&setup, &world, &[], &types).unwrap();
    let coordinates = Coordinates::create(&setup, &world, &original.keys, &[]).unwrap();
    let data = coordinates.share_data(&setup).unwrap();
    for bound in [true, false] {
        let exercise = |budget: &dyn Budget| {
            let catalog = if bound {
                outline::Catalog::new_bound(budget, &world, &[], &types)?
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
            for kind in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = Stops::new(Some((admission, index, kind)));
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
                match (kind, outcome) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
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
        outline::Catalog::new_bound(&setup, &checked.world, &sources, &checked.const_tys).unwrap();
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
        request.replace_constant(budget, checked.world(), constant, &Ty::Int)?;
        assert!(!Arc::ptr_eq(
            original,
            request.find_shared(budget, key)?.unwrap()
        ));
        assert!(
            !original
                .outline
                .same(budget, &request.find_shared(budget, key)?.unwrap().outline)?
        );
        request.replace_constant(budget, checked.world(), constant, &Ty::Bool)?;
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
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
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
