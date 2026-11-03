use super::*;

use std::cell::{Cell, RefCell};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits};
use crate::diagnostics::Applicability;

const CHILD_PUBLICATION_POLL: usize = 6;

struct FinalPollBudget {
    control: CompilerControl,
    stop: Cell<Option<InjectedStop>>,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
}

impl FinalPollBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
            stop: Cell::new(None),
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
        }
    }

    fn stop_at_publication(&self, stop: InjectedStop) {
        self.polls.set(0);
        self.stop.set(Some(stop));
    }
}

impl Budget for FinalPollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let polls = self.polls.get() + 1;
        self.polls.set(polls);
        if polls != CHILD_PUBLICATION_POLL {
            return self.control.poll();
        }
        match self.stop.get() {
            None => self.control.poll(),
            Some(InjectedStop::Cancel) => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            Some(InjectedStop::Error) => Err(self.control.stop_error(CompilerError::Invalidated)),
            Some(InjectedStop::Panic) => panic!("child publication poll"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.work(work)?;
        self.admitted.borrow_mut().push(work);
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
        }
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
        self.control.work(work)?;
        self.admitted.borrow_mut().push(work);
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        match stop {
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Panic => panic!("retirement admission {target}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn assert_injected_stop(stop: InjectedStop, run: impl FnOnce() -> Result<(), CompilerError>) {
    match stop {
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}

fn nested_diagnostic() -> Diagnostic {
    Diagnostic {
        code: "fixture",
        severity: Severity::Warning,
        span: Span::new(0, 1),
        message: "bad".into(),
        labels: vec![Label {
            span: Span::new(2, 3),
            message: "here".into(),
        }],
        fixits: vec![FixIt {
            message: "fix".into(),
            applicability: Applicability::MaybeIncorrect,
            edits: vec![TextEdit {
                span: Span::new(0, 1),
                replacement: "ok".into(),
            }],
        }],
    }
}

#[test]
fn copies_preserve_every_field_without_producing_another_source_diagnostic() {
    let original = Diagnostic {
        code: "fixture",
        severity: Severity::Warning,
        span: Span::new(0, 1),
        message: "bad".into(),
        labels: vec![Label {
            span: Span::new(2, 3),
            message: "here".into(),
        }],
        fixits: vec![FixIt {
            message: "fix".into(),
            applicability: Applicability::MaybeIncorrect,
            edits: vec![TextEdit {
                span: Span::new(0, 1),
                replacement: "ok".into(),
            }],
        }],
    };
    for (work, storage, succeeds) in [(27, 368, true), (26, 368, false), (27, 367, false)] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = copy(&meter, &original);
        if succeeds {
            assert_eq!(result.unwrap(), original);
            assert_eq!(meter.usage().work, 27);
            assert_eq!(meter.usage().storage, 368);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert_eq!(meter.usage().diagnostics, 0);
    }
}

#[test]
fn new_source_diagnostics_have_a_distinct_exact_admission() {
    for diagnostics in [0, 1] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work: 8,
                storage: 68,
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = new(
            &meter,
            Severity::Error,
            "fixture",
            Span::new(0, 1),
            format_args!("bad"),
        );
        if diagnostics == 1 {
            assert_eq!(
                result.unwrap(),
                Diagnostic::error("fixture", Span::new(0, 1), "bad")
            );
            assert_eq!(meter.usage().work, 8);
            assert_eq!(meter.usage().storage, 68);
            assert_eq!(meter.usage().diagnostics, 1);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(meter.usage(), CompilerUsage::default());
        }
    }
}

#[test]
fn numeric_builders_follow_admission_and_precharge_conversion_before_display() {
    use std::cell::Cell;

    struct Number<'cell>(usize, &'cell Cell<usize>);
    impl fmt::Display for Number<'_> {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.1.set(self.1.get() + 1);
            fmt::Display::fmt(&self.0, formatter)
        }
    }

    for (diagnostics, work, storage, built_expected, succeeds) in [
        (0, 15, 72, false, false),
        (1, 4, 72, false, false),
        (1, 15, 72, true, true),
        (1, 14, 72, true, false),
        (1, 15, 71, true, false),
    ] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let built = Cell::new(false);
        let rendered = Cell::new(0);
        let left = Number(12, &rendered);
        let right = Number(34, &rendered);
        let result = new_with(&meter, Severity::Error, "arity", Span::new(0, 1), || {
            built.set(true);
            meter.work(2)?;
            format_text(&meter, format_args!("{left}/{right}"))
        });
        if succeeds {
            assert_eq!(
                result.unwrap(),
                Diagnostic::error("arity", Span::new(0, 1), "12/34")
            );
            assert_eq!(rendered.get(), 2);
            assert_eq!(meter.usage().work, 15);
            assert_eq!(meter.usage().storage, 72);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.poll(), Err(error));
        }
        assert_eq!(built.get(), built_expected);
        assert_eq!(meter.usage().diagnostics, diagnostics);
        if !built_expected {
            assert_eq!(rendered.get(), 0);
            assert_eq!(meter.usage().work, diagnostics);
            assert_eq!(meter.usage().storage, diagnostics * LOGICAL_NODE_BYTES);
        }
    }
}

#[test]
fn lazy_builder_cancellation_never_returns_a_diagnostic() {
    for before in [true, false] {
        let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
        let cancel = meter.cancel_handle();
        if before {
            assert!(cancel.cancel());
        }
        let result = new_with(&meter, Severity::Error, "arity", Span::new(0, 1), || {
            assert!(!before);
            assert!(cancel.cancel());
            Ok(String::new())
        });
        let error = result.unwrap_err();
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(meter.poll(), Err(error));
        assert_eq!(meter.usage().diagnostics, u64::from(!before));
    }
}

#[test]
fn lazy_builder_error_observes_a_sticky_cancellation() {
    let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert_eq!(
        new_with(&meter, Severity::Error, "arity", Span::new(0, 1), || Err(
            CompilerError::Invalidated
        ),),
        Err(CompilerError::Invalidated)
    );

    let meter = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let cancel = meter.cancel_handle();
    assert_eq!(
        new_with(&meter, Severity::Error, "arity", Span::new(0, 1), || {
            assert!(cancel.cancel());
            Err(CompilerError::Invalidated)
        },),
        Err(CompilerError::Cancelled)
    );
}

#[test]
fn text_edits_preserve_utf8_with_exact_record_and_text_admission() {
    for (work, storage, succeeds) in [(6, 100, true), (5, 100, false), (6, 99, false)] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut edits = new_edits(&meter).unwrap();
        let mut capacity = 0;
        let result = push_edit(
            &meter,
            &mut edits,
            &mut capacity,
            Span::new(2, 4),
            format_args!("λ"),
        );
        if succeeds {
            assert_eq!(
                edits.as_mut().as_slice(),
                &[TextEdit {
                    span: Span::new(2, 4),
                    replacement: "λ".to_owned()
                }]
            );
            assert_eq!(result, Ok(()));
            assert_eq!(meter.usage().work, 6);
            assert_eq!(meter.usage().storage, 100);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.poll(), Err(error));
            assert!(edits.as_mut().is_empty());
        }
        assert_eq!(capacity, if succeeds { 4 } else { 0 });
        assert_eq!(meter.usage().diagnostics, 0);
    }
}

#[test]
fn label_growth_commits_content_and_capacity_only_at_the_exact_limit() {
    for (work, storage, succeeds) in [(4, 100, true), (3, 100, false), (4, 99, false)] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut diagnostic = Diagnostic::error("fixture", Span::new(0, 1), "bad");
        let mut capacity = 0;
        let result = push_label(
            &meter,
            &mut diagnostic,
            &mut capacity,
            Span::new(2, 3),
            format_args!("x"),
        );

        if succeeds {
            assert_eq!(
                diagnostic.labels,
                [Label {
                    span: Span::new(2, 3),
                    message: "x".to_owned(),
                }]
            );
            assert_eq!(result, Ok(()));
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: 4,
                    storage: 100,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(capacity, 4);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(diagnostic.labels.is_empty());
            assert_eq!(capacity, 0);
        }
    }
}

#[test]
fn fixit_growth_commits_content_and_capacity_only_at_the_exact_limit() {
    for (work, storage, succeeds) in [(5, 100, true), (4, 100, false), (5, 99, false)] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let edits = new_edits(&meter).unwrap();
        let mut diagnostic = Diagnostic::error("fixture", Span::new(0, 1), "bad");
        let mut capacity = 0;
        let result = push_fixit(
            &meter,
            &mut diagnostic,
            &mut capacity,
            format_args!("x"),
            edits,
            Applicability::MaybeIncorrect,
        );

        if succeeds {
            assert_eq!(
                diagnostic.fixits,
                [FixIt {
                    message: "x".to_owned(),
                    edits: Vec::new(),
                    applicability: Applicability::MaybeIncorrect,
                }]
            );
            assert_eq!(result, Ok(()));
            assert_eq!(
                meter.usage(),
                CompilerUsage {
                    work: 5,
                    storage: 100,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(capacity, 4);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(diagnostic.fixits.is_empty());
            assert_eq!(capacity, 0);
        }
    }
}

#[test]
fn fixit_growth_preserves_owned_edits_and_leaves_no_partial_fixit_on_refusal() {
    for (work, storage, succeeds) in [(24, 368, true), (23, 368, false), (24, 367, false)] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut diagnostic = Diagnostic::error("fixture", Span::new(1, 5), "bad");
        let mut capacity = 0;
        let mut edits = new_edits(&meter).unwrap();
        push_edit(
            &meter,
            &mut edits,
            &mut 0,
            Span::new(2, 4),
            format_args!("λ"),
        )
        .unwrap();
        push_fixit(
            &meter,
            &mut diagnostic,
            &mut capacity,
            format_args!("one"),
            edits,
            Applicability::MachineApplicable,
        )
        .unwrap();
        assert_eq!(meter.usage().work, 12);
        assert_eq!(meter.usage().storage, 200);
        assert_eq!(capacity, 4);
        let first = diagnostic.clone();
        let mut edits = new_edits(&meter).unwrap();
        push_edit(
            &meter,
            &mut edits,
            &mut 0,
            Span::new(2, 4),
            format_args!("λ"),
        )
        .unwrap();
        let result = push_fixit(
            &meter,
            &mut diagnostic,
            &mut capacity,
            format_args!("two"),
            edits,
            Applicability::MaybeIncorrect,
        );
        if succeeds {
            assert_eq!(
                diagnostic.fixits,
                vec![
                    FixIt {
                        message: "one".to_owned(),
                        edits: vec![TextEdit {
                            span: Span::new(2, 4),
                            replacement: "λ".to_owned(),
                        }],
                        applicability: Applicability::MachineApplicable
                    },
                    FixIt {
                        message: "two".to_owned(),
                        edits: vec![TextEdit {
                            span: Span::new(2, 4),
                            replacement: "λ".to_owned(),
                        }],
                        applicability: Applicability::MaybeIncorrect
                    },
                ]
            );
            assert_eq!(result, Ok(()));
            assert_eq!(meter.usage().work, 24);
            assert_eq!(meter.usage().storage, 368);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(meter.poll(), Err(error));
            assert_eq!(diagnostic, first);
        }
        assert_eq!(capacity, 4);
        assert_eq!(meter.usage().diagnostics, 0);
    }
}

#[test]
fn nested_copy_admits_each_owner_before_every_abnormal_exit() {
    let original = nested_diagnostic();
    let success = AdmissionBudget::new(None);
    assert_eq!(copy(&success, &original).unwrap(), original);
    assert_eq!(success.admitted.borrow().as_slice(), &[4, 2, 1, 2, 2]);

    for target in 1..=5 {
        for stop in [InjectedStop::Error, InjectedStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let result = copy(&budget, &original);
            match stop {
                InjectedStop::Error => {
                    assert!(matches!(result, Err(CompilerError::Invalidated)));
                }
                InjectedStop::Cancel => {
                    assert!(matches!(result, Err(CompilerError::Cancelled)));
                }
                InjectedStop::Panic => unreachable!(),
            }
            assert_eq!(budget.seen.get(), target);
            assert_eq!(original, nested_diagnostic());
        }

        let budget = AdmissionBudget::new(Some((target, InjectedStop::Panic)));
        let result = catch_unwind(AssertUnwindSafe(|| copy(&budget, &original)));
        assert!(result.is_err());
        assert_eq!(budget.seen.get(), target);
        assert_eq!(original, nested_diagnostic());
    }
}

#[test]
fn lazy_message_panic_happens_only_after_the_base_owner_admission() {
    let budget = AdmissionBudget::new(None);
    let result = catch_unwind(AssertUnwindSafe(|| {
        new_with(&budget, Severity::Error, "fixture", Span::new(0, 1), || {
            panic!("message builder")
        })
    }));
    assert!(result.is_err());
    assert_eq!(budget.admitted.borrow().as_slice(), &[4]);
    assert_eq!(budget.control.usage().diagnostics, 1);
}

#[test]
fn child_admission_stops_leave_existing_collections_unchanged() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = AdmissionBudget::new(Some((2, stop)));
        let mut edits = new_edits(&budget).unwrap();
        let mut capacity = 0;
        let mut run = || {
            push_edit(
                &budget,
                &mut edits,
                &mut capacity,
                Span::new(0, 0),
                format_args!("x"),
            )
        };
        match stop {
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
            InjectedStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)));
            }
            InjectedStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)));
            }
        }
        assert!(edits.as_mut().is_empty());
        assert_eq!(capacity, 0);

        let budget = AdmissionBudget::new(Some((1, stop)));
        let mut diagnostic = Diagnostic::error("fixture", Span::new(0, 0), "bad");
        let mut capacity = 0;
        let mut run = || {
            push_label(
                &budget,
                &mut diagnostic,
                &mut capacity,
                Span::new(0, 0),
                format_args!("x"),
            )
        };
        match stop {
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
            InjectedStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)));
            }
            InjectedStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)));
            }
        }
        assert!(diagnostic.labels.is_empty());
        assert_eq!(capacity, 0);

        let budget = AdmissionBudget::new(Some((2, stop)));
        let edits = new_edits(&budget).unwrap();
        let mut diagnostic = Diagnostic::error("fixture", Span::new(0, 0), "bad");
        let mut capacity = 0;
        let run = || {
            push_fixit(
                &budget,
                &mut diagnostic,
                &mut capacity,
                format_args!("x"),
                edits,
                Applicability::MaybeIncorrect,
            )
        };
        match stop {
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
            InjectedStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)));
            }
            InjectedStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)));
            }
        }
        assert!(diagnostic.fixits.is_empty());
        assert_eq!(capacity, 0);
    }
}

#[test]
fn final_poll_stops_leave_child_publication_atomic() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = FinalPollBudget::new();
        let mut edits = new_edits(&budget).unwrap();
        budget.stop_at_publication(stop);
        let mut capacity = 0;
        assert_injected_stop(stop, || {
            push_edit(
                &budget,
                &mut edits,
                &mut capacity,
                Span::new(1, 2),
                format_args!("x"),
            )
        });
        assert_eq!(budget.polls.get(), CHILD_PUBLICATION_POLL);
        assert_eq!(budget.admitted.borrow().as_slice(), [1, 2]);
        assert!(edits.as_mut().is_empty());
        assert_eq!(capacity, 0);

        let budget = FinalPollBudget::new();
        budget.stop_at_publication(stop);
        let mut diagnostic = Diagnostic::error("fixture", Span::new(0, 1), "bad");
        let mut capacity = 0;
        assert_injected_stop(stop, || {
            push_label(
                &budget,
                &mut diagnostic,
                &mut capacity,
                Span::new(1, 2),
                format_args!("x"),
            )
        });
        assert_eq!(budget.polls.get(), CHILD_PUBLICATION_POLL);
        assert_eq!(budget.admitted.borrow().as_slice(), [2]);
        assert!(diagnostic.labels.is_empty());
        assert_eq!(capacity, 0);

        let budget = FinalPollBudget::new();
        let mut owned_edits = new_edits(&budget).unwrap();
        let mut edit_capacity = 0;
        push_edit(
            &budget,
            &mut owned_edits,
            &mut edit_capacity,
            Span::new(1, 2),
            format_args!("owned"),
        )
        .unwrap();
        assert_eq!(budget.admitted.borrow().as_slice(), [1, 2]);
        budget.stop_at_publication(stop);
        let mut diagnostic = Diagnostic::error("fixture", Span::new(0, 1), "bad");
        let mut capacity = 0;
        assert_injected_stop(stop, || {
            push_fixit(
                &budget,
                &mut diagnostic,
                &mut capacity,
                format_args!("x"),
                owned_edits,
                Applicability::MachineApplicable,
            )
        });
        assert_eq!(budget.polls.get(), CHILD_PUBLICATION_POLL);
        assert_eq!(budget.admitted.borrow().as_slice(), [1, 2, 2]);
        assert!(diagnostic.fixits.is_empty());
        assert_eq!(capacity, 0);
    }
}
