use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::materialize::Ordinary;
use crate::check::types::{EnumId, ModuleId, StructId};
use crate::check::world::{EnumInfo, StructInfo};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

#[derive(Clone, Copy)]
enum AdmissionStop {
    Error,
    Cancel,
    Panic,
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_stopped_without_cleanup_charge(&self, expected: &[u64]) {
        assert_eq!(self.seen.get(), expected.len());
        assert_eq!(self.admitted.borrow().as_slice(), expected);
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("admission stop usage")
        );
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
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

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Panic => panic!("resource retirement admission {target}"),
        }
    }
}

struct PollBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    seen: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PollBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_stopped_without_cleanup_charge(&self, expected_polls: usize) {
        assert_eq!(self.seen.get(), expected_polls);
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("poll stop usage")
        );
    }
}

impl Budget for PollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        if let Some((target, stop)) = self.target
            && seen == target
        {
            self.usage_at_stop.set(Some(self.control.usage()));
            match stop {
                AdmissionStop::Error => return Err(CompilerError::Invalidated),
                AdmissionStop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                AdmissionStop::Panic => panic!("resource publication poll {target}"),
            }
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct CancelAtPublication(CompilerControl);

impl Budget for CancelAtPublication {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)?;
        if self.0.usage().work == 19 {
            assert!(self.0.cancel_handle().cancel());
        }
        Ok(())
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.0.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.0.overflow_error()
    }
}

fn limited(work: u64, storage: u64) -> CompilerControl {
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

fn empty_world() -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    world.resource_shapes = ResourceShapes::default();
    world.trait_tables = traits::TableCache::default();
    world
}

fn structure(name: &str, fields: Vec<(String, Ty)>, resource: bool) -> StructInfo {
    StructInfo {
        module: ModuleId(0),
        name: name.into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: u32::from(!resource),
        generic_names: if resource {
            Vec::new()
        } else {
            vec!["T".into()]
        },
        bounds: if resource {
            Vec::new()
        } else {
            vec![TraitSet::new()]
        },
        fields,
        is_pub: false,
        is_opaque: false,
        is_resource: resource,
        close: None,
        span: Span::new(0, 0),
    }
}

fn assert_result<T>(result: Result<T, CompilerError>, stop: AdmissionStop) {
    match stop {
        AdmissionStop::Error => assert!(matches!(result, Err(CompilerError::Invalidated))),
        AdmissionStop::Cancel => assert!(matches!(result, Err(CompilerError::Cancelled))),
        AdmissionStop::Panic => unreachable!(),
    }
}

fn assert_cleanup_query_admissions(ty: &Ty, params: &[u32], admissions: &[u64]) {
    let world = empty_world();
    let budget = AdmissionBudget::new(None);
    assert_eq!(
        world.cleanup_params_in(&budget, ty).unwrap().as_slice(),
        params
    );
    assert_eq!(budget.admitted.borrow().as_slice(), admissions);

    for target in 1..=admissions.len() {
        for stop in [
            AdmissionStop::Error,
            AdmissionStop::Cancel,
            AdmissionStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            match stop {
                AdmissionStop::Error | AdmissionStop::Cancel => {
                    assert_result(world.cleanup_params_in(&budget, ty), stop);
                }
                AdmissionStop::Panic => {
                    let result =
                        catch_unwind(AssertUnwindSafe(|| world.cleanup_params_in(&budget, ty)));
                    assert!(result.is_err());
                }
            }
            budget.assert_stopped_without_cleanup_charge(&admissions[..target]);
            assert!(world.resource_shapes.structs.is_empty());
            assert!(world.resource_shapes.enums.is_empty());
        }
    }
}

fn two_member_union() -> (Formula, Formula) {
    let left = ordinary(Formula::param(2, &Ordinary));
    let mut right = ordinary(Formula::param(0, &Ordinary));
    ordinary(right.union(ordinary(Formula::param(1, &Ordinary)), &Ordinary));
    (left, right)
}

#[test]
fn empty_fixpoint_has_exact_work_and_storage_refusal_boundaries() {
    for (work, storage, succeeds) in [
        (22, 376, true),
        (23, 377, true),
        (21, 376, false),
        (22, 375, false),
    ] {
        let mut world = empty_world();
        let budget = limited(work, storage);
        let result = world.refresh_resource_shapes_in(&budget);
        if succeeds {
            result.unwrap();
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 22,
                    storage: 376,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert!(world.resource_shapes.structs.is_empty());
        assert!(world.resource_shapes.enums.is_empty());
    }
}

#[test]
fn every_empty_fixpoint_owner_is_admitted_before_abnormal_exit() {
    const ADMISSIONS: [u64; 5] = [3, 2, 2, 2, 1];
    let mut world = empty_world();
    let budget = AdmissionBudget::new(None);
    world.refresh_resource_shapes_in(&budget).unwrap();
    assert_eq!(budget.admitted.borrow().as_slice(), ADMISSIONS);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 22,
            storage: 376,
            ..CompilerUsage::default()
        }
    );

    for target in 1..=ADMISSIONS.len() {
        for stop in [
            AdmissionStop::Error,
            AdmissionStop::Cancel,
            AdmissionStop::Panic,
        ] {
            let mut world = empty_world();
            let settled = world.trait_tables.is_settled();
            let entries = world.trait_tables.entries();
            let budget = AdmissionBudget::new(Some((target, stop)));
            match stop {
                AdmissionStop::Error | AdmissionStop::Cancel => {
                    assert_result(world.refresh_resource_shapes_in(&budget), stop);
                }
                AdmissionStop::Panic => {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        world.refresh_resource_shapes_in(&budget)
                    }));
                    assert!(result.is_err());
                }
            }
            budget.assert_stopped_without_cleanup_charge(&ADMISSIONS[..target]);
            assert!(world.resource_shapes.structs.is_empty());
            assert!(world.resource_shapes.enums.is_empty());
            assert_eq!(world.trait_tables.is_settled(), settled);
            assert_eq!(world.trait_tables.entries(), entries);
        }
    }
}

#[test]
fn scalar_formulas_bill_result_transfer_and_selected_disposal() {
    let world = empty_world();
    for (ty, work, storage, params) in [
        (Ty::Int, 21, 256, vec![]),
        (Ty::Param(0), 23, 352, vec![0]),
        (Ty::List(Box::new(Ty::Param(0))), 28, 416, vec![0]),
    ] {
        for (work_limit, storage_limit) in
            [(work, storage), (work - 1, storage), (work, storage - 1)]
        {
            let budget = limited(work_limit, storage_limit);
            let result = world.cleanup_params_in(&budget, &ty);
            if work_limit == work && storage_limit == storage {
                assert_eq!(result.unwrap(), params);
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
    for (ty, bounds, work, storage, expected) in [
        (Ty::Int, vec![], 22, 256, false),
        (Ty::Param(0), vec![], 27, 352, true),
        (Ty::Param(0), vec![TraitSet::new()], 28, 352, true),
        (
            Ty::Param(0),
            vec![TraitSet::from([Trait::Eq, Trait::Ord])],
            28,
            352,
            true,
        ),
        (
            Ty::Param(0),
            vec![TraitSet::from([Trait::Eq, Trait::Hash, Trait::Copy])],
            28,
            352,
            false,
        ),
        (
            Ty::Param(0),
            vec![TraitSet::from([Trait::Copy])],
            28,
            352,
            false,
        ),
    ] {
        let budget = limited(work, storage);
        assert_eq!(
            world.holds_resource_with_bounds_in(&budget, &ty, &bounds),
            Ok(expected)
        );
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        let refused = limited(work - 1, storage);
        assert!(matches!(
            world.holds_resource_with_bounds_in(&refused, &ty, &bounds),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn every_formula_query_owner_is_admitted_before_abnormal_exit() {
    assert_cleanup_query_admissions(&Ty::Int, &[], &[3, 1, 2]);
    assert_cleanup_query_admissions(&Ty::Param(0), &[0], &[3, 1, 2, 1]);
    assert_cleanup_query_admissions(&Ty::List(Box::new(Ty::Param(0))), &[0], &[3, 1, 1, 2, 1]);
    assert_cleanup_query_admissions(&Ty::Tuple(Vec::new()), &[], &[3, 1, 1, 2]);
}

#[test]
fn sorted_union_prepares_entry_growth_and_preserves_duplicates() {
    for (work, storage, succeeds) in [(23, 384, true), (22, 384, false), (23, 383, false)] {
        let budget = limited(work, storage);
        let mut left = Formula::param(2, &Controlled(&budget)).unwrap();
        let right = Formula::param(0, &Controlled(&budget)).unwrap();
        let result = left.union(right, &Controlled(&budget));
        if !succeeds {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(left.params, [2]);
        } else {
            result.unwrap();
            assert_eq!(left.params, [0, 2]);
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 23,
                    storage: 384,
                    ..CompilerUsage::default()
                }
            );
        }
    }
    let budget = limited(25, 480);
    let mut left = Formula::param(2, &Controlled(&budget)).unwrap();
    let right = Formula::param(2, &Controlled(&budget)).unwrap();
    left.union(right, &Controlled(&budget)).unwrap();
    assert_eq!(left.params, [2]);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 20,
            storage: 320,
            ..CompilerUsage::default()
        }
    );

    let right = Formula::param(0, &Controlled(&budget)).unwrap();
    let before = budget.usage();
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        left.union(right, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(left.params, [2]);
    assert_eq!(budget.usage(), before);
}

#[test]
fn union_admits_all_entries_before_atomic_publication() {
    const ADMISSIONS: [u64; 2] = [1, 1];
    let (mut left, right) = two_member_union();
    let budget = AdmissionBudget::new(None);
    left.union(right, &Controlled(&budget)).unwrap();
    assert_eq!(left.params, [0, 1, 2]);
    assert_eq!(budget.admitted.borrow().as_slice(), ADMISSIONS);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 23,
            storage: 128,
            ..CompilerUsage::default()
        }
    );

    for target in 1..=ADMISSIONS.len() {
        for stop in [
            AdmissionStop::Error,
            AdmissionStop::Cancel,
            AdmissionStop::Panic,
        ] {
            let (mut left, right) = two_member_union();
            let budget = AdmissionBudget::new(Some((target, stop)));
            match stop {
                AdmissionStop::Error | AdmissionStop::Cancel => {
                    assert_result(left.union(right, &Controlled(&budget)), stop);
                }
                AdmissionStop::Panic => {
                    let result =
                        catch_unwind(AssertUnwindSafe(|| left.union(right, &Controlled(&budget))));
                    assert!(result.is_err());
                }
            }
            budget.assert_stopped_without_cleanup_charge(&ADMISSIONS[..target]);
            assert_eq!(left.params, [2]);
            assert!(!left.always);
        }
    }
}

#[test]
fn union_commit_is_linear_and_its_final_poll_preserves_the_left_side() {
    let (mut left, right) = two_member_union();
    let count = PollBudget::new(None);
    left.union(right, &Controlled(&count)).unwrap();
    let final_poll = count.seen.get();
    assert_eq!(left.params, [0, 1, 2]);

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let (mut left, right) = two_member_union();
        let budget = PollBudget::new(Some((final_poll, stop)));
        match stop {
            AdmissionStop::Error | AdmissionStop::Cancel => {
                assert_result(left.union(right, &Controlled(&budget)), stop);
            }
            AdmissionStop::Panic => {
                assert!(
                    catch_unwind(AssertUnwindSafe(|| {
                        left.union(right, &Controlled(&budget))
                    }))
                    .is_err()
                );
            }
        }
        budget.assert_stopped_without_cleanup_charge(final_poll);
        assert_eq!(left.params, [2]);
        assert!(!left.always);
    }
}

#[test]
fn recursive_shapes_reach_the_same_fixed_point_and_keep_fixed_resources() {
    let mut world = empty_world();
    world.structs.push(structure(
        "A",
        vec![("b".into(), Ty::Struct(StructId(1), vec![Ty::Param(0)]))],
        false,
    ));
    world.structs.push(structure(
        "B",
        vec![
            ("a".into(), Ty::Struct(StructId(0), vec![Ty::Param(0)])),
            ("value".into(), Ty::Param(0)),
        ],
        false,
    ));
    world.enums.push(EnumInfo {
        module: ModuleId(0),
        name: "E".into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 1,
        generic_names: vec!["T".into()],
        bounds: vec![TraitSet::new()],
        variants: vec![
            (
                "Again".into(),
                vec![Ty::Enum(EnumId(0), vec![Ty::Param(0)])],
            ),
            (
                "Item".into(),
                vec![Ty::Struct(StructId(0), vec![Ty::Param(0)])],
            ),
        ],
        labels: Vec::new(),
        is_pub: false,
        is_opaque: false,
        span: Span::new(0, 0),
    });
    let expected = ordinary(ResourceShapes::solve(&world, &Ordinary));
    let budget = CompilerControl::new(CompilerProfile::default());
    world.refresh_resource_shapes_in(&budget).unwrap();
    for (actual, expected) in world
        .resource_shapes
        .structs
        .iter()
        .chain(&world.resource_shapes.enums)
        .zip(expected.structs.iter().chain(&expected.enums))
    {
        assert_eq!(actual.params, [0]);
        assert!(ordinary(actual.equal(expected, &Ordinary)));
    }
    let ty = Ty::Enum(EnumId(0), vec![Ty::Param(0)]);
    let copy = [TraitSet::from([Trait::Copy])];
    assert!(
        !world
            .holds_resource_with_bounds_in(&budget, &ty, &copy)
            .unwrap()
    );
    assert_eq!(world.cleanup_params_in(&budget, &ty).unwrap(), [0]);
    assert_eq!(world.cleanup_params(&ty), BTreeSet::from([0]));

    world.structs.push(structure("R", Vec::new(), true));
    world.structs[1]
        .fields
        .push(("fixed".into(), Ty::Struct(StructId(2), Vec::new())));
    world.refresh_resource_shapes_in(&budget).unwrap();
    assert!(
        world
            .holds_resource_with_bounds_in(&budget, &ty, &copy)
            .unwrap()
    );
    assert_eq!(world.cleanup_params_in(&budget, &ty).unwrap(), [0]);
    let task = Ty::Task(Box::new(ty));
    assert!(world.holds_resource_in(&budget, &task).unwrap());
    assert_eq!(world.cleanup_params_in(&budget, &task).unwrap(), [0]);
    for ty in [
        Ty::Chan(Box::new(Ty::Param(0))),
        Ty::Fn(
            vec![Ty::Param(0)],
            Box::new(Ty::Param(0)),
            crate::check::types::Row::free(),
        ),
    ] {
        assert!(!world.holds_resource_in(&budget, &ty).unwrap());
        assert!(world.cleanup_params_in(&budget, &ty).unwrap().is_empty());
    }
}

#[test]
fn formula_equality_ignores_retained_capacity_and_compares_ordered_members() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut left = Formula::param(0, &Controlled(&setup)).unwrap();
    left.union(
        Formula::param(1, &Controlled(&setup)).unwrap(),
        &Controlled(&setup),
    )
    .unwrap();
    let mut right = Formula::new(false, &Controlled(&setup)).unwrap();
    for index in 0..5 {
        right
            .union(
                Formula::param(index, &Controlled(&setup)).unwrap(),
                &Controlled(&setup),
            )
            .unwrap();
    }
    right.params.truncate(2);
    let budget = limited(8, 0);
    assert!(left.equal(&right, &Controlled(&budget)).unwrap());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 8,
            ..CompilerUsage::default()
        }
    );
    right.params[1] = 2;
    assert!(!left.equal(&right, &Controlled(&limited(8, 0))).unwrap());
    assert!(matches!(
        left.equal(&right, &Controlled(&limited(7, 0))),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn cancellation_after_preparation_preserves_the_published_shape_owner() {
    let mut world = empty_world();
    world.structs.push(structure("T", Vec::new(), false));
    world.refresh_resource_shapes_with(&Ordinary).unwrap();
    let before = world.resource_shapes.structs.as_ptr();
    let budget = CancelAtPublication(limited(19, 224));
    assert_eq!(
        world.refresh_resource_shapes_in(&budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(world.resource_shapes.structs.as_ptr(), before);
    assert!(!world.resource_shapes.structs[0].always);
    assert!(world.resource_shapes.structs[0].params.is_empty());
    assert_eq!(
        budget.0.usage(),
        CompilerUsage {
            work: 19,
            storage: 224,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn every_final_world_publication_stop_preserves_resource_and_trait_state() {
    fn prepared_world() -> World {
        let mut world = empty_world();
        world.structs.push(structure("T", Vec::new(), false));
        world.refresh_resource_shapes_with(&Ordinary).unwrap();
        world
    }

    let mut successful = prepared_world();
    let count = PollBudget::new(None);
    successful
        .refresh_resource_shapes_with(&Controlled(&count))
        .unwrap();
    let final_poll = count.seen.get();
    assert_ne!(final_poll, 0);

    for stop in [
        AdmissionStop::Error,
        AdmissionStop::Cancel,
        AdmissionStop::Panic,
    ] {
        let mut world = prepared_world();
        let shapes = world.resource_shapes.structs.as_ptr();
        let settled = world.trait_tables.is_settled();
        let entries = world.trait_tables.entries();
        let budget = PollBudget::new(Some((final_poll, stop)));
        match stop {
            AdmissionStop::Error | AdmissionStop::Cancel => {
                assert_result(
                    world.refresh_resource_shapes_with(&Controlled(&budget)),
                    stop,
                );
            }
            AdmissionStop::Panic => {
                assert!(
                    catch_unwind(AssertUnwindSafe(|| {
                        world.refresh_resource_shapes_with(&Controlled(&budget))
                    }))
                    .is_err()
                );
            }
        }
        budget.assert_stopped_without_cleanup_charge(final_poll);
        assert_eq!(world.resource_shapes.structs.as_ptr(), shapes);
        assert_eq!(world.trait_tables.is_settled(), settled);
        assert_eq!(world.trait_tables.entries(), entries);
    }
}
