use super::*;
use crate::ast::{self, ExprKind};
use crate::check::ModuleTables;
use crate::check::effect_check::{EffectAnalysis, SlotEffects};
use crate::check::world::Builtin;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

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

fn world_with(kinds: &[Builtin]) -> World {
    let mut world = World::new();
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

fn found_with(world: &World, paths: &[&str]) -> FnEffects {
    let mut found = FnEffects::default();
    for path in paths {
        found.ground.insert(world.effects.lookup(path).unwrap());
    }
    found
}

struct Fixture {
    world: World,
    module: ast::Module,
    tables: ModuleTables,
    analysis: EffectAnalysis,
}

impl Fixture {
    fn new(kinds: &[Builtin]) -> Self {
        let mut module = ast::Module::default();
        module.exprs.push(ast::Expr {
            kind: ExprKind::Hole,
            span: Span::new(2, 5),
        });
        Self {
            world: world_with(kinds),
            module,
            tables: ModuleTables::default(),
            analysis: EffectAnalysis::default(),
        }
    }

    fn walker<'a>(&'a self, budget: &'a dyn Budget) -> Result<Walker<'a>, CompilerError> {
        Walker::new(
            budget,
            true,
            &self.world,
            &self.module,
            &self.analysis,
            &self.tables,
            SlotEffects::new_in(budget)?,
        )
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Error,
    Cancel,
    Panic,
}

struct FaultBudget {
    control: CompilerControl,
    admission_target: Cell<Option<(usize, Stop)>>,
    poll_target: Cell<Option<(usize, Stop)>>,
    admissions: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl FaultBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(Default::default()),
            admission_target: Cell::new(None),
            poll_target: Cell::new(None),
            admissions: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn stop_at_admission(&self, offset: usize, stop: Stop) {
        self.admission_target
            .set(Some((self.admissions.get() + offset, stop)));
    }

    fn stop_at_poll(&self, offset: usize, stop: Stop) {
        self.poll_target
            .set(Some((self.polls.get() + offset, stop)));
    }

    fn assert_stopped(&self) {
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("stop usage")
        );
    }

    fn stop(&self, stop: Stop, at: &str) -> Result<(), CompilerError> {
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            Stop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            Stop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            Stop::Panic => panic!("{at}"),
        }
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
            self.stop(stop, "report poll")?;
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
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        if let Some((target, stop)) = self.admission_target.get()
            && admission == target
        {
            return self.stop(stop, "report owner admission");
        }
        Ok(())
    }
}

fn assert_error_or_cancel<T>(result: Result<T, CompilerError>, stop: Stop) {
    match stop {
        Stop::Error => assert!(matches!(result, Err(CompilerError::Invalidated))),
        Stop::Cancel => assert!(matches!(result, Err(CompilerError::Cancelled))),
        Stop::Panic => unreachable!("panic is caught at its boundary"),
    }
}

fn assert_stopped_call<T>(
    budget: &FaultBudget,
    stop: Stop,
    call: impl FnOnce() -> Result<T, CompilerError>,
) {
    match stop {
        Stop::Panic => assert!(catch_unwind(AssertUnwindSafe(call)).is_err()),
        _ => assert_error_or_cancel(call(), stop),
    }
    budget.assert_stopped();
}

fn assert_forbidden_bill(
    kinds: &[Builtin],
    paths: &[&str],
    expected: &[&str],
    construction_work: u64,
    retirement_work: u64,
    storage: u64,
) {
    let world = world_with(kinds);
    let found = found_with(&world, paths);
    let budget = limited(construction_work + retirement_work, storage);
    let forbidden = forbidden_names(&budget, &world, &found).unwrap();
    assert_eq!(forbidden, expected);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: construction_work,
            storage,
            ..CompilerUsage::default()
        }
    );
    retire_names(&budget, forbidden).unwrap();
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
        forbidden_names(&work_short, &world, &found),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let storage_short = limited(construction_work, storage - 1);
    assert!(matches!(
        forbidden_names(&storage_short, &world, &found),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let retirement_short = limited(construction_work + retirement_work - 1, storage);
    let forbidden = forbidden_names(&retirement_short, &world, &found).unwrap();
    assert!(matches!(
        retire_names(&retirement_short, forbidden),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn report_text_scratch_has_exact_construction_and_retirement_bills() {
    let cases: &[(&[&str], &str, &str, u64, u64)] = &[
        (&[], ", ", "", 1, 0),
        (&["io"], ", ", "io", 6, 4),
        (
            &["fs.read", "io", "net"],
            " or ",
            "fs.read or io or net",
            48,
            28,
        ),
    ];
    for &(names, separator, expected, work, storage) in cases {
        let retirement_work = u64::from(!expected.is_empty());
        let budget = limited(work + retirement_work, storage);
        let joined = join_names(&budget, names, separator).unwrap();
        assert_eq!(joined, expected);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        retire_text(&budget, joined).unwrap();
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: work + retirement_work,
                storage,
                ..CompilerUsage::default()
            }
        );

        let work_short = limited(work - 1, storage);
        assert!(matches!(
            join_names(&work_short, names, separator),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        if storage != 0 {
            let storage_short = limited(work, storage - 1);
            assert!(matches!(
                join_names(&storage_short, names, separator),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
        if retirement_work != 0 {
            let retirement_short = limited(work, storage);
            let joined = join_names(&retirement_short, names, separator).unwrap();
            assert!(matches!(
                retire_text(&retirement_short, joined),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }

    let descriptions = [
        ("", "forwards a parameter's effects", 32, 30),
        ("io", "uses io", 14, 10),
    ];
    for (clause, expected, work, storage) in descriptions {
        let budget = limited(work + 1, storage);
        let description = escape_description(&budget, clause).unwrap();
        assert_eq!(description, expected);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        retire_text(&budget, description).unwrap();
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: work + 1,
                storage,
                ..CompilerUsage::default()
            }
        );

        let work_short = limited(work - 1, storage);
        assert!(matches!(
            escape_description(&work_short, clause),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        let storage_short = limited(work, storage - 1);
        assert!(matches!(
            escape_description(&storage_short, clause),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        let retirement_short = limited(work, storage);
        let description = escape_description(&retirement_short, clause).unwrap();
        assert!(matches!(
            retire_text(&retirement_short, description),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn forbidden_name_scratch_has_exact_empty_single_and_multiple_bills() {
    assert_forbidden_bill(&[], &[], &[], 3, 1, 64);
    assert_forbidden_bill(&[Builtin::TimeNowMs], &["time"], &["time"], 20, 2, 96);
    assert_forbidden_bill(
        &[Builtin::TimeNowMs, Builtin::RandomInt],
        &["random", "time"],
        &["random", "time"],
        49,
        3,
        96,
    );
}

#[test]
fn every_report_scratch_owner_is_admitted_before_construction() {
    let joined_budget = FaultBudget::new();
    let joined = join_names(&joined_budget, &["io"], " or ").unwrap();
    assert!(joined_budget.admitted.borrow().is_empty());
    assert_eq!(joined_budget.polls.get(), 2);
    retire_text(&joined_budget, joined).unwrap();

    for (clause, expected_polls) in [("", 1), ("io", 4)] {
        let description_budget = FaultBudget::new();
        let description = escape_description(&description_budget, clause).unwrap();
        assert!(description_budget.admitted.borrow().is_empty());
        assert_eq!(description_budget.polls.get(), expected_polls);
        retire_text(&description_budget, description).unwrap();
    }

    let world = world_with(&[Builtin::TimeNowMs, Builtin::RandomInt]);
    for (paths, expected, expected_polls) in [
        (&[][..], &[1][..], 2),
        (&["time"][..], &[1, 1][..], 5),
        (&["random", "time"][..], &[1, 1, 1][..], 8),
    ] {
        let found = found_with(&world, paths);
        let names_budget = FaultBudget::new();
        let names = forbidden_names(&names_budget, &world, &found).unwrap();
        assert_eq!(names_budget.admitted.borrow().as_slice(), expected);
        assert_eq!(names_budget.polls.get(), expected_polls);
        retire_names(&names_budget, names).unwrap();
    }
}

#[test]
fn forbidden_name_admission_stops_leave_no_uncovered_owner() {
    let world = world_with(&[Builtin::TimeNowMs, Builtin::RandomInt]);
    for (paths, owners) in [
        (&[][..], 1),
        (&["time"][..], 2),
        (&["random", "time"][..], 3),
    ] {
        let found = found_with(&world, paths);
        for target in 1..=owners {
            for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                let budget = FaultBudget::new();
                budget.stop_at_admission(target, stop);
                assert_stopped_call(&budget, stop, || forbidden_names(&budget, &world, &found));
            }
        }
    }
}

#[test]
fn report_scratch_final_polls_discard_prepaid_owners_without_more_work() {
    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = FaultBudget::new();
        budget.stop_at_poll(6, stop);
        assert_stopped_call(&budget, stop, || {
            join_names(&budget, &["fs.read", "io", "net"], " or ")
        });

        for (clause, final_poll) in [("", 1), ("io", 4)] {
            let budget = FaultBudget::new();
            budget.stop_at_poll(final_poll, stop);
            assert_stopped_call(&budget, stop, || escape_description(&budget, clause));
        }

        let world = world_with(&[Builtin::TimeNowMs, Builtin::RandomInt]);
        let found = found_with(&world, &["random", "time"]);
        let budget = FaultBudget::new();
        budget.stop_at_poll(8, stop);
        assert_stopped_call(&budget, stop, || forbidden_names(&budget, &world, &found));
    }
}

#[test]
fn escape_reporting_publishes_only_after_its_last_owner_and_final_poll() {
    for clause in ["", "io"] {
        let fixture = Fixture::new(&[]);
        let mut found = found_with(
            &fixture.world,
            if clause.is_empty() { &[] } else { &["io"] },
        );
        if clause.is_empty() {
            found.params.insert(0);
        }

        let success = FaultBudget::new();
        let mut walker = fixture.walker(&success).unwrap();
        let admission_start = success.admissions.get();
        let poll_start = success.polls.get();
        walker.report_escape(ExprId(0), &found).unwrap();
        let operation_admissions = success.admitted.borrow()[admission_start..].to_vec();
        let operation_polls = success.polls.get() - poll_start;
        assert_eq!(operation_admissions.first(), Some(&4));
        assert_eq!(operation_admissions.last(), Some(&1));
        let outcome = walker.finish().unwrap();
        let diagnostics = outcome.diagnostics.as_ref();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "escaping-effectful-fn");
        let description = if clause.is_empty() {
            "forwards a parameter's effects"
        } else {
            "uses io"
        };
        assert_eq!(
            diagnostics[0].message,
            format!(
                "this function value {description}, so it cannot be stored or returned: a bare \
                 `fn` type in data means authority-free, and effect rows in types arrive in v0.3"
            )
        );
        success.control.cancel_handle().cancel();
        drop(outcome);

        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = FaultBudget::new();
            let mut walker = fixture.walker(&budget).unwrap();
            budget.stop_at_admission(operation_admissions.len(), stop);
            assert_stopped_call(&budget, stop, || walker.report_escape(ExprId(0), &found));
            assert_eq!(walker.diagnostics.logical_capacity(), 0);
            drop(walker);
            budget.assert_stopped();

            let budget = FaultBudget::new();
            let mut walker = fixture.walker(&budget).unwrap();
            budget.stop_at_poll(operation_polls, stop);
            assert_stopped_call(&budget, stop, || walker.report_escape(ExprId(0), &found));
            assert_eq!(walker.diagnostics.logical_capacity(), 0);
            drop(walker);
            budget.assert_stopped();
        }
    }
}

#[test]
fn deterministic_forbidden_names_publish_only_after_every_member_is_covered() {
    let fixture = Fixture::new(&[Builtin::TimeNowMs, Builtin::RandomInt]);
    for (paths, message, expected_admissions) in [
        (
            &["time"][..],
            "a deterministic scope cannot exercise time authority",
            &[1, 1, 4][..],
        ),
        (
            &["random", "time"][..],
            "a deterministic scope cannot exercise random or time authority",
            &[1, 1, 1, 4][..],
        ),
    ] {
        let found = found_with(&fixture.world, paths);
        let budget = FaultBudget::new();
        let mut walker = fixture.walker(&budget).unwrap();
        let admission_start = budget.admissions.get();
        walker.check_deterministic_scope(ExprId(0), &found).unwrap();
        assert_eq!(
            &budget.admitted.borrow()[admission_start..],
            expected_admissions
        );
        let outcome = walker.finish().unwrap();
        let diagnostics = outcome.diagnostics.as_ref();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "deterministic-effect");
        assert_eq!(diagnostics[0].message, message);
        budget.control.cancel_handle().cancel();
        drop(outcome);
    }

    let found = found_with(&fixture.world, &["random", "time"]);
    for owner in 1..=3 {
        for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
            let budget = FaultBudget::new();
            let mut walker = fixture.walker(&budget).unwrap();
            budget.stop_at_admission(owner, stop);
            assert_stopped_call(&budget, stop, || {
                walker.check_deterministic_scope(ExprId(0), &found)
            });
            assert_eq!(walker.diagnostics.logical_capacity(), 0);
            drop(walker);
            budget.assert_stopped();
        }
    }
}

#[test]
fn joined_names_use_the_separator_between_entries_only() {
    let budget = CompilerControl::new(Default::default());
    for (names, separator, expected) in [
        (&[][..], ", ", ""),
        (&["io"][..], ", ", "io"),
        (
            &["fs.read", "io", "net"][..],
            " or ",
            "fs.read or io or net",
        ),
    ] {
        let joined = join_names(&budget, names, separator).unwrap();
        assert_eq!(joined, expected);
        retire_text(&budget, joined).unwrap();
    }
}

#[test]
fn a_silent_walk_emits_nothing_and_a_reporting_walk_emits_one_diagnostic() {
    let budget = CompilerControl::new(Default::default());
    let mut output = TransferredVec::new(&budget).unwrap();
    let span = Span::new(2, 5);
    emit_with(&budget, false, &mut output, "dead-effect", span, || {
        panic!("a silent walk never renders a message")
    })
    .unwrap();
    assert_eq!(output.logical_capacity(), 0);
    assert_eq!(budget.usage().diagnostics, 0);

    emit_with(&budget, true, &mut output, "dead-effect", span, || {
        format_text(&budget, format_args!("`{}` claims io", "main"))
    })
    .unwrap();
    let output = output.finish();
    assert_eq!(output.as_ref().len(), 1);
    assert_eq!(output.as_ref()[0].code, "dead-effect");
    assert_eq!(output.as_ref()[0].severity, Severity::Error);
    assert_eq!(output.as_ref()[0].span, span);
    assert_eq!(output.as_ref()[0].message, "`main` claims io");
    assert_eq!(budget.usage().diagnostics, 1);
}

#[test]
fn the_diagnostic_limit_stops_a_reporting_walk_before_it_renders() {
    let budget = CompilerControl::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut output = TransferredVec::new(&budget).unwrap();
    let result = emit_with(
        &budget,
        true,
        &mut output,
        "missing-effect",
        Span::new(0, 1),
        || panic!("the limit is charged before the message is rendered"),
    );
    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    assert_eq!(output.logical_capacity(), 0);
}

#[test]
fn retiring_text_and_names_is_charged_and_stops_when_cancelled() {
    let budget = CompilerControl::new(Default::default());
    let before = budget.usage().work;
    retire_text(&budget, String::from("io")).unwrap();
    retire_names(&budget, vec!["io", "fs"]).unwrap();
    assert_eq!(budget.usage().work - before, 1 + 3);

    let cancelled = CompilerControl::new(Default::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        retire_names(&cancelled, vec!["io"]).err(),
        Some(CompilerError::Cancelled)
    );
}

#[test]
fn name_retirement_observes_every_final_poll_exit() {
    for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
        let budget = FaultBudget::new();
        budget.stop_at_poll(1, stop);
        assert_stopped_call(&budget, stop, || retire_names(&budget, vec!["io", "fs"]));
    }
}
