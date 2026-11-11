use super::*;

use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::effects::EffectId;
use crate::check::effects::tests::limited;
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::materialize::doubles::AdmissionBudget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

fn exact_boundary(
    work: u64,
    storage: u64,
    operation: impl Fn(&dyn Budget) -> Result<(), CompilerError>,
) {
    let exact = limited(work, storage);
    operation(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );

    let work_one_under = limited(work - 1, storage);
    assert!(matches!(
        operation(&work_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let storage_one_under = limited(work, storage - 1);
    assert!(matches!(
        operation(&storage_one_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

fn assert_owner_boundaries(
    expected: &[u64],
    operation: impl Fn(&dyn Budget) -> Result<(), CompilerError>,
) {
    let success = AdmissionBudget::new(None);
    operation(&success).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), expected);

    for target in 1..=expected.len() {
        for (stop, error) in [
            (InjectedStop::Error, CompilerError::Invalidated),
            (InjectedStop::Cancel, CompilerError::Cancelled),
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_eq!(operation(&budget), Err(error));
            budget.assert_stopped(target, expected);
        }

        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        assert!(catch_unwind(AssertUnwindSafe(|| operation(&budget))).is_err());
        budget.assert_stopped(target, expected);
    }
}

fn assert_mutating_owner_boundaries<T: Clone + Debug + Eq>(
    expected: &[u64],
    initial: impl Fn() -> T,
    operation: impl Fn(&mut T, &dyn Budget) -> Result<(), CompilerError>,
) {
    let success = AdmissionBudget::new(None);
    operation(&mut initial(), &success).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), expected);

    for target in 1..=expected.len() {
        for (stop, error) in [
            (InjectedStop::Error, CompilerError::Invalidated),
            (InjectedStop::Cancel, CompilerError::Cancelled),
        ] {
            let mut value = initial();
            let before = value.clone();
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_eq!(operation(&mut value, &budget), Err(error));
            assert_eq!(value, before);
            budget.assert_stopped(target, expected);
        }

        let mut value = initial();
        let before = value.clone();
        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        assert!(catch_unwind(AssertUnwindSafe(|| operation(&mut value, &budget))).is_err());
        assert_eq!(value, before);
        budget.assert_stopped(target, expected);
    }
}

fn full_summary() -> FnEffects {
    let mut found = FnEffects::default();
    found.ground.insert(EffectId(7));
    found.origins.insert(CaptureOrigin {
        effect: EffectId(7),
        provenance: CaptureProvenance::Ambient,
    });
    found.params.insert(2);
    found.cleanup_params.insert(3);
    found.facets.insert(BehaviorFacet::State);
    found
}

fn effectful(budget: &dyn Budget, id: u32, param: u32) -> FnEffects {
    let mut found = FnEffects::new_in(budget).unwrap();
    found.ground.insert_in(budget, EffectId(id)).unwrap();
    found
        .origins
        .insert_in(
            budget,
            CaptureOrigin {
                effect: EffectId(id),
                provenance: CaptureProvenance::Ambient,
            },
        )
        .unwrap();
    found.params.insert_in(budget, param).unwrap();
    found
        .facets
        .insert_in(budget, BehaviorFacet::State)
        .unwrap();
    found
}

#[test]
fn a_fresh_summary_is_empty_and_authority_free() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let fresh = FnEffects::new_in(&budget).unwrap();
    assert!(fresh.is_empty_in(&budget).unwrap());
    assert!(fresh.is_authority_free_in(&budget).unwrap());
    assert!(!fresh.unknown);
    assert_eq!(fresh, FnEffects::default());
}

#[test]
fn absorbing_reports_growth_once_and_direct_absorption_skips_parameters() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let found = effectful(&budget, 3, 1);
    let mut summary = FnEffects::new_in(&budget).unwrap();
    assert!(summary.absorb_in(&budget, &found).unwrap());
    assert!(!summary.absorb_in(&budget, &found).unwrap());
    assert_eq!(summary, found);

    let mut direct = FnEffects::new_in(&budget).unwrap();
    assert!(direct.absorb_direct_in(&budget, &found).unwrap());
    assert!(direct.params.is_empty());
    assert_eq!(direct.ground, found.ground);
    assert_ne!(direct, found);

    let mut unknown = FnEffects::new_in(&budget).unwrap();
    unknown.unknown = true;
    assert!(summary.absorb_in(&budget, &unknown).unwrap());
    assert!(summary.unknown);
    assert!(!summary.absorb_in(&budget, &unknown).unwrap());
}

#[test]
fn a_captured_copy_keeps_effects_and_marks_every_origin_captured() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let found = effectful(&budget, 5, 2);
    let captured = found.captured_in(&budget).unwrap();
    assert_eq!(captured.ground, found.ground);
    assert_eq!(captured.params, found.params);
    assert_eq!(captured.facets, found.facets);
    assert!(
        captured
            .origins
            .iter()
            .all(|origin| origin.provenance == CaptureProvenance::Captured)
    );
    assert_eq!(captured.origins.len(), found.origins.len());
    assert_eq!(found.copy_in(&budget).unwrap(), found);
}

#[test]
fn authority_freedom_ignores_behavior_facets_and_unknown_bodies() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut summary = FnEffects::new_in(&budget).unwrap();
    summary
        .facets
        .insert_in(&budget, BehaviorFacet::Suspend)
        .unwrap();
    summary.unknown = true;
    assert!(!summary.is_empty_in(&budget).unwrap());
    assert!(summary.is_authority_free_in(&budget).unwrap());
    summary.cleanup_params.insert_in(&budget, 0).unwrap();
    assert!(!summary.is_authority_free_in(&budget).unwrap());
}

#[test]
fn owned_summary_collections_have_exact_materialization_boundaries() {
    exact_boundary(3, 64, |budget| {
        let set = OrderedSet::<u32>::new_in(budget)?;
        assert!(set.is_empty());
        Ok(())
    });
    exact_boundary(2, 96, |budget| {
        let mut set = OrderedSet::<u32>::new();
        assert!(set.insert_in(budget, 4)?);
        assert_eq!(set.as_slice(), [4]);
        Ok(())
    });
    exact_boundary(7, 224, |budget| {
        let copied = OrderedSet::from([3u32, 1]).copy_with(&Controlled(budget))?;
        assert_eq!(copied.as_slice(), [1, 3]);
        Ok(())
    });
    exact_boundary(23, 224, |budget| {
        let mut set = OrderedSet::from([1u32]);
        assert!(set.extend_with(&Controlled(budget), &OrderedSet::from([2]), scalar_compare,)?);
        assert_eq!(set.as_slice(), [1, 2]);
        Ok(())
    });

    exact_boundary(2, 64, |budget| {
        let set = FacetSet::new_with(&Controlled(budget))?;
        assert!(set.is_empty());
        Ok(())
    });
    exact_boundary(2, 64, |budget| {
        let mut set = FacetSet::new();
        assert!(set.insert_in(budget, BehaviorFacet::State)?);
        Ok(())
    });
    exact_boundary(8, 192, |budget| {
        let source = FacetSet::from([BehaviorFacet::State, BehaviorFacet::Suspend]);
        let copied = source.copy_with(&Controlled(budget))?;
        assert_eq!(copied, source);
        Ok(())
    });
    exact_boundary(7, 128, |budget| {
        let mut set = FacetSet::new();
        let other = FacetSet::from([BehaviorFacet::State, BehaviorFacet::Suspend]);
        assert!(set.extend_with(&Controlled(budget), &other)?);
        assert_eq!(set, other);
        Ok(())
    });
}

#[test]
fn function_summaries_have_exact_construction_copy_and_merge_boundaries() {
    exact_boundary(21, 448, |budget| {
        let summary = FnEffects::new_in(budget)?;
        assert!(summary.ground.is_empty());
        assert!(summary.origins.is_empty());
        assert!(summary.params.is_empty());
        assert!(summary.cleanup_params.is_empty());
        assert!(summary.facets.is_empty());
        Ok(())
    });
    exact_boundary(32, 896, |budget| {
        let source = full_summary();
        assert_eq!(source.copy_in(budget)?, source);
        Ok(())
    });
    exact_boundary(33, 896, |budget| {
        let source = full_summary();
        let captured = source.captured_in(budget)?;
        assert!(
            captured
                .origins
                .iter()
                .all(|origin| origin.provenance == CaptureProvenance::Captured)
        );
        Ok(())
    });
    exact_boundary(60, 704, |budget| {
        let source = full_summary();
        let mut target = FnEffects::default();
        assert!(target.absorb_in(budget, &source)?);
        assert_eq!(target, source);
        Ok(())
    });
}

#[test]
fn retirement_walks_match_every_owned_summary_record() {
    let ordered = OrderedSet::from([1u32, 2]);
    let exact = limited(4, 0);
    assert_eq!(ordered.retirement_work_in(&exact), Ok(4));
    assert_eq!(exact.usage().work, 4);
    assert!(matches!(
        ordered.retirement_work_in(&limited(3, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let facets = FacetSet::from([BehaviorFacet::State, BehaviorFacet::Suspend]);
    let exact = limited(3, 0);
    assert_eq!(facets.retirement_work_with(&Controlled(&exact)), Ok(3));
    assert_eq!(exact.usage().work, 3);
    assert!(matches!(
        facets.retirement_work_with(&Controlled(&limited(2, 0))),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let summary = full_summary();
    let exact = limited(17, 0);
    assert_eq!(summary.retirement_work_in(&exact), Ok(17));
    assert_eq!(exact.usage().work, 17);
    assert!(matches!(
        summary.retirement_work_in(&limited(16, 0)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn every_ordered_owner_is_admitted_before_construction_or_mutation() {
    assert_owner_boundaries(&[2], |budget| OrderedSet::<u32>::new_in(budget).map(drop));
    assert_mutating_owner_boundaries(&[1], OrderedSet::<u32>::new, |set, budget| {
        set.insert_in(budget, 1).map(drop)
    });
    assert_owner_boundaries(&[2, 1, 1], |budget| {
        OrderedSet::from([1u32, 2])
            .copy_with(&Controlled(budget))
            .map(drop)
    });
    assert_mutating_owner_boundaries(
        &[2, 1, 1],
        || OrderedSet::from([1u32]),
        |set, budget| {
            set.extend_with(&Controlled(budget), &OrderedSet::from([2]), scalar_compare)
                .map(drop)
        },
    );
}

#[test]
fn every_facet_owner_is_admitted_before_construction_or_mutation() {
    assert_owner_boundaries(&[1], |budget| {
        FacetSet::new_with(&Controlled(budget)).map(drop)
    });
    assert_mutating_owner_boundaries(&[1], FacetSet::new, |set, budget| {
        set.insert_in(budget, BehaviorFacet::State).map(drop)
    });
    assert_owner_boundaries(&[1, 1, 1], |budget| {
        FacetSet::from([BehaviorFacet::State, BehaviorFacet::Suspend])
            .copy_with(&Controlled(budget))
            .map(drop)
    });
    assert_mutating_owner_boundaries(&[1, 1], FacetSet::new, |set, budget| {
        set.extend_with(
            &Controlled(budget),
            &FacetSet::from([BehaviorFacet::State, BehaviorFacet::Suspend]),
        )
        .map(drop)
    });
}

#[test]
fn every_function_summary_owner_is_admitted_before_aggregation() {
    assert_owner_boundaries(&[2, 2, 2, 2, 2, 1, 1], |budget| {
        FnEffects::new_in(budget).map(drop)
    });
    let copied = [2, 1, 2, 2, 1, 2, 1, 2, 1, 1, 1, 1];
    assert_owner_boundaries(&copied, |budget| full_summary().copy_in(budget).map(drop));
    assert_owner_boundaries(&copied, |budget| {
        full_summary().captured_in(budget).map(drop)
    });
    assert_owner_boundaries(&[2, 1, 2, 1, 2, 1, 2, 1, 1], |budget| {
        let source = full_summary();
        let mut target = FnEffects::default();
        target.absorb_in(budget, &source).map(drop)
    });
}

#[test]
fn every_operation_stops_at_the_work_limit_and_on_cancellation() {
    let ordinary = CompilerControl::new(CompilerProfile::default());
    let found = effectful(&ordinary, 1, 0);
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 2,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut summary = FnEffects::new_in(&ordinary).unwrap();
    assert!(matches!(
        summary.absorb_in(&budget, &found),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        found.retirement_work_in(&budget),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        FnEffects::new_in(&cancelled).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        found.copy_in(&cancelled).err(),
        Some(CompilerError::Cancelled)
    );
}

#[test]
fn evidence_joins_by_union_through_every_copy_and_calls_leave_authority_alone() {
    use crate::foreign::evidence::{EvidenceClass, EvidenceEntry, ForeignId, headline};

    let budget = CompilerControl::new(CompilerProfile::default());
    let entry = |class, member| EvidenceEntry {
        class,
        via: ForeignId {
            module: 1,
            item: 0,
            member,
            method: None,
        },
    };
    let native = entry(EvidenceClass::TrustedNative, 0);
    let component = entry(EvidenceClass::ComponentEnforced, 1);

    let mut wrapper = FnEffects::new_in(&budget).unwrap();
    wrapper.evidence.insert_in(&budget, native).unwrap();
    let mut plugin = FnEffects::new_in(&budget).unwrap();
    plugin.evidence.insert_in(&budget, component).unwrap();
    let silent = FnEffects::new_in(&budget).unwrap();

    let mut caller = FnEffects::new_in(&budget).unwrap();
    assert!(caller.evidence.is_empty());
    assert_eq!(headline(&caller.evidence), EvidenceClass::Proved);
    assert!(!caller.absorb_in(&budget, &silent).unwrap());
    assert!(caller.absorb_in(&budget, &wrapper).unwrap());
    assert!(caller.absorb_in(&budget, &plugin).unwrap());
    assert!(!caller.absorb_in(&budget, &wrapper).unwrap());
    assert_eq!(
        caller.evidence.iter().copied().collect::<Vec<_>>(),
        [component, native],
        "ordered by class, then by where it is declared"
    );
    assert_eq!(headline(&caller.evidence), EvidenceClass::TrustedNative);

    for kept in [
        caller.copy_in(&budget).unwrap(),
        caller.captured_in(&budget).unwrap(),
    ] {
        assert_eq!(kept.evidence, caller.evidence);
    }
    let mut relayed = FnEffects::new_in(&budget).unwrap();
    relayed.absorb_direct_in(&budget, &caller).unwrap();
    assert_eq!(relayed.evidence, caller.evidence);
    assert_ne!(relayed.evidence, plugin.evidence);

    assert!(!caller.is_empty_in(&budget).unwrap());
    assert!(
        caller.is_authority_free_in(&budget).unwrap(),
        "evidence reports a reach and grants nothing"
    );
    assert!(
        silent.is_empty_in(&budget).unwrap(),
        "a callable with no foreign reach bills and reports nothing"
    );
}
