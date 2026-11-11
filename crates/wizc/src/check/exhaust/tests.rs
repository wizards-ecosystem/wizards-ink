use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

struct StopAtPoll {
    control: CompilerControl,
    polls: Cell<usize>,
    stop_at: Option<usize>,
    stop: InjectedStop,
}

impl StopAtPoll {
    fn counting() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            polls: Cell::new(0),
            stop_at: None,
            stop: InjectedStop::Error,
        }
    }

    fn stopping(stop_at: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            polls: Cell::new(0),
            stop_at: Some(stop_at),
            stop,
        }
    }
}

impl Budget for StopAtPoll {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if self.stop_at == Some(poll) {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                InjectedStop::Panic => panic!("injected exhaustiveness poll panic"),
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn empty_bool_match(
    budget: &dyn Budget,
) -> Result<retire::Transferred<Vec<Diagnostic>>, CompilerError> {
    let world = World::new();
    let ast = ast::Module::default();
    let resolutions = HashMap::new();
    check_match(
        budget,
        &world,
        ModuleId(0),
        &ast,
        &resolutions,
        &MatchInput {
            scrutinee: &Ty::Bool,
            arms: &[],
            span: Span::new(3, 7),
            source: ast::MatchSource::Match,
        },
    )
}

fn run_and_retire(budget: &dyn Budget) -> Result<(), CompilerError> {
    empty_bool_match(budget)?.retire_in(budget)
}

fn push_pattern(ast: &mut ast::Module, kind: ast::PatKind) -> PatId {
    let id = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind,
        span: Span::new(id.0, id.0 + 1),
    });
    id
}

fn run_fixture(
    budget: &dyn Budget,
    ast: &ast::Module,
    arms: &[ast::MatchArm],
    ty: &Ty,
) -> Result<(), CompilerError> {
    let world = World::new();
    let resolutions = HashMap::new();
    check_match(
        budget,
        &world,
        ModuleId(0),
        ast,
        &resolutions,
        &MatchInput {
            scrutinee: ty,
            arms,
            span: Span::new(20, 40),
            source: ast::MatchSource::Match,
        },
    )?
    .retire_in(budget)
}

fn run_range_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut ast = ast::Module::default();
    let range = push_pattern(
        &mut ast,
        ast::PatKind::Range {
            lo: crate::numeric::Exact::from_i64(-5),
            hi: crate::numeric::Exact::from_i64(5),
            inclusive: true,
        },
    );
    let arms = [ast::MatchArm {
        pat: range,
        guard: None,
        body: ast::ExprId(0),
    }];
    run_fixture(budget, &ast, &arms, &Ty::Int)
}

fn run_or_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut ast = ast::Module::default();
    let yes = push_pattern(&mut ast, ast::PatKind::LitBool(true));
    let no = push_pattern(&mut ast, ast::PatKind::LitBool(false));
    let both = push_pattern(&mut ast, ast::PatKind::Or(vec![yes, no]));
    let arms = [ast::MatchArm {
        pat: both,
        guard: None,
        body: ast::ExprId(0),
    }];
    run_fixture(budget, &ast, &arms, &Ty::Bool)
}

fn run_string_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
    let mut ast = ast::Module::default();
    let first = push_pattern(&mut ast, ast::PatKind::LitStr("ink".to_owned()));
    let second = push_pattern(&mut ast, ast::PatKind::LitStr("ink".to_owned()));
    let arms = [first, second].map(|pat| ast::MatchArm {
        pat,
        guard: None,
        body: ast::ExprId(0),
    });
    run_fixture(budget, &ast, &arms, &Ty::Str)
}

fn option_fixture(
    budget: &dyn Budget,
    nested: bool,
) -> Result<retire::Transferred<Vec<Diagnostic>>, CompilerError> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut resolutions = HashMap::new();
    let none = push_pattern(
        &mut ast,
        ast::PatKind::Path {
            segments: Vec::new(),
            args: None,
        },
    );
    resolutions.insert(
        none,
        PatRes::Variant {
            enumeration: world.option,
            variant: 1,
            fields: Vec::new(),
        },
    );
    let option = Ty::Enum(world.option, vec![Ty::Bool]);
    let (pat, ty) = if nested {
        let wild = push_pattern(&mut ast, ast::PatKind::Wildcard(Vec::new()));
        let tuple = push_pattern(&mut ast, ast::PatKind::Tuple(vec![none, wild]));
        (tuple, Ty::Tuple(vec![option, Ty::Bool]))
    } else {
        (none, option)
    };
    let arms = [ast::MatchArm {
        pat,
        guard: None,
        body: ast::ExprId(0),
    }];
    check_match(
        budget,
        &world,
        ModuleId(0),
        &ast,
        &resolutions,
        &MatchInput {
            scrutinee: &ty,
            arms: &arms,
            span: Span::new(20, 40),
            source: ast::MatchSource::Match,
        },
    )
}

fn run_nested_option_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
    option_fixture(budget, true)?.retire_in(budget)
}

#[test]
fn controlled_match_diagnostic_is_transferred_and_normally_retired() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let diagnostics = empty_bool_match(&budget).unwrap();
    let values = diagnostics.as_ref();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].code, "non-exhaustive");
    assert_eq!(values[0].span, Span::new(3, 7));
    assert_eq!(
        values[0].message,
        "this match is missing cases, for example: false"
    );
    let constructed = budget.usage();
    diagnostics.retire_in(&budget).unwrap();
    assert!(budget.usage().work > constructed.work);
}

#[test]
fn exact_match_work_and_storage_are_both_required() {
    let measured = CompilerControl::new(CompilerProfile::default());
    run_and_retire(&measured).unwrap();
    let exact = measured.usage();
    assert!(exact.work > 0);
    assert!(exact.storage > 0);

    let control = |work, storage| {
        CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    };
    let budget = control(exact.work, exact.storage);
    run_and_retire(&budget).unwrap();
    assert_eq!(budget.usage(), exact);

    let one_work_under = control(exact.work - 1, exact.storage);
    assert!(matches!(
        run_and_retire(&one_work_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let one_storage_under = control(exact.work, exact.storage - 1);
    assert!(matches!(
        run_and_retire(&one_storage_under),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn range_or_and_string_paths_have_distinct_exact_bills() {
    for (name, run) in [
        (
            "range",
            run_range_fixture as fn(&dyn Budget) -> Result<(), CompilerError>,
        ),
        ("or", run_or_fixture),
        ("string", run_string_fixture),
    ] {
        let measured = CompilerControl::new(CompilerProfile::default());
        run(&measured).unwrap();
        let exact = measured.usage();

        let control = |work, storage| {
            CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            )
        };
        let exact_control = control(exact.work, exact.storage);
        run(&exact_control).unwrap();
        assert_eq!(exact_control.usage(), exact, "{name} exact bill");

        let one_work_under = control(exact.work - 1, exact.storage);
        assert!(
            matches!(
                run(&one_work_under),
                Err(CompilerError::BudgetExceeded { .. })
            ),
            "{name} accepted one-under work"
        );

        let one_storage_under = control(exact.work, exact.storage - 1);
        assert!(
            matches!(
                run(&one_storage_under),
                Err(CompilerError::BudgetExceeded { .. })
            ),
            "{name} accepted one-under storage"
        );
    }
}

#[test]
fn missing_payload_variants_render_valid_flat_and_nested_witnesses() {
    for (nested, expected) in [
        (false, "this match is missing cases, for example: Some(_)"),
        (
            true,
            "this match is missing cases, for example: (Some(_), false)",
        ),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let diagnostics = option_fixture(&budget, nested).unwrap();
        assert_eq!(diagnostics.as_ref().len(), 1);
        assert_eq!(diagnostics.as_ref()[0].message, expected);
        diagnostics.retire_in(&budget).unwrap();
    }
}

#[test]
fn initial_cancellation_refuses_match_ownership_without_a_partial_bill() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert!(matches!(
        empty_bool_match(&budget),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(budget.usage(), CompilerUsage::default());
}

#[test]
fn every_owner_poll_handles_error_cancellation_and_panic_through_retirement() {
    for (name, run) in [
        (
            "empty-bool",
            run_and_retire as fn(&dyn Budget) -> Result<(), CompilerError>,
        ),
        ("range-atoms", run_range_fixture),
        ("or-expansion", run_or_fixture),
        ("string-equality", run_string_fixture),
        ("stored-types", run_nested_option_fixture),
    ] {
        let counting = StopAtPoll::counting();
        run(&counting).unwrap();
        let polls = counting.polls.get();
        assert!(polls > 20, "{name} did not reach its owner boundaries");

        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            for poll in sampled_stops(polls) {
                let budget = StopAtPoll::stopping(poll, stop);
                let result = catch_unwind(AssertUnwindSafe(|| run(&budget)));
                match (stop, result) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected {name} owner-boundary outcome at poll {poll}"),
                }
            }
        }
    }
}

#[test]
fn legal_nested_patterns_preserve_witnesses() {
    std::thread::spawn(|| {
        let depth = 220;
        let tuple = |leaf: &str, rest: &str| {
            format!(
                "{}{leaf}{}",
                "(".repeat(depth),
                format!(", {rest})").repeat(depth)
            )
        };
        let source = format!(
            "fn choose(value: {}) {{\n    match value {{\n        {} => {{}}\n    }}\n}}\n",
            tuple("Bool", "Int"),
            tuple("true", "_"),
        );
        let session = crate::api::Session::from_modules(
            vec![crate::project::analyze_source("main", "main.wzi", source).unwrap()],
            0,
        )
        .unwrap();
        let diagnostics = session.diagnostics().unwrap();
        let messages: Vec<_> = diagnostics
            .iter()
            .map(|entry| (entry.diagnostic.code, entry.diagnostic.message.as_str()))
            .collect();
        let witness = tuple("false", "-9223372036854775808");
        assert_eq!(
            messages,
            [(
                "non-exhaustive",
                format!("this match is missing cases, for example: {witness}").as_str()
            )],
        );
    })
    .join()
    .expect("legal nested match checking fits the ordinary stack");
}
