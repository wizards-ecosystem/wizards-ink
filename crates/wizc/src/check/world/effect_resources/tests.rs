use super::*;
use crate::check::traits::TraitSet;
use crate::check::types::{EnumId, ModuleId, StructId};
use crate::check::world::{Builtin, EnumInfo, StructInfo};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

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

fn exact<T: std::fmt::Debug + PartialEq>(
    work: u64,
    storage: u64,
    expected: T,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
) {
    let budget = limited(work, storage);
    assert_eq!(run(&budget).unwrap(), expected);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
    let short_work = limited(work - 1, storage);
    let error = run(&short_work).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(short_work.poll(), Err(error));
    if storage != 0 {
        let short_storage = limited(work, storage - 1);
        let error = run(&short_storage).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(short_storage.poll(), Err(error));
    }
}

fn world_with(kinds: &[Builtin]) -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    let mut available = std::mem::take(&mut world.builtins);
    for kind in kinds {
        let index = available
            .iter()
            .position(|signature| signature.kind == *kind)
            .unwrap();
        world.builtins.push(available.remove(index));
    }
    world
}

fn structure(fields: Vec<(String, Ty)>, resource: bool, close: Option<FnId>) -> StructInfo {
    StructInfo {
        module: ModuleId(0),
        name: "S".into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 1,
        generic_names: vec!["T".into()],
        bounds: vec![TraitSet::new()],
        fields,
        is_pub: false,
        is_opaque: false,
        is_resource: resource,
        close,
        span: Span::new(0, 0),
    }
}

#[test]
fn scalar_and_moved_children_have_exact_cleanup_bills() {
    let world = world_with(&[]);
    for (ty, work, storage) in [
        (Ty::Int, 21, 352),
        (Ty::unit(), 30, 608),
        (Ty::List(Box::new(Ty::Int)), 44, 744),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 54, 896),
    ] {
        let before = ty.clone();
        exact(work, storage, Vec::<FnId>::new(), |budget| {
            world.cleanup_fns_in(budget, &ty)
        });
        assert_eq!(ty, before);
        assert!(world.cleanup_fns(&ty).is_empty());
    }
    let mut world = world_with(&[]);
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(7))));
    let resource = Ty::Struct(StructId(0), Vec::new());
    exact(37, 864, vec![FnId(7)], |budget| {
        world.cleanup_fns_in(budget, &resource)
    });
    world.structs[0].is_resource = false;
    world.structs[0].close = None;
    exact(49, 864, Vec::<FnId>::new(), |budget| {
        world.cleanup_fns_in(budget, &resource)
    });
}

#[test]
fn generic_nominal_cycles_keep_argument_discovery_and_sorted_unique_cleanup_ids() {
    let mut world = world_with(&[]);
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(7))));
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(3))));
    world.structs.push(structure(
        vec![
            ("value".into(), Ty::Param(0)),
            (
                "again".into(),
                Ty::Struct(StructId(2), vec![Ty::Struct(StructId(1), Vec::new())]),
            ),
        ],
        false,
        None,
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
                "Value".into(),
                vec![Ty::Struct(StructId(2), vec![Ty::Param(0)])],
            ),
        ],
        labels: Vec::new(),
        is_pub: false,
        is_opaque: false,
        span: Span::new(0, 0),
    });
    let resource = || Ty::Struct(StructId(0), Vec::new());
    let second = || Ty::Struct(StructId(1), Vec::new());
    let inputs = [
        Ty::Tuple(vec![
            Ty::Struct(StructId(2), vec![resource()]),
            Ty::Struct(StructId(2), vec![second()]),
        ]),
        Ty::Enum(EnumId(0), vec![resource()]),
        Ty::Tuple(vec![
            Ty::Set(Box::new(resource())),
            Ty::Deque(Box::new(second())),
            Ty::Heap(Box::new(resource())),
            Ty::Map(Box::new(second()), Box::new(resource())),
        ]),
    ];
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    for ty in inputs {
        assert_eq!(
            world.cleanup_fns_in(&budget, &ty).unwrap(),
            [FnId(3), FnId(7)]
        );
        assert_eq!(world.cleanup_fns(&ty), [FnId(3), FnId(7)]);
    }
    assert_eq!(
        world
            .cleanup_fns_in(&budget, &Ty::Task(Box::new(resource())))
            .unwrap(),
        [FnId(7)]
    );
    for ty in [
        Ty::Fn(
            vec![resource()],
            Box::new(second()),
            crate::check::types::Row::free(),
        ),
        Ty::Chan(Box::new(second())),
    ] {
        assert!(world.cleanup_fns_in(&budget, &ty).unwrap().is_empty());
        assert!(world.cleanup_fns(&ty).is_empty());
    }
}

#[test]
fn remembered_nominal_ids_retain_capacity_and_precharge_complete_scalar_keys() {
    for (work, storage, succeeds) in [(32, 96, true), (31, 96, false), (32, 95, false)] {
        let mut seen = ordinary(PrepaidSet::new_for(&Ordinary));
        for id in 0..4 {
            assert!(ordinary(remember(&Ordinary, &mut seen, id)));
        }
        assert_eq!(seen.capacity, 4);
        let before = seen.values.clone();
        let budget = limited(work, storage);
        let result = remember(&Controlled(&budget), &mut seen, 4);
        if succeeds {
            assert_eq!(result, Ok(true));
            assert_eq!(seen.values.len(), 5);
            assert_eq!(seen.capacity, 8);
            assert_eq!(budget.usage().work, 32);
            assert_eq!(budget.usage().storage, 96);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert_eq!(seen.values, before);
            if work == 31 {
                assert_eq!(seen.capacity, 8);
                let fresh = limited(12, 64);
                assert_eq!(remember(&Controlled(&fresh), &mut seen, 4), Ok(true));
                assert_eq!(fresh.usage().work, 12);
                assert_eq!(fresh.usage().storage, 64);
            }
        }
    }
}

#[test]
fn carriable_paths_preserve_sorting_duplicates_and_exact_collection_bills() {
    let empty = world_with(&[]);
    exact(3, 64, Vec::<&str>::new(), |budget| {
        empty.carriable_effects_in(budget)
    });
    let one = world_with(&[Builtin::Print]);
    exact(6, 96, vec!["io"], |budget| one.carriable_effects_in(budget));
    let duplicate = world_with(&[Builtin::TimeNowMs, Builtin::TimeSleepMs]);
    exact(41, 96, vec!["time"], |budget| {
        duplicate.carriable_effects_in(budget)
    });
    let mixed = world_with(&[Builtin::TimeNowMs, Builtin::Print, Builtin::TimeSleepMs]);
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert_eq!(mixed.carriable_effects_in(&budget).unwrap(), ["io", "time"]);
    assert_eq!(mixed.carriable_effects(), ["io", "time"]);
}

#[test]
fn forbidden_paths_keep_exact_and_dotted_prefix_semantics_with_typed_refusal() {
    let empty = world_with(&[]);
    exact(1, 0, false, |budget| {
        empty.deterministically_forbidden_in(budget, "time")
    });
    let print = world_with(&[Builtin::Print]);
    exact(3, 0, false, |budget| {
        print.deterministically_forbidden_in(budget, "io")
    });
    let time = world_with(&[Builtin::TimeNowMs]);
    for (path, work, expected) in [
        ("time", 13, true),
        ("time.extra", 17, true),
        ("timer", 17, false),
        ("ti", 6, false),
    ] {
        exact(work, 0, expected, |budget| {
            time.deterministically_forbidden_in(budget, path)
        });
    }
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    for (path, expected) in [
        ("", false),
        ("time.", true),
        ("time..extra", true),
        ("time.\u{e9}", true),
        ("time\u{e9}", false),
        ("ti\u{e9}me", false),
        ("ti\u{1f600}", false),
        ("TIME", false),
    ] {
        assert_eq!(
            time.deterministically_forbidden_in(&budget, path).unwrap(),
            expected
        );
        assert_eq!(time.deterministically_forbidden(path), expected);
    }
}

struct CancelAt {
    control: CompilerControl,
    work: u64,
    fired: Cell<bool>,
}

impl Budget for CancelAt {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work && !self.fired.replace(true) {
            assert!(self.control.cancel_handle().cancel());
        }
        Ok(())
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

#[test]
fn cancelled_world_queries_never_return_partial_success() {
    let world = world_with(&[Builtin::TimeNowMs]);
    let stopped = limited(12, 448);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        world.cleanup_fns_in(&stopped, &Ty::Int),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        world.carriable_effects_in(&stopped),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        world.deterministically_forbidden_in(&stopped, "time"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let cleanup = CancelAt {
        control: limited(21, 352),
        work: 21,
        fired: Cell::new(false),
    };
    assert_eq!(
        world.cleanup_fns_in(&cleanup, &Ty::Int),
        Err(CompilerError::Cancelled)
    );
    assert!(cleanup.fired.get());
    assert_eq!(cleanup.control.usage().work, 21);
    assert_eq!(cleanup.control.usage().storage, 352);
    assert_eq!(cleanup.control.poll(), Err(CompilerError::Cancelled));
    let print = world_with(&[Builtin::Print]);
    let paths = CancelAt {
        control: limited(6, 96),
        work: 6,
        fired: Cell::new(false),
    };
    assert_eq!(
        print.carriable_effects_in(&paths),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(paths.control.usage().work, 6);
    assert_eq!(paths.control.usage().storage, 96);
    let forbidden = CancelAt {
        control: limited(13, 0),
        work: 13,
        fired: Cell::new(false),
    };
    assert_eq!(
        world.deterministically_forbidden_in(&forbidden, "time"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(forbidden.control.usage().work, 13);
    assert_eq!(
        world.deterministically_forbidden_in(&limited(13, 0), "time"),
        Ok(true)
    );
}

#[derive(Clone, Copy)]
enum AdmissionStop {
    Error,
    Cancel,
    Panic,
}

#[derive(Clone, Copy)]
enum PopBoundary {
    Admission,
    AdmissionPoll,
    FinalPoll,
}

struct PopBudget {
    control: CompilerControl,
    boundary: PopBoundary,
    stop: AdmissionStop,
    admissions: Cell<usize>,
    polls: Cell<usize>,
}

impl PopBudget {
    fn new(boundary: PopBoundary, stop: AdmissionStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            boundary,
            stop,
            admissions: Cell::new(0),
            polls: Cell::new(0),
        }
    }

    fn stop_at_poll(&self) -> Result<(), CompilerError> {
        match self.stop {
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            AdmissionStop::Panic => panic!("prepaid option poll"),
        }
    }
}

impl Budget for PopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let polls = self.polls.get() + 1;
        self.polls.set(polls);
        if matches!(
            (self.boundary, polls),
            (PopBoundary::AdmissionPoll, 1) | (PopBoundary::FinalPoll, 2)
        ) {
            self.stop_at_poll()
        } else {
            self.control.poll()
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admissions.set(self.admissions.get() + 1);
        if !matches!(self.boundary, PopBoundary::Admission) {
            return Ok(());
        }
        match self.stop {
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Panic => panic!("prepaid option admission"),
        }
    }
}

struct PopProbe(Rc<Cell<usize>>);

impl Drop for PopProbe {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

fn pop_sequence(value: Option<PopProbe>) -> PrepaidSequence<PopProbe> {
    let mut sequence = ordinary(PrepaidSequence::new_for(&Ordinary));
    if let Some(value) = value {
        ordinary(Ordinary.grow(&mut sequence.values, &mut sequence.capacity, 1));
        ordinary(Ordinary.prepay_retirement(1));
        sequence.values.push(value);
    }
    sequence
}

#[test]
fn prepaid_pop_transfers_some_and_none_with_exact_shell_accounting() {
    let drops = Rc::new(Cell::new(0));
    let mut sequence = pop_sequence(Some(PopProbe(Rc::clone(&drops))));
    let budget = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&budget);

    let value = sequence.pop_for(&meter).unwrap().into_inner();
    assert!(value.is_some());
    assert!(sequence.is_empty());
    drop(value);
    assert_eq!(drops.get(), 1);

    assert!(sequence.pop_for(&meter).unwrap().into_inner().is_none());
    assert_eq!(budget.usage().work, 4);

    for occupied in [false, true] {
        let drops = Rc::new(Cell::new(0));
        let value = occupied.then(|| PopProbe(Rc::clone(&drops)));
        let mut sequence = pop_sequence(value);
        let short = limited(1, 0);
        let error = match sequence.pop_for(&Controlled(&short)) {
            Ok(_) => panic!("one-under pop unexpectedly succeeded"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(short.poll(), Err(error));
        assert_eq!(sequence.len(), usize::from(occupied));
        assert_eq!(drops.get(), 0);
        drop(sequence);
        assert_eq!(drops.get(), usize::from(occupied));
    }
}

#[test]
fn prepaid_pop_preserves_the_sequence_at_every_abnormal_boundary() {
    for occupied in [false, true] {
        for boundary in [
            PopBoundary::Admission,
            PopBoundary::AdmissionPoll,
            PopBoundary::FinalPoll,
        ] {
            for stop in [
                AdmissionStop::Error,
                AdmissionStop::Cancel,
                AdmissionStop::Panic,
            ] {
                let drops = Rc::new(Cell::new(0));
                let value = occupied.then(|| PopProbe(Rc::clone(&drops)));
                let mut sequence = pop_sequence(value);
                let budget = PopBudget::new(boundary, stop);
                let result =
                    catch_unwind(AssertUnwindSafe(|| sequence.pop_for(&Controlled(&budget))));

                match stop {
                    AdmissionStop::Error => {
                        assert!(matches!(result.unwrap(), Err(CompilerError::Invalidated)));
                    }
                    AdmissionStop::Cancel => {
                        assert!(matches!(result.unwrap(), Err(CompilerError::Cancelled)));
                    }
                    AdmissionStop::Panic => assert!(result.is_err()),
                }
                assert_eq!(sequence.len(), usize::from(occupied));
                assert_eq!(drops.get(), 0);
                assert_eq!(budget.admissions.get(), 1);
                assert_eq!(
                    budget.control.usage().work,
                    if matches!(boundary, PopBoundary::FinalPoll) {
                        2
                    } else {
                        1
                    }
                );
                assert_eq!(
                    budget.polls.get(),
                    match (boundary, stop) {
                        (PopBoundary::Admission, AdmissionStop::Error | AdmissionStop::Panic) => 0,
                        (PopBoundary::Admission | PopBoundary::AdmissionPoll, _) => 1,
                        (PopBoundary::FinalPoll, _) => 2,
                    }
                );
                drop(sequence);
                assert_eq!(drops.get(), usize::from(occupied));
            }
        }
    }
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

    fn assert_stopped_without_cleanup_charge(&self, target: usize) {
        assert_eq!(self.seen.get(), target);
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
            AdmissionStop::Panic => panic!("retirement admission {target}"),
        }
    }
}

fn nested_resource_world() -> (World, Ty) {
    let mut world = world_with(&[]);
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(7))));
    world.structs.push(structure(
        vec![("resource".into(), Ty::Struct(StructId(0), Vec::new()))],
        false,
        None,
    ));
    world.enums.push(EnumInfo {
        module: ModuleId(0),
        name: "E".into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 0,
        generic_names: Vec::new(),
        bounds: Vec::new(),
        variants: vec![("Nested".into(), vec![Ty::Struct(StructId(1), Vec::new())])],
        labels: Vec::new(),
        is_pub: false,
        is_opaque: false,
        span: Span::new(0, 0),
    });
    (
        world,
        Ty::Tuple(vec![
            Ty::List(Box::new(Ty::Int)),
            Ty::Map(Box::new(Ty::Int), Box::new(Ty::Bool)),
            Ty::Enum(EnumId(0), Vec::new()),
        ]),
    )
}

#[test]
fn every_cleanup_owner_is_admitted_before_failure_cancellation_and_panic() {
    const ADMISSIONS: usize = 69;
    let (world, ty) = nested_resource_world();
    let before = ty.clone();
    let success = AdmissionBudget::new(None);
    assert_eq!(world.cleanup_fns_in(&success, &ty).unwrap(), [FnId(7)]);
    assert_eq!(success.admitted.borrow().as_slice(), vec![1; ADMISSIONS]);

    for target in 1..=ADMISSIONS {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = world.cleanup_fns_in(&budget, &ty);
            match stop {
                AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => unreachable!(),
            }
            budget.assert_stopped_without_cleanup_charge(target);
            assert_eq!(ty, before);
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| world.cleanup_fns_in(&budget, &ty)));
        assert!(result.is_err());
        budget.assert_stopped_without_cleanup_charge(target);
        assert_eq!(ty, before);
    }
    assert_eq!(world.cleanup_fns(&ty), [FnId(7)]);
}

#[test]
fn every_carriable_path_owner_is_admitted_before_failure_cancellation_and_panic() {
    const ADMISSIONS: usize = 3;
    let world = world_with(&[Builtin::TimeNowMs, Builtin::TimeSleepMs]);
    let success = AdmissionBudget::new(None);
    assert_eq!(world.carriable_effects_in(&success).unwrap(), ["time"]);
    assert_eq!(success.admitted.borrow().as_slice(), vec![1; ADMISSIONS]);

    for target in 1..=ADMISSIONS {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = world.carriable_effects_in(&budget);
            match stop {
                AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => unreachable!(),
            }
            budget.assert_stopped_without_cleanup_charge(target);
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| world.carriable_effects_in(&budget)));
        assert!(result.is_err());
        budget.assert_stopped_without_cleanup_charge(target);
    }
    assert_eq!(world.carriable_effects(), ["time"]);
}
