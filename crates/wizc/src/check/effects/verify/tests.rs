use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::{ExprId, ItemId};
use crate::check::effects::FnEffects;
use crate::check::effects::tests::limited;
use crate::check::types::{ModuleId, Ty};
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

struct FaultBudget {
    control: CompilerControl,
    admission_target: Cell<Option<(usize, InjectedStop)>>,
    poll_target: Cell<Option<(usize, InjectedStop)>>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    admission_polls: RefCell<Vec<usize>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl FaultBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            admission_target: Cell::new(None),
            poll_target: Cell::new(None),
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            admission_polls: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn stop_at_admission(&self, offset: usize, stop: InjectedStop) {
        self.admission_target
            .set(Some((self.admissions.get() + offset, stop)));
    }

    fn stop_at_poll(&self, offset: usize, stop: InjectedStop) {
        self.poll_target
            .set(Some((self.polls.get() + offset, stop)));
    }

    fn stop(&self, stop: InjectedStop, at: &str) -> Result<(), CompilerError> {
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("{at}"),
        }
    }

    fn assert_stopped(&self) {
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
    }
}

impl Budget for FaultBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if let Some((target, stop)) = self.poll_target.get()
            && poll == target
        {
            self.stop(stop, "verify poll")?;
        }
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
        self.admission_polls.borrow_mut().push(self.polls.get());
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        if let Some((target, stop)) = self.admission_target.get()
            && admission == target
        {
            return self.stop(stop, "verify owner admission");
        }
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn effects(world: &World, paths: &[&str]) -> EffectSet {
    EffectSet::of(paths.iter().map(|path| world.effects.lookup(path).unwrap()))
}

fn function_info(public: bool, declared_effects: EffectSet) -> world::FnInfo {
    world::FnInfo {
        module: ModuleId(world::STD_MODULES as u32),
        site: ItemId::Item(0),
        name: "sample".to_owned(),
        name_span: Span::new(0, 6),
        docs: String::new(),
        generics: 0,
        generic_names: Vec::new(),
        bounds: Vec::new(),
        witnesses: Vec::new(),
        conformance: None,
        params: Vec::new(),
        return_type: Ty::unit(),
        declared_effects,
        uses_span: Some(Span::new(10, 17)),
        signature_end: 10,
        effect_params: Vec::new(),
        body: ExprId(0),
        public,
        span: Span::new(0, 20),
    }
}

fn clause_fixture(
    exercised: &[&str],
) -> (World, EffectAnalysis, Vec<ModuleTables>, Vec<TableStorage>) {
    let mut world = World::new();
    world.builtins.clear();
    let ground = effects(&world, exercised);
    world.fns.push(function_info(false, EffectSet::new()));
    let summary = FnEffects {
        ground,
        ..FnEffects::default()
    };
    let mut analysis = EffectAnalysis::default();
    analysis.fns.push(summary);
    (
        world,
        analysis,
        vec![ModuleTables::default()],
        vec![TableStorage::default()],
    )
}

fn assert_error_or_cancel<T>(result: &Result<T, CompilerError>, stop: InjectedStop) {
    match stop {
        InjectedStop::Error => assert!(matches!(result, Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(result, Err(CompilerError::Cancelled))),
        InjectedStop::Panic => unreachable!("panic is caught at its boundary"),
    }
}

fn assert_stopped_call<T>(
    budget: &FaultBudget,
    stop: InjectedStop,
    call: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(call)).is_err()),
        _ => assert_error_or_cancel(&call(), stop),
    }
    budget.assert_stopped();
}

fn assert_difference_bill(
    world: &World,
    left: &EffectSet,
    right: &EffectSet,
    expected: &[&str],
    construction_work: u64,
    retirement_work: u64,
    storage: u64,
) {
    let budget = limited(construction_work + retirement_work, storage);
    let names = difference(&budget, world, left, right).unwrap();
    assert_eq!(names, expected);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: construction_work,
            storage,
            ..CompilerUsage::default()
        }
    );
    retire_names(&budget, names).unwrap();
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: construction_work + retirement_work,
            storage,
            ..CompilerUsage::default()
        }
    );

    let work_short = limited(construction_work - 1, storage);
    assert!(matches!(
        difference(&work_short, world, left, right),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let storage_short = limited(construction_work, storage - 1);
    assert!(matches!(
        difference(&storage_short, world, left, right),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let retirement_short = limited(construction_work + retirement_work - 1, storage);
    let names = difference(&retirement_short, world, left, right).unwrap();
    assert!(matches!(
        retire_names(&retirement_short, names),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn difference_has_exact_shell_member_and_retirement_bills() {
    let world = World::new();
    let empty = EffectSet::new();
    let io = effects(&world, &["io"]);
    let read_and_io = effects(&world, &["fs.read", "io"]);

    assert_difference_bill(&world, &empty, &empty, &[], 3, 1, 64);
    assert_difference_bill(&world, &io, &empty, &["io"], 7, 2, 96);
    assert_difference_bill(&world, &read_and_io, &empty, &["fs.read", "io"], 11, 3, 96);
}

#[test]
fn dead_kind_has_exact_empty_reachable_and_unreachable_bills() {
    for (dead, carriable, expected, work, storage) in [
        (&[][..], &[][..], Mismatch::Unperformable, 4, 64),
        (&["io"][..], &[][..], Mismatch::Unperformable, 8, 96),
        (&["io"][..], &["io"][..], Mismatch::Dead, 11, 64),
        (&["io", "net"][..], &[][..], Mismatch::Unperformable, 12, 96),
    ] {
        let budget = limited(work, storage);
        assert_eq!(dead_kind(&budget, dead, carriable).unwrap(), expected);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );

        let work_short = limited(work - 1, storage);
        assert!(matches!(
            dead_kind(&work_short, dead, carriable),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        let storage_short = limited(work, storage - 1);
        assert!(matches!(
            dead_kind(&storage_short, dead, carriable),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn verifier_option_none_has_one_exact_output_owner() {
    let world = World::new();
    let info = function_info(false, EffectSet::new());
    let empty = EffectSet::new();

    let budget = limited(4, 64);
    let diagnostic = verify_function(
        Clause {
            budget: &budget,
            world: &world,
            info: &info,
            actual: &empty,
            canonical_declared: &empty,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    assert!(diagnostic.as_ref().is_none());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 3,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    let storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    storage
        .publish_optional_diagnostic(&budget, &mut diagnostics, diagnostic)
        .unwrap();
    assert!(diagnostics.is_empty());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 4,
            storage: 64,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(2, 64), (3, 63)] {
        let budget = limited(work, storage);
        assert!(matches!(
            verify_function(
                Clause {
                    budget: &budget,
                    world: &world,
                    info: &info,
                    actual: &empty,
                    canonical_declared: &empty
                },
                &empty,
                &[],
                false
            ),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let retirement_short = limited(3, 64);
    let diagnostic = verify_function(
        Clause {
            budget: &retirement_short,
            world: &world,
            info: &info,
            actual: &empty,
            canonical_declared: &empty,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    let storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    assert!(matches!(
        storage.publish_optional_diagnostic(&retirement_short, &mut diagnostics, diagnostic,),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(diagnostics.is_empty());
}

#[test]
fn public_missing_none_uses_the_same_single_output_wrapper() {
    let world = World::new();
    let info = function_info(true, EffectSet::new());
    let empty = EffectSet::new();
    let budget = limited(14, 128);
    let diagnostic = verify_function(
        Clause {
            budget: &budget,
            world: &world,
            info: &info,
            actual: &empty,
            canonical_declared: &empty,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    assert!(diagnostic.as_ref().is_none());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 13,
            storage: 128,
            ..CompilerUsage::default()
        }
    );
    let storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    storage
        .publish_optional_diagnostic(&budget, &mut diagnostics, diagnostic)
        .unwrap();
    assert!(diagnostics.is_empty());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 14,
            storage: 128,
            ..CompilerUsage::default()
        }
    );

    for (work, storage) in [(12, 128), (13, 127)] {
        let budget = limited(work, storage);
        assert!(matches!(
            verify_function(
                Clause {
                    budget: &budget,
                    world: &world,
                    info: &info,
                    actual: &empty,
                    canonical_declared: &empty
                },
                &empty,
                &[],
                false
            ),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn scratch_and_output_admission_sequences_are_exact() {
    let world = World::new();
    let empty = EffectSet::new();
    let read_and_io = effects(&world, &["fs.read", "io"]);

    let difference_budget = FaultBudget::new();
    let names = difference(&difference_budget, &world, &read_and_io, &empty).unwrap();
    assert_eq!(difference_budget.admitted.borrow().as_slice(), &[1, 1, 1]);
    assert_eq!(difference_budget.polls.get(), 8);
    retire_names(&difference_budget, names).unwrap();

    let dead_budget = FaultBudget::new();
    assert_eq!(
        dead_kind(&dead_budget, &["io", "net"], &[]).unwrap(),
        Mismatch::Unperformable
    );
    assert_eq!(dead_budget.admitted.borrow().as_slice(), &[1, 1, 1]);
    assert_eq!(dead_budget.polls.get(), 7);

    let info = function_info(false, EffectSet::new());
    let output_budget = FaultBudget::new();
    let diagnostic = verify_function(
        Clause {
            budget: &output_budget,
            world: &world,
            info: &info,
            actual: &empty,
            canonical_declared: &empty,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    assert!(diagnostic.as_ref().is_none());
    assert_eq!(output_budget.admitted.borrow().as_slice(), &[1]);
    assert_eq!(output_budget.polls.get(), 3);
    output_budget.control.cancel_handle().cancel();
    assert_eq!(
        diagnostic.retire_in(&output_budget),
        Err(CompilerError::Cancelled)
    );

    let public = function_info(true, EffectSet::new());
    let public_budget = FaultBudget::new();
    let diagnostic = verify_function(
        Clause {
            budget: &public_budget,
            world: &world,
            info: &public,
            actual: &empty,
            canonical_declared: &empty,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    assert!(diagnostic.as_ref().is_none());
    assert_eq!(public_budget.admitted.borrow().as_slice(), &[1, 2]);
    assert_eq!(public_budget.polls.get(), 6);
    public_budget.control.cancel_handle().cancel();
    assert_eq!(
        diagnostic.retire_in(&public_budget),
        Err(CompilerError::Cancelled)
    );
}

#[test]
fn scratch_and_output_admission_stops_are_cleanup_free() {
    let world = World::new();
    let empty = EffectSet::new();
    let read_and_io = effects(&world, &["fs.read", "io"]);
    let info = function_info(false, EffectSet::new());

    for target in 1..=3 {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = FaultBudget::new();
            budget.stop_at_admission(target, stop);
            assert_stopped_call(&budget, stop, || {
                difference(&budget, &world, &read_and_io, &empty)
            });
            assert_eq!(read_and_io, effects(&world, &["fs.read", "io"]));

            let budget = FaultBudget::new();
            budget.stop_at_admission(target, stop);
            assert_stopped_call(&budget, stop, || dead_kind(&budget, &["io", "net"], &[]));
        }
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = FaultBudget::new();
        budget.stop_at_admission(1, stop);
        assert_stopped_call(&budget, stop, || {
            verify_function(
                Clause {
                    budget: &budget,
                    world: &world,
                    info: &info,
                    actual: &empty,
                    canonical_declared: &empty,
                },
                &empty,
                &[],
                false,
            )
        });
        assert_eq!(info.declared_effects, EffectSet::new());
    }
}

#[test]
fn difference_and_dead_kind_stop_at_destructive_and_output_polls() {
    let world = World::new();
    let empty = EffectSet::new();
    let read_and_io = effects(&world, &["fs.read", "io"]);
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = FaultBudget::new();
        budget.stop_at_poll(8, stop);
        assert_stopped_call(&budget, stop, || {
            difference(&budget, &world, &read_and_io, &empty)
        });

        for poll in [6, 7] {
            let budget = FaultBudget::new();
            budget.stop_at_poll(poll, stop);
            assert_stopped_call(&budget, stop, || dead_kind(&budget, &["io", "net"], &[]));
        }
    }
}

#[test]
fn wanted_option_is_admitted_before_none_and_retired_before_transfer() {
    let world = World::new();
    let info = function_info(true, EffectSet::new());
    let declared = EffectSet::new();

    let success = FaultBudget::new();
    let diagnostic = public_canonical(&success, &world, &info, &declared).unwrap();
    assert_eq!(diagnostic.as_ref().code, "uncanonical-effects");
    assert_eq!(success.admitted.borrow().as_slice(), &[1, 4, 1, 1, 2, 2]);
    let admission_polls = success.admission_polls.borrow();
    let transfer_poll = admission_polls[3];
    drop(admission_polls);
    success.control.cancel_handle().cancel();
    assert_eq!(
        diagnostic.retire_in(&success),
        Err(CompilerError::Cancelled)
    );

    for (work, storage) in [(0, 64), (1, 63)] {
        let budget = limited(work, storage);
        assert!(matches!(
            public_canonical(&budget, &world, &info, &declared),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(budget.usage().diagnostics, 0);
    }

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = FaultBudget::new();
        budget.stop_at_admission(1, stop);
        assert_stopped_call(&budget, stop, || {
            public_canonical(&budget, &world, &info, &declared)
        });
        assert_eq!(budget.control.usage().diagnostics, 0);

        let budget = FaultBudget::new();
        budget.stop_at_poll(transfer_poll, stop);
        assert_stopped_call(&budget, stop, || {
            public_canonical(&budget, &world, &info, &declared)
        });
        assert_eq!(info.declared_effects, EffectSet::new());
    }
}

#[test]
fn each_verifier_branch_uses_the_one_top_level_option_owner() {
    let world = World::new();
    let empty = EffectSet::new();

    let private_info = function_info(false, EffectSet::new());
    let actual = effects(&world, &["io"]);
    let private_budget = FaultBudget::new();
    let private = verify_function(
        Clause {
            budget: &private_budget,
            world: &world,
            info: &private_info,
            actual: &actual,
            canonical_declared: &empty,
        },
        &actual,
        &[],
        false,
    )
    .unwrap();
    assert!(private.as_ref().is_some());
    assert_eq!(private_budget.admitted.borrow()[0], 1);
    assert_eq!(
        private_budget
            .admitted
            .borrow()
            .iter()
            .filter(|work| **work == 4)
            .count(),
        1
    );
    private_budget.control.cancel_handle().cancel();
    assert_eq!(
        private.retire_in(&private_budget),
        Err(CompilerError::Cancelled)
    );

    let public_info = function_info(true, EffectSet::new());
    let public_budget = FaultBudget::new();
    let public = verify_function(
        Clause {
            budget: &public_budget,
            world: &world,
            info: &public_info,
            actual: &actual,
            canonical_declared: &empty,
        },
        &actual,
        &[],
        false,
    )
    .unwrap();
    assert!(public.as_ref().is_some());
    assert_eq!(public_budget.admitted.borrow()[0], 1);
    assert_eq!(public_budget.admitted.borrow()[1], 2);
    assert_eq!(
        public_budget
            .admitted
            .borrow()
            .iter()
            .filter(|work| **work == 4)
            .count(),
        1
    );
    public_budget.control.cancel_handle().cancel();
    assert_eq!(
        public.retire_in(&public_budget),
        Err(CompilerError::Cancelled)
    );

    let declared = effects(&world, &["fs.read", "fs.write"]);
    let canonical = world.effects.canonical(&declared);
    let canonical_info = function_info(true, declared);
    let canonical_budget = FaultBudget::new();
    let canonical_output = verify_function(
        Clause {
            budget: &canonical_budget,
            world: &world,
            info: &canonical_info,
            actual: &empty,
            canonical_declared: &canonical,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    assert!(canonical_output.as_ref().is_some());
    assert_eq!(&canonical_budget.admitted.borrow()[..3], &[1, 1, 4]);
    canonical_budget.control.cancel_handle().cancel();
    assert_eq!(
        canonical_output.retire_in(&canonical_budget),
        Err(CompilerError::Cancelled)
    );
}

#[test]
fn verifier_output_and_private_scratch_polls_are_atomic() {
    let world = World::new();
    let empty = EffectSet::new();
    let actual = effects(&world, &["io"]);
    let private_info = function_info(false, EffectSet::new());

    let private_success = FaultBudget::new();
    let private = verify_function(
        Clause {
            budget: &private_success,
            world: &world,
            info: &private_info,
            actual: &actual,
            canonical_declared: &empty,
        },
        &actual,
        &[],
        false,
    )
    .unwrap();
    let private_polls = private_success.polls.get();
    assert!(private.as_ref().is_some());
    private_success.control.cancel_handle().cancel();
    assert_eq!(
        private.retire_in(&private_success),
        Err(CompilerError::Cancelled)
    );

    for poll in [private_polls - 2, private_polls - 1, private_polls] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = FaultBudget::new();
            budget.stop_at_poll(poll, stop);
            assert_stopped_call(&budget, stop, || {
                verify_function(
                    Clause {
                        budget: &budget,
                        world: &world,
                        info: &private_info,
                        actual: &actual,
                        canonical_declared: &empty,
                    },
                    &actual,
                    &[],
                    false,
                )
            });
            assert_eq!(actual, effects(&world, &["io"]));
            assert!(private_info.declared_effects.is_empty());
        }
    }

    let private_empty = function_info(false, EffectSet::new());
    let public_empty = function_info(true, EffectSet::new());
    for (info, final_poll) in [(&private_empty, 3), (&public_empty, 6)] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = FaultBudget::new();
            budget.stop_at_poll(final_poll, stop);
            assert_stopped_call(&budget, stop, || {
                verify_function(
                    Clause {
                        budget: &budget,
                        world: &world,
                        info,
                        actual: &empty,
                        canonical_declared: &empty,
                    },
                    &empty,
                    &[],
                    false,
                )
            });
            assert!(info.declared_effects.is_empty());
        }
    }

    let public_missing = function_info(true, EffectSet::new());
    let public_success = FaultBudget::new();
    let output = verify_function(
        Clause {
            budget: &public_success,
            world: &world,
            info: &public_missing,
            actual: &actual,
            canonical_declared: &empty,
        },
        &actual,
        &[],
        false,
    )
    .unwrap();
    let public_polls = public_success.polls.get();
    assert!(output.as_ref().is_some());
    public_success.control.cancel_handle().cancel();
    assert_eq!(
        output.retire_in(&public_success),
        Err(CompilerError::Cancelled)
    );
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = FaultBudget::new();
        budget.stop_at_poll(public_polls, stop);
        assert_stopped_call(&budget, stop, || {
            verify_function(
                Clause {
                    budget: &budget,
                    world: &world,
                    info: &public_missing,
                    actual: &actual,
                    canonical_declared: &empty,
                },
                &actual,
                &[],
                false,
            )
        });
    }

    let declared = effects(&world, &["fs.read", "fs.write"]);
    let canonical = world.effects.canonical(&declared);
    let canonical_info = function_info(true, declared);
    let canonical_success = FaultBudget::new();
    let output = verify_function(
        Clause {
            budget: &canonical_success,
            world: &world,
            info: &canonical_info,
            actual: &empty,
            canonical_declared: &canonical,
        },
        &empty,
        &[],
        false,
    )
    .unwrap();
    let canonical_polls = canonical_success.polls.get();
    assert!(output.as_ref().is_some());
    canonical_success.control.cancel_handle().cancel();
    assert_eq!(
        output.retire_in(&canonical_success),
        Err(CompilerError::Cancelled)
    );
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = FaultBudget::new();
        budget.stop_at_poll(canonical_polls, stop);
        assert_stopped_call(&budget, stop, || {
            verify_function(
                Clause {
                    budget: &budget,
                    world: &world,
                    info: &canonical_info,
                    actual: &empty,
                    canonical_declared: &canonical,
                },
                &empty,
                &[],
                false,
            )
        });
    }
}

#[test]
fn option_consumption_precedes_diagnostic_publication() {
    for exercised in [&[][..], &["io"][..]] {
        let (world, analysis, mut tables, storage) = clause_fixture(exercised);
        let success = FaultBudget::new();
        clauses(
            &success,
            &world,
            &[],
            &analysis,
            &mut tables,
            &storage,
            false,
        )
        .unwrap();
        let polls = success.polls.get();
        assert_eq!(
            tables[0].diagnostics.len(),
            usize::from(!exercised.is_empty())
        );
        success.control.cancel_handle().cancel();
        drop(tables);

        let consumer_poll = if exercised.is_empty() {
            polls - 1
        } else {
            polls - 2
        };
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let (world, analysis, mut tables, storage) = clause_fixture(exercised);
            let budget = FaultBudget::new();
            budget.stop_at_poll(consumer_poll, stop);
            assert_stopped_call(&budget, stop, || {
                clauses(
                    &budget,
                    &world,
                    &[],
                    &analysis,
                    &mut tables,
                    &storage,
                    false,
                )
            });
            assert!(tables[0].diagnostics.is_empty());
            assert_eq!(storage[0].diagnostic_capacity(), 0);
            drop(tables);
            budget.assert_stopped();
        }
    }
}

#[test]
fn the_difference_names_effects_missing_from_the_right_side() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let world = World::new();
    let io = world.effects.lookup("io").unwrap();
    let read = world.effects.lookup("fs.read").unwrap();
    let write = world.effects.lookup("fs.write").unwrap();
    let left = EffectSet::of([io, read, write]);
    let right = EffectSet::of([read]);
    let mut names = difference(&budget, &world, &left, &right).unwrap();
    names.sort_unstable();
    assert_eq!(names, vec!["fs.write", "io"]);
    retire_names(&budget, names).unwrap();
    let names = difference(&budget, &world, &right, &left).unwrap();
    assert!(names.is_empty());
    retire_names(&budget, names).unwrap();
}

#[test]
fn dead_effects_nothing_can_perform_are_unperformable() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        dead_kind(&budget, &["fs.write"], &["fs.read"]).unwrap(),
        Mismatch::Unperformable
    );
    assert_eq!(
        dead_kind(&budget, &["fs.write", "io"], &["io"]).unwrap(),
        Mismatch::Dead
    );
    assert_eq!(
        dead_kind(&budget, &["io"], &["io", "fs.read"]).unwrap(),
        Mismatch::Dead
    );
}

#[test]
fn the_work_limit_stops_a_difference_and_cancellation_stops_a_dead_kind() {
    let world = World::new();
    let io = world.effects.lookup("io").unwrap();
    let left = EffectSet::of([io]);
    let right = EffectSet::new();
    let budget = CompilerControl::new(
        CompilerLimits {
            work: 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        difference(&budget, &world, &left, &right).err(),
        Some(CompilerError::BudgetExceeded { .. })
    ));

    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        dead_kind(&cancelled, &["io"], &[]).err(),
        Some(CompilerError::Cancelled)
    );
}
