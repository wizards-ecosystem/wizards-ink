use super::*;
use crate::check::effects::EffectId;
use crate::compiler_control::{CompilerControl, CompilerLimits};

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
    let budget = CompilerControl::new(Default::default());
    let fresh = FnEffects::new_in(&budget).unwrap();
    assert!(fresh.is_empty_in(&budget).unwrap());
    assert!(fresh.is_authority_free_in(&budget).unwrap());
    assert!(!fresh.unknown);
    assert_eq!(fresh, FnEffects::default());
}

#[test]
fn absorbing_reports_growth_once_and_direct_absorption_skips_parameters() {
    let budget = CompilerControl::new(Default::default());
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
    let budget = CompilerControl::new(Default::default());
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
    let budget = CompilerControl::new(Default::default());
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
fn every_operation_stops_at_the_work_limit_and_on_cancellation() {
    let ordinary = CompilerControl::new(Default::default());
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

    let cancelled = CompilerControl::new(Default::default());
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
