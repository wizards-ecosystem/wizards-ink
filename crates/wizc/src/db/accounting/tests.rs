use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::ast::Module;
use crate::compiler_control::CompilerLimits;
use crate::project::AnalysisIdentity;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree};

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

fn control(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    )
}

fn generous_control() -> CompilerControl {
    control(1_000_000, 1_000_000)
}

fn source(file: &str, text: &str) -> SourceKey {
    SourceKey {
        file: Arc::from(file),
        text: Arc::from(text),
    }
}

fn role(purpose: AnalysisPurpose) -> AnalysisRole {
    AnalysisRole {
        root: Arc::from("main.wzi"),
        purpose,
    }
}

struct Graph {
    lex: Arc<CompletedPhase>,
    parse: Arc<CompletedPhase>,
    lower: Arc<CompletedPhase>,
    analyze: Arc<CompletedPhase>,
}

impl Graph {
    fn nodes(&self) -> [&Arc<CompletedPhase>; MAX_PHASE_NODES] {
        [&self.lex, &self.parse, &self.lower, &self.analyze]
    }

    fn exclusive(&self) -> CompilerUsage {
        self.nodes()
            .into_iter()
            .fold(CompilerUsage::default(), |total, node| {
                total.checked_add(node.exclusive).unwrap()
            })
    }
}

fn graph() -> Graph {
    let source = source("main.wzi", "");
    let lexed = Arc::new(Lexed {
        tokens: vec![Token {
            kind: TokenKind::Eof,
            span: Span::new(0, 0),
        }],
        diagnostics: Vec::new(),
    });
    let parsed = Arc::new(Parsed {
        tree: SyntaxTree {
            nodes: vec![Node {
                kind: NodeKind::Module,
                span: Span::new(0, 0),
                children: vec![Child::Token(0)],
            }],
            root: NodeId(0),
        },
        diagnostics: Vec::new(),
        unparsed_holes: Vec::new(),
    });
    let lowered = Arc::new(Lowered {
        module: Module::default(),
        diagnostics: Vec::new(),
    });
    let lex = Arc::new(CompletedPhase {
        key: PhaseKey::Lex(source.clone()),
        value: PhaseValue::Lex(Arc::clone(&lexed)),
        exclusive: usage(2, 16),
        dependencies: PhaseDependencies::Lex,
    });
    let parse = Arc::new(CompletedPhase {
        key: PhaseKey::Parse(source.clone()),
        value: PhaseValue::Parse(Arc::clone(&parsed)),
        exclusive: usage(3, 24),
        dependencies: PhaseDependencies::Parse {
            lex: Arc::clone(&lex),
        },
    });
    let lower = Arc::new(CompletedPhase {
        key: PhaseKey::Lower(source.clone()),
        value: PhaseValue::Lower(Arc::clone(&lowered)),
        exclusive: usage(5, 40),
        dependencies: PhaseDependencies::Lower {
            lex: Arc::clone(&lex),
            parse: Arc::clone(&parse),
        },
    });
    let module = ModuleKey {
        name: Arc::from("main"),
        original_path: Arc::from("main.wzi"),
        source,
        is_prelude: false,
    };
    let analyzed = ModuleData::from_analysis(
        "main".into(),
        "main.wzi".into(),
        String::new(),
        AnalysisIdentity::new(
            Arc::clone(&module.name),
            Arc::clone(&module.original_path),
            Arc::clone(&module.source.text),
            lexed,
            parsed,
            lowered,
        ),
        false,
    );
    let analyze = Arc::new(CompletedPhase {
        key: PhaseKey::Analyze(module),
        value: PhaseValue::Analyze(Arc::new(analyzed)),
        exclusive: usage(7, 56),
        dependencies: PhaseDependencies::Analyze {
            lower: Arc::clone(&lower),
        },
    });
    Graph {
        lex,
        parse,
        lower,
        analyze,
    }
}

#[test]
fn fixed_phase_topologies_accept_only_their_named_children() {
    let graph = graph();
    for node in graph.nodes() {
        validate_node(&generous_control(), node).unwrap();
    }

    let other_lex = Arc::new(CompletedPhase {
        key: PhaseKey::Lex(source("other.wzi", "")),
        value: graph.lex.value.clone(),
        exclusive: graph.lex.exclusive,
        dependencies: PhaseDependencies::Lex,
    });
    let invalid = [
        CompletedPhase {
            key: graph.parse.key.clone(),
            value: graph.parse.value.clone(),
            exclusive: graph.parse.exclusive,
            dependencies: PhaseDependencies::Lex,
        },
        CompletedPhase {
            key: graph.parse.key.clone(),
            value: graph.parse.value.clone(),
            exclusive: graph.parse.exclusive,
            dependencies: PhaseDependencies::Parse {
                lex: Arc::clone(&graph.parse),
            },
        },
        CompletedPhase {
            key: graph.parse.key.clone(),
            value: graph.parse.value.clone(),
            exclusive: graph.parse.exclusive,
            dependencies: PhaseDependencies::Parse { lex: other_lex },
        },
        CompletedPhase {
            key: graph.lex.key.clone(),
            value: graph.parse.value.clone(),
            exclusive: graph.lex.exclusive,
            dependencies: PhaseDependencies::Lex,
        },
    ];
    for node in invalid {
        assert_eq!(
            validate_node(&generous_control(), &node),
            Err(CompilerError::Invalidated)
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PhaseSnapshot {
    hash: u64,
    capacity: u64,
    values: Vec<(PhaseKey, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RoleSnapshot {
    hash: u64,
    bucket_capacity: u64,
    role: AnalysisRole,
    phase_capacity: u64,
    phases: Vec<PhaseSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EntrySnapshot {
    charged: CompilerUsage,
    begun: bool,
    completed: Option<(usize, PhaseKey)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LedgerSnapshot {
    role_capacity: u64,
    entries_capacity: u64,
    roles: Vec<RoleSnapshot>,
    entries: Vec<EntrySnapshot>,
}

fn snapshot(ledger: &Ledger) -> LedgerSnapshot {
    let mut roles = Vec::new();
    for (hash, bucket) in &ledger.indexes.buckets {
        for entry in &bucket.values {
            let mut phases = entry
                .phases
                .buckets
                .iter()
                .map(|(hash, bucket)| PhaseSnapshot {
                    hash: *hash,
                    capacity: bucket.capacity,
                    values: bucket
                        .values
                        .iter()
                        .map(|entry| (entry.key.clone(), entry.index))
                        .collect(),
                })
                .collect::<Vec<_>>();
            phases.sort_by_key(|phase| phase.hash);
            roles.push(RoleSnapshot {
                hash: *hash,
                bucket_capacity: bucket.capacity,
                role: entry.role.clone(),
                phase_capacity: entry.phases.capacity,
                phases,
            });
        }
    }
    roles.sort_by(|left, right| {
        left.hash
            .cmp(&right.hash)
            .then_with(|| left.role.root.cmp(&right.role.root))
    });
    LedgerSnapshot {
        role_capacity: ledger.indexes.capacity,
        entries_capacity: ledger.entries_capacity,
        roles,
        entries: ledger
            .entries
            .iter()
            .map(|entry| EntrySnapshot {
                charged: entry.charged,
                begun: entry.begun,
                completed: entry
                    .completed
                    .as_ref()
                    .map(|completed| (Arc::as_ptr(completed) as usize, completed.key.clone())),
            })
            .collect(),
    }
}

#[derive(Clone, Copy)]
enum Fault {
    None,
    CancelAfterCharge(usize),
    CancelBeforePoll(usize),
    PanicAfterCharge(CompilerUsage),
}

struct ProbeBudget {
    control: CompilerControl,
    fault: Fault,
    charge_count: Cell<usize>,
    poll_count: Cell<usize>,
    charges: RefCell<Vec<CompilerUsage>>,
}

impl ProbeBudget {
    fn new(control: CompilerControl, fault: Fault) -> Self {
        Self {
            control,
            fault,
            charge_count: Cell::new(0),
            poll_count: Cell::new(0),
            charges: RefCell::new(Vec::new()),
        }
    }
}

impl Budget for ProbeBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        let count = self.charge_count.get() + 1;
        self.charge_count.set(count);
        self.charges.borrow_mut().push(usage);
        match self.fault {
            Fault::CancelAfterCharge(target) if target == count => {
                assert!(self.control.cancel_handle().cancel());
            }
            Fault::PanicAfterCharge(target) if target == usage => {
                panic!("injected panic after aggregate charge")
            }
            Fault::None
            | Fault::CancelAfterCharge(_)
            | Fault::CancelBeforePoll(_)
            | Fault::PanicAfterCharge(_) => {}
        }
        Ok(())
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let count = self.poll_count.get() + 1;
        self.poll_count.set(count);
        if matches!(self.fault, Fault::CancelBeforePoll(target) if target == count) {
            assert!(self.control.cancel_handle().cancel());
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.stop_error(self.control.budget_error())
    }
}

#[derive(Clone, Copy)]
enum Schedule {
    Cold,
    Warm,
    Mixed,
}

const SCHEDULES: [Schedule; 3] = [Schedule::Cold, Schedule::Warm, Schedule::Mixed];

fn run_schedule(
    ledger: &mut Ledger,
    role: &AnalysisRole,
    graph: &Graph,
    schedule: Schedule,
) -> Result<(), CompilerError> {
    match schedule {
        Schedule::Cold => {
            for node in graph.nodes() {
                let account = ledger.begin(role, &node.key)?;
                ledger.precharge(&account, node.exclusive)?;
                ledger.admit(role, Arc::clone(node))?;
            }
        }
        Schedule::Warm => {
            ledger.admit(role, Arc::clone(&graph.analyze))?;
        }
        Schedule::Mixed => {
            let lower = ledger.begin(role, &graph.lower.key)?;
            ledger.precharge(&lower, usage(2, 16))?;
            let lex = ledger.begin(role, &graph.lex.key)?;
            ledger.precharge(&lex, usage(1, 8))?;
            ledger.admit(role, Arc::clone(&graph.lex))?;
            ledger.admit(role, Arc::clone(&graph.analyze))?;
        }
    }
    Ok(())
}

fn schedule_usage(schedule: Schedule) -> CompilerUsage {
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    run_schedule(
        &mut ledger,
        &role(AnalysisPurpose::Check),
        &graph(),
        schedule,
    )
    .unwrap();
    control.usage()
}

fn begin_with_budget(
    ledger: &mut Ledger,
    budget: &dyn Budget,
    role: &AnalysisRole,
    key: &PhaseKey,
) -> Result<PhaseAccount, CompilerError> {
    let prepared = ledger.prepare_begin(budget, role, key)?;
    Ok(ledger.commit_begin(prepared))
}

#[test]
fn admission_commits_the_complete_graph_child_first_with_nested_indexes() {
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    let role = role(AnalysisPurpose::Check);
    let graph = graph();
    let retained = ledger
        .admit_with(&budget, &role, Arc::clone(&graph.analyze))
        .unwrap();
    assert!(Arc::ptr_eq(&retained, &graph.analyze));
    assert_eq!(ledger.entries.len(), MAX_PHASE_NODES);
    for (entry, expected) in ledger.entries.iter().zip(graph.nodes()) {
        assert!(!entry.begun);
        assert_eq!(entry.charged, expected.exclusive);
        assert!(Arc::ptr_eq(entry.completed.as_ref().unwrap(), expected));
    }
    assert_eq!(ledger.indexes.buckets.len(), 1);
    let role_bucket = ledger.indexes.buckets.values().next().unwrap();
    assert_eq!(role_bucket.values.len(), 1);
    let phases = &role_bucket.values[0].phases;
    assert_eq!(phases.buckets.len(), MAX_PHASE_NODES);
    let mut indexed = phases
        .buckets
        .values()
        .flat_map(|bucket| &bucket.values)
        .map(|entry| (entry.key.kind(), entry.index))
        .collect::<Vec<_>>();
    indexed.sort_by_key(|entry| entry.1);
    assert_eq!(
        indexed,
        vec![
            (PhaseKind::Lex, 0),
            (PhaseKind::Parse, 1),
            (PhaseKind::Lower, 2),
            (PhaseKind::Analyze, 3),
        ]
    );
    let aggregate = graph.exclusive();
    assert_eq!(
        budget
            .charges
            .borrow()
            .iter()
            .filter(|charge| **charge == aggregate)
            .count(),
        1
    );
}

#[test]
fn cold_warm_and_mixed_billing_is_exact_and_repeatable() {
    let usages = SCHEDULES.map(schedule_usage);
    assert_eq!(usages, SCHEDULES.map(schedule_usage));
    assert_eq!(usages[0].storage, usages[1].storage);
    assert_eq!(usages[1].storage, usages[2].storage);
    assert!(usages.iter().all(|usage| usage.work > 17));
    assert!(usages.iter().all(|usage| usage.storage > 136));
}

#[test]
fn phase_and_role_fingerprints_charge_each_variable_byte() {
    let short_control = generous_control();
    let short = ProbeBudget::new(short_control.clone(), Fault::None);
    fingerprint_phase(&short, &PhaseKey::Lex(source("main.wzi", ""))).unwrap();
    let long_control = generous_control();
    let long = ProbeBudget::new(long_control.clone(), Fault::None);
    fingerprint_phase(&long, &PhaseKey::Lex(source("main.wzi", "wizard"))).unwrap();
    assert_eq!(long_control.usage().work - short_control.usage().work, 6);

    let short_control = generous_control();
    let short = ProbeBudget::new(short_control.clone(), Fault::None);
    fingerprint_role(
        &short,
        &role(AnalysisPurpose::Speculation {
            selection: Arc::from("one"),
        }),
    )
    .unwrap();
    let long_control = generous_control();
    let long = ProbeBudget::new(long_control.clone(), Fault::None);
    fingerprint_role(
        &long,
        &role(AnalysisPurpose::Speculation {
            selection: Arc::from("one-two"),
        }),
    )
    .unwrap();
    assert_eq!(long_control.usage().work - short_control.usage().work, 4);
}

#[test]
fn admission_refuses_exact_one_under_without_partial_state() {
    let expected = schedule_usage(Schedule::Warm);
    for (work, storage) in [
        (expected.work, expected.storage),
        (expected.work - 1, expected.storage),
        (expected.work, expected.storage - 1),
    ] {
        let control = control(work, storage);
        let mut ledger = Ledger::new(control.clone());
        let before = snapshot(&ledger);
        let result = ledger.admit(&role(AnalysisPurpose::Check), Arc::clone(&graph().analyze));
        if (work, storage) == (expected.work, expected.storage) {
            result.unwrap();
            assert_ne!(snapshot(&ledger), before);
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(snapshot(&ledger), before);
            assert_eq!(control.stop_reason(), Some(error.clone()));
            assert_eq!(
                ledger
                    .lookup(
                        &role(AnalysisPurpose::Check),
                        &PhaseKey::Lex(source("main.wzi", "")),
                    )
                    .err()
                    .unwrap(),
                error
            );
        }
    }
}

fn begin_usage() -> CompilerUsage {
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    ledger
        .begin(
            &role(AnalysisPurpose::Check),
            &PhaseKey::Lex(source("main.wzi", "")),
        )
        .unwrap();
    control.usage()
}

#[test]
fn begin_insertion_refuses_exact_one_under_without_partial_state() {
    let expected = begin_usage();
    for (work, storage) in [
        (expected.work, expected.storage),
        (expected.work - 1, expected.storage),
        (expected.work, expected.storage - 1),
    ] {
        let control = control(work, storage);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        let result = ledger.begin(
            &role(AnalysisPurpose::Check),
            &PhaseKey::Lex(source("main.wzi", "")),
        );
        if (work, storage) == (expected.work, expected.storage) {
            result.unwrap();
            assert_ne!(snapshot(&ledger), before);
        } else {
            assert!(matches!(
                result.err().unwrap(),
                CompilerError::BudgetExceeded { .. }
            ));
            assert_eq!(snapshot(&ledger), before);
        }
    }
}

#[test]
fn invalid_topology_child_key_and_repeated_identity_leave_a_valid_prefix_whole() {
    for invalid in 0..4 {
        let control = generous_control();
        let mut ledger = Ledger::new(control);
        let role = role(AnalysisPurpose::Check);
        let graph = graph();
        ledger.admit(&role, Arc::clone(&graph.lex)).unwrap();
        let before = snapshot(&ledger);

        let parse = match invalid {
            0 => Arc::new(CompletedPhase {
                key: graph.parse.key.clone(),
                value: graph.parse.value.clone(),
                exclusive: graph.parse.exclusive,
                dependencies: PhaseDependencies::Lex,
            }),
            1 => Arc::new(CompletedPhase {
                key: graph.parse.key.clone(),
                value: graph.parse.value.clone(),
                exclusive: graph.parse.exclusive,
                dependencies: PhaseDependencies::Parse {
                    lex: Arc::new(CompletedPhase {
                        key: graph.lex.key.clone(),
                        value: graph.lex.value.clone(),
                        exclusive: usage(3, 16),
                        dependencies: PhaseDependencies::Lex,
                    }),
                },
            }),
            2 => Arc::new(CompletedPhase {
                key: graph.parse.key.clone(),
                value: graph.parse.value.clone(),
                exclusive: graph.parse.exclusive,
                dependencies: PhaseDependencies::Parse {
                    lex: Arc::clone(&graph.parse),
                },
            }),
            3 => Arc::new(CompletedPhase {
                key: graph.parse.key.clone(),
                value: graph.parse.value.clone(),
                exclusive: graph.parse.exclusive,
                dependencies: PhaseDependencies::Parse {
                    lex: Arc::new(CompletedPhase {
                        key: PhaseKey::Lex(source("other.wzi", "")),
                        value: graph.lex.value.clone(),
                        exclusive: graph.lex.exclusive,
                        dependencies: PhaseDependencies::Lex,
                    }),
                },
            }),
            _ => unreachable!(),
        };
        let lower = Arc::new(CompletedPhase {
            key: graph.lower.key.clone(),
            value: graph.lower.value.clone(),
            exclusive: graph.lower.exclusive,
            dependencies: PhaseDependencies::Lower {
                lex: Arc::clone(&graph.lex),
                parse,
            },
        });
        assert_eq!(
            ledger.admit(&role, lower).err().unwrap(),
            CompilerError::Invalidated
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

fn admission_boundaries() -> (usize, usize) {
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    ledger
        .admit_with(
            &budget,
            &role(AnalysisPurpose::Check),
            Arc::clone(&graph().analyze),
        )
        .unwrap();
    (budget.charge_count.get(), budget.poll_count.get())
}

#[test]
fn cancellation_at_each_admission_prepare_boundary_leaves_no_partial_state() {
    let (charges, polls) = admission_boundaries();
    for fault in (1..=charges)
        .map(Fault::CancelAfterCharge)
        .chain((1..=polls).map(Fault::CancelBeforePoll))
    {
        let control = generous_control();
        let budget = ProbeBudget::new(control.clone(), fault);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        assert_eq!(
            ledger
                .admit_with(
                    &budget,
                    &role(AnalysisPurpose::Check),
                    Arc::clone(&graph().analyze),
                )
                .err()
                .unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

fn begin_boundaries() -> (usize, usize) {
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    begin_with_budget(
        &mut ledger,
        &budget,
        &role(AnalysisPurpose::Check),
        &PhaseKey::Lex(source("main.wzi", "")),
    )
    .unwrap();
    (budget.charge_count.get(), budget.poll_count.get())
}

#[test]
fn cancellation_at_each_begin_prepare_boundary_leaves_no_partial_state() {
    let (charges, polls) = begin_boundaries();
    for fault in (1..=charges)
        .map(Fault::CancelAfterCharge)
        .chain((1..=polls).map(Fault::CancelBeforePoll))
    {
        let control = generous_control();
        let budget = ProbeBudget::new(control.clone(), fault);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        assert_eq!(
            begin_with_budget(
                &mut ledger,
                &budget,
                &role(AnalysisPurpose::Check),
                &PhaseKey::Lex(source("main.wzi", "")),
            )
            .err()
            .unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

#[test]
fn panic_after_the_aggregate_charge_unwinds_the_entire_prepare_plan() {
    let graph = graph();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::PanicAfterCharge(graph.exclusive()));
    let mut ledger = Ledger::new(control);
    let before = snapshot(&ledger);
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = ledger.admit_with(
            &budget,
            &role(AnalysisPurpose::Check),
            Arc::clone(&graph.analyze),
        );
    }));
    assert!(result.is_err());
    assert_eq!(snapshot(&ledger), before);
}

#[test]
fn warm_replay_retains_the_original_graph_and_has_deterministic_overhead() {
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let role = role(AnalysisPurpose::Check);
    let original = graph();
    ledger.admit(&role, Arc::clone(&original.analyze)).unwrap();
    let before = snapshot(&ledger);
    let before_usage = control.usage();
    let equivalent = graph();
    let retained = ledger
        .admit(&role, Arc::clone(&equivalent.analyze))
        .unwrap();
    let first_replay = control.usage().checked_sub(before_usage).unwrap();
    assert!(Arc::ptr_eq(&retained, &original.analyze));
    assert_eq!(snapshot(&ledger), before);

    let before_usage = control.usage();
    let retained = ledger
        .admit(&role, Arc::clone(&equivalent.analyze))
        .unwrap();
    let second_replay = control.usage().checked_sub(before_usage).unwrap();
    assert!(Arc::ptr_eq(&retained, &original.analyze));
    assert_eq!(second_replay, first_replay);
    assert_eq!(snapshot(&ledger), before);
}

#[test]
fn exact_source_and_role_identities_remain_distinct() {
    let control = generous_control();
    let mut ledger = Ledger::new(control);
    let graph = graph();
    let first = role(AnalysisPurpose::Speculation {
        selection: Arc::from("expected-type:main.wzi:0"),
    });
    ledger.admit(&first, Arc::clone(&graph.lex)).unwrap();
    for key in [
        PhaseKey::Lex(source("other.wzi", "")),
        PhaseKey::Lex(source("main.wzi", " ")),
    ] {
        assert!(ledger.lookup(&first, &key).unwrap().is_none());
    }
    for second in [
        role(AnalysisPurpose::Speculation {
            selection: Arc::from("expected-type:main.wzi:1"),
        }),
        AnalysisRole {
            root: Arc::from("other.wzi"),
            purpose: first.purpose.clone(),
        },
    ] {
        assert!(ledger.lookup(&second, &graph.lex.key).unwrap().is_none());
        ledger.admit(&second, Arc::clone(&graph.lex)).unwrap();
    }
    assert_eq!(
        ledger
            .indexes
            .buckets
            .values()
            .map(|bucket| bucket.values.len())
            .sum::<usize>(),
        3
    );

    let module = ModuleKey {
        source: source(&crate::project::file_key("main.wzi"), ""),
        name: Arc::from("main"),
        original_path: Arc::from("main.wzi"),
        is_prelude: false,
    };
    let alias = ModuleKey {
        source: source(&crate::project::file_key("./main.wzi"), ""),
        original_path: Arc::from("./main.wzi"),
        ..module.clone()
    };
    assert_eq!(
        PhaseKey::Lex(module.source.clone()),
        PhaseKey::Lex(alias.source.clone())
    );
    assert_ne!(PhaseKey::Analyze(module.clone()), PhaseKey::Analyze(alias));
}

#[test]
fn phase_accounts_are_bound_to_one_ledger_and_retire_on_completion() {
    let graph = graph();
    let role = role(AnalysisPurpose::Check);
    let first_control = generous_control();
    let mut first = Ledger::new(first_control.clone());
    let account = first.begin(&role, &graph.lex.key).unwrap();
    let second_control = generous_control();
    let mut second = Ledger::new(second_control.clone());
    assert_eq!(
        second.precharge(&account, graph.lex.exclusive),
        Err(CompilerError::Invalidated)
    );
    first.precharge(&account, graph.lex.exclusive).unwrap();
    first.admit(&role, Arc::clone(&graph.lex)).unwrap();
    assert_eq!(
        first.precharge(&account, usage(1, 8)),
        Err(CompilerError::Invalidated)
    );
}

#[test]
fn active_and_completed_phases_cannot_begin_again() {
    for complete in [false, true] {
        let control = generous_control();
        let mut ledger = Ledger::new(control);
        let role = role(AnalysisPurpose::Check);
        let graph = graph();
        let account = ledger.begin(&role, &graph.lex.key).unwrap();
        if complete {
            ledger.precharge(&account, graph.lex.exclusive).unwrap();
            ledger.admit(&role, Arc::clone(&graph.lex)).unwrap();
        }
        assert_eq!(
            ledger.begin(&role, &graph.lex.key).err(),
            Some(CompilerError::Invalidated)
        );
    }
}

#[test]
fn stopped_ledger_returns_its_sticky_reason() {
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let role = role(AnalysisPurpose::Check);
    let graph = graph();
    ledger.admit(&role, Arc::clone(&graph.lex)).unwrap();
    assert!(control.cancel_handle().cancel());
    assert_eq!(
        ledger.lookup(&role, &graph.lex.key).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ledger.begin(&role, &graph.parse.key).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ledger.admit(&role, Arc::clone(&graph.parse)).err(),
        Some(CompilerError::Cancelled)
    );
}
