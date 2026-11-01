use super::*;

use crate::check::definitions::components;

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
        outline::Catalog::new_bound(&budget, &checked.world, &sources, &checked.const_tys).unwrap();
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
            .same_namespace(&budget, checked.world(), anchor.as_ref())
            .unwrap()
    );
    assert!(
        !unbound
            .same_namespace(&budget, checked.world(), anchor.as_ref())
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
        .replace_constant(&budget, checked.world(), 0, &crate::check::types::Ty::Int)
        .unwrap();
    assert!(
        bound
            .same_namespace(&budget, checked.world(), anchor.as_ref())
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
        "../../../../tests/fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-01.wzi"
    ));
    let (new_modules, new) = build(include_str!(
        "../../../../tests/fixtures/embedded/layout-inputs/incremental/missing_lookup_and_exported_layout_edits_match_fresh_batch-02.wzi"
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
        outline::Catalog::new_bound(&budget, &checked.world, &sources, &checked.const_tys).unwrap()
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
    assert!(
        !after
            .same_namespace(&budget, new.world(), anchor.as_ref())
            .unwrap()
    );
    assert!(previous.valid(&budget, old.world(), &before).unwrap());
    assert!(!previous.valid(&budget, new.world(), &after).unwrap());
    drop(old);
    assert_eq!(anchor.as_ref().unwrap().strong_count(), 0);
    assert!(
        !after
            .same_namespace(&budget, new.world(), anchor.as_ref())
            .unwrap()
    );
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
        outline::Catalog::new_bound(&setup, &checked.world, &sources, &checked.const_tys).unwrap();
    let exercise = |budget: &dyn Budget| {
        let original = outline::bind_namespace(budget, Some(&checked.world))?;
        let empty = outline::bind_namespace(budget, None)?;
        assert!(empty.is_none());
        assert!(bound.same_namespace(budget, checked.world(), original.as_ref())?);
        let shared = bound.share_namespace(budget, checked.world())?;
        assert!(bound.same_namespace(budget, checked.world(), shared.as_ref())?);
        let absent = unbound.share_namespace(budget, checked.world())?;
        assert!(!bound.same_namespace(budget, checked.world(), absent.as_ref())?);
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
        project::analyze_source("main", "main.wzi", include_str!("../../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi").to_owned()).unwrap(),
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
    use components::projection::BindingCollector;
    use components::{Coordinates, Projection};
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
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
        outline::Catalog::new_bound(&budget, &checked.world, &sources, &checked.const_tys).unwrap();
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
    assert!(std::ptr::eq(&raw const *borrowed, &raw const identity));
    assert_eq!(copy(&borrowed), checked.module_tables()[0]);
    let owned = projection
        .bindings(&budget, &catalog, &coordinates)
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&raw const owned, &raw const identity));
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
    assert!(!std::ptr::eq(
        &raw const *different_coordinates,
        &raw const new_identity
    ));
    assert_eq!(copy(&different_coordinates), checked.module_tables()[0]);
    let unbound =
        outline::Catalog::create(&budget, checked.world(), &sources, &checked.const_tys).unwrap();
    let absent = projection
        .resolve_bindings(&budget, checked.world(), &unbound, &coordinates, &identity)
        .unwrap()
        .unwrap();
    assert!(!std::ptr::eq(&raw const *absent, &raw const identity));
    assert_eq!(copy(&absent), checked.module_tables()[0]);
    let fresh = project::check_modules(&modules, 0).unwrap();
    let fresh_catalog =
        outline::Catalog::new_bound(&budget, &fresh.world, &sources, &fresh.const_tys).unwrap();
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
    assert!(!std::ptr::eq(
        &raw const *different_world,
        &raw const fresh_identity
    ));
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
    assert!(!std::ptr::eq(
        &raw const *expired_coordinates,
        &raw const new_identity
    ));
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
    assert!(!std::ptr::eq(
        &raw const *expired,
        &raw const fresh_identity
    ));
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
    use components::projection::BindingCollector;
    use components::{Coordinates, Projection};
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
            assert_eq!(std::ptr::eq(&raw const *view, &raw const identity), bound);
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
