use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use crate::check::escape::*;
use crate::check::transaction::retire::{FixedRetirement, Retirement};
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::span::Span;

struct StopAtElementAdmission {
    control: CompilerControl,
    admissions: Cell<usize>,
    stop: InjectedStop,
}

impl Budget for StopAtElementAdmission {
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
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        if admission == 2 {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    assert!(self.control.cancel_handle().cancel());
                }
                InjectedStop::Panic => panic!("escape result element admission"),
            }
        }
        self.control.charge(CompilerUsage {
            work,
            ..CompilerUsage::default()
        })
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct PendingProbe {
    dropped: Rc<Cell<usize>>,
}

impl Drop for PendingProbe {
    fn drop(&mut self) {
        self.dropped.set(self.dropped.get() + 1);
    }
}

impl FixedRetirement for PendingProbe {
    const RETIREMENT_WORK: u64 = 2;
}

impl Retirement for PendingProbe {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(Self::RETIREMENT_WORK)
    }
}

#[derive(Clone, Copy)]
enum PendingStopTarget {
    Admission(usize),
    Poll(usize),
}

struct PendingStopBudget {
    control: CompilerControl,
    target: Option<PendingStopTarget>,
    stop: InjectedStop,
    admissions: Cell<usize>,
    polls: Cell<usize>,
}

impl PendingStopBudget {
    fn success() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: None,
            stop: InjectedStop::Error,
            admissions: Cell::new(0),
            polls: Cell::new(0),
        }
    }

    fn stopping(target: PendingStopTarget, stop: InjectedStop) -> Self {
        Self {
            target: Some(target),
            stop,
            ..Self::success()
        }
    }

    fn inject(&self) -> Result<(), CompilerError> {
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected escape pending stop"),
        }
    }
}

impl Budget for PendingStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if matches!(self.target, Some(PendingStopTarget::Poll(target)) if target == poll) {
            return self.inject();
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
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        if matches!(
            self.target,
            Some(PendingStopTarget::Admission(target)) if target == admission
        ) {
            if matches!(self.stop, InjectedStop::Cancel) {
                self.control.admit_retirement(work)?;
            }
            return self.inject();
        }
        self.control.admit_retirement(work)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn expr(module: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(module.exprs.len() as u32);
    module.exprs.push(ast::Expr {
        kind,
        span: Span::new(0, 0),
    });
    id
}

fn walk(budget: &dyn Budget, module: &ast::Module, body: ExprId) -> Result<bool, CompilerError> {
    let mut walk = Walk {
        budget,
        ast: module,
        name: "x",
        escapes: false,
    };
    walk.expr(body)?;
    Ok(walk.escapes)
}

fn pending_probe_run(
    budget: &PendingStopBudget,
    created: &Cell<usize>,
    dropped: &Rc<Cell<usize>>,
    creation_admissions: &RefCell<Vec<usize>>,
) -> Result<(), CompilerError> {
    let mut pending = Pending::new(budget)?;
    for _ in 0..2 {
        pending.push(|| {
            creation_admissions
                .borrow_mut()
                .push(budget.admissions.get());
            created.set(created.get() + 1);
            PendingProbe {
                dropped: Rc::clone(dropped),
            }
        })?;
    }
    drop(pending.pop()?);
    pending.finish()
}

fn assert_pending_stop(stop: InjectedStop, result: std::thread::Result<Result<(), CompilerError>>) {
    match (stop, result) {
        (InjectedStop::Error, Ok(result)) => {
            assert_eq!(result, Err(CompilerError::Invalidated));
        }
        (InjectedStop::Cancel, Ok(result)) => {
            assert_eq!(result, Err(CompilerError::Cancelled));
        }
        (InjectedStop::Panic, Err(_)) => {}
        _ => panic!("unexpected escape pending outcome"),
    }
}

#[test]
fn scalar_walk_exact_refusal_and_cancel_do_not_hide_a_typed_stop() {
    let mut module = ast::Module::default();
    let body = expr(
        &mut module,
        ExprKind::Int(crate::numeric::Exact::from_i64(0)),
    );
    let exact = control(12, 96);
    assert!(!walk(&exact, &module, body).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 12,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    for (work, storage) in [(11, 96), (12, 95)] {
        let stopped = control(work, storage);
        let error = walk(&stopped, &module, body).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(stopped.try_publish(), Err(error));
    }
    let stopped = control(12, 96);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(walk(&stopped, &module, body), Err(CompilerError::Cancelled));
    assert_eq!(stopped.usage(), CompilerUsage::default());
}

#[test]
fn direct_call_and_nested_boundaries_keep_their_distinct_results() {
    let mut module = ast::Module::default();
    let callee = expr(&mut module, ExprKind::Name("x".into()));
    let direct = expr(
        &mut module,
        ExprKind::Call {
            callee,
            type_args: Vec::new(),
            args: Vec::new(),
        },
    );
    let closure = expr(
        &mut module,
        ExprKind::Closure {
            params: Vec::new(),
            return_type: None,
            body: direct,
        },
    );
    let spawn = expr(&mut module, ExprKind::Spawn(direct));
    for (body, expected, work, storage) in [
        (direct, false, 17, 96),
        (closure, true, 25, 160),
        (spawn, true, 24, 160),
        (callee, true, 15, 96),
    ] {
        let exact = control(work, storage);
        assert_eq!(walk(&exact, &module, body).unwrap(), expected);
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        for stopped in [control(work - 1, storage), control(work, storage - 1)] {
            assert!(matches!(
                walk(&stopped, &module, body),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }
}

#[test]
fn early_shadowing_retires_pending_patterns_and_growth_retains_capacity() {
    let mut module = ast::Module::default();
    module.pats.push(ast::Pat {
        kind: PatKind::Path {
            segments: vec![ast::Name {
                text: "x".into(),
                span: Span::new(0, 0),
            }],
            args: None,
        },
        span: Span::new(0, 0),
    });
    module.pats.push(ast::Pat {
        kind: PatKind::Tuple(vec![PatId(0), PatId(0)]),
        span: Span::new(0, 0),
    });
    let exact = control(27, 224);
    let walker = Walk {
        budget: &exact,
        ast: &module,
        name: "x",
        escapes: false,
    };
    assert!(walker.pat_binds(PatId(1)).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 27,
            storage: 224,
            ..CompilerUsage::default()
        }
    );
    let child = expr(
        &mut module,
        ExprKind::Int(crate::numeric::Exact::from_i64(0)),
    );
    let list = expr(&mut module, ExprKind::List(vec![child; 5]));
    let exact = control(57, 448);
    assert!(!walk(&exact, &module, list).unwrap());
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 57,
            storage: 448,
            ..CompilerUsage::default()
        }
    );
    let stopped = control(56, 448);
    assert!(matches!(
        walk(&stopped, &module, list),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn empty_and_nonplain_parameters_do_not_visit_an_unused_body() {
    let mut module = ast::Module::default();
    module.pats.push(ast::Pat {
        kind: PatKind::Tuple(Vec::new()),
        span: Span::new(0, 0),
    });
    let mut def = ast::FnDef {
        site: ast::ItemId::Item(0),
        docs: String::new(),
        name: ast::Name {
            text: "f".into(),
            span: Span::new(0, 0),
        },
        generics: Vec::new(),
        params: Vec::new(),
        return_type: None,
        uses: None,
        signature_end: 0,
        body: ExprId(0),
        public: false,
        span: Span::new(0, 0),
        conformance: None,
    };
    let empty = control(4, 0);
    let found = nonescaping_params_in(&empty, &module, &def).unwrap();
    assert!(found.as_ref().is_empty());
    found.retire_in(&empty).unwrap();
    assert_eq!(
        empty.usage(),
        CompilerUsage {
            work: 4,
            ..CompilerUsage::default()
        }
    );
    def.params.push(ast::Param {
        pat: PatId(0),
        inout: false,
        read: false,
        ty: ast::TypeId(0),
        default: None,
    });
    let exact = control(10, 96);
    let found = nonescaping_params_in(&exact, &module, &def).unwrap();
    assert_eq!(found.as_ref().as_slice(), [false]);
    found.retire_in(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 10,
            storage: 96,
            ..CompilerUsage::default()
        }
    );
    let stopped = control(9, 96);
    let result =
        nonescaping_params_in(&stopped, &module, &def).and_then(|found| found.retire_in(&stopped));
    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
}

#[test]
fn nonescaping_result_elements_are_admitted_before_their_analysis() {
    let mut module = ast::Module::default();
    module.pats.push(ast::Pat {
        kind: PatKind::Tuple(Vec::new()),
        span: Span::new(0, 0),
    });
    let def = ast::FnDef {
        site: ast::ItemId::Item(0),
        docs: String::new(),
        name: ast::Name {
            text: "f".into(),
            span: Span::new(0, 0),
        },
        generics: Vec::new(),
        params: vec![ast::Param {
            pat: PatId(0),
            inout: false,
            read: false,
            ty: ast::TypeId(0),
            default: None,
        }],
        return_type: None,
        uses: None,
        signature_end: 0,
        body: ExprId(0),
        public: false,
        span: Span::new(0, 0),
        conformance: None,
    };
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtElementAdmission {
            control: CompilerControl::new(CompilerProfile::default()),
            admissions: Cell::new(0),
            stop,
        };
        let run = || nonescaping_params_in(&budget, &module, &def);
        match stop {
            InjectedStop::Error => {
                assert!(matches!(run(), Err(CompilerError::Invalidated)));
            }
            InjectedStop::Cancel => {
                assert!(matches!(run(), Err(CompilerError::Cancelled)));
            }
            InjectedStop::Panic => {
                assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
            }
        }
        assert_eq!(budget.admissions.get(), 2);
    }
}

#[test]
fn pending_admits_every_owner_before_error_cancel_or_panic() {
    let success = PendingStopBudget::success();
    let created = Cell::new(0);
    let dropped = Rc::new(Cell::new(0));
    let creation_admissions = RefCell::new(Vec::new());
    pending_probe_run(&success, &created, &dropped, &creation_admissions).unwrap();
    assert_eq!(success.admissions.get(), 4);
    assert_eq!(success.polls.get(), 12);
    assert_eq!(&*creation_admissions.borrow(), &[2, 3]);
    assert_eq!(created.get(), 2);
    assert_eq!(dropped.get(), 2);

    for target in sampled_stops(success.admissions.get()) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PendingStopBudget::stopping(PendingStopTarget::Admission(target), stop);
            let created = Cell::new(0);
            let dropped = Rc::new(Cell::new(0));
            let creation_admissions = RefCell::new(Vec::new());
            let result = catch_unwind(AssertUnwindSafe(|| {
                pending_probe_run(&budget, &created, &dropped, &creation_admissions)
            }));
            assert_pending_stop(stop, result);
            assert!(
                creation_admissions
                    .borrow()
                    .iter()
                    .all(|admission| *admission >= 2)
            );
            assert_eq!(created.get(), dropped.get());
        }
    }
}

#[test]
fn pending_owns_every_post_creation_poll_stop() {
    let success = PendingStopBudget::success();
    let created = Cell::new(0);
    let dropped = Rc::new(Cell::new(0));
    let creation_admissions = RefCell::new(Vec::new());
    pending_probe_run(&success, &created, &dropped, &creation_admissions).unwrap();
    let polls = success.polls.get();
    assert_eq!(polls, 12);

    for target in sampled_stops(polls) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PendingStopBudget::stopping(PendingStopTarget::Poll(target), stop);
            let created = Cell::new(0);
            let dropped = Rc::new(Cell::new(0));
            let creation_admissions = RefCell::new(Vec::new());
            let result = catch_unwind(AssertUnwindSafe(|| {
                pending_probe_run(&budget, &created, &dropped, &creation_admissions)
            }));
            assert_pending_stop(stop, result);
            assert_eq!(created.get(), dropped.get());
        }
    }
}

#[test]
fn wide_pending_escape_frames_remain_iterative() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut module = ast::Module::default();
    let child = expr(
        &mut module,
        ExprKind::Int(crate::numeric::Exact::from_i64(0)),
    );
    let body = expr(&mut module, ExprKind::List(vec![child; 4_096]));
    assert!(!walk(&budget, &module, body).unwrap());
}
