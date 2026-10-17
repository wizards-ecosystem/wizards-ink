use std::hash::BuildHasherDefault;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::ast::Module;
use crate::compiler_control::{CompilerLimits, LOGICAL_SLOT_BYTES};
use crate::db::arena::tests::{Fault, ProbeBudget};
use crate::db::intern::tests::Collision;
use crate::db::root::ScopedRoot;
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

fn text(value: &str) -> Arc<str> {
    Arc::from(value)
}

/// One store with one root, paid for by its own control so ledger bills stay pure.
struct Fixture {
    control: CompilerControl,
    store: Arc<ArenaStore>,
    root: ScopedRoot,
}

impl Fixture {
    fn new() -> Self {
        let control = generous_control();
        let store = Arc::new(ArenaStore::default());
        let root = ScopedRoot::new(Arc::clone(&store), &control).unwrap();
        Self {
            control,
            store,
            root,
        }
    }

    fn source(&self, file: &str, text: &str) -> SourceHandle {
        self.store
            .retain_source(
                &self.control,
                self.root.root(),
                &Arc::from(file),
                &Arc::from(text),
            )
            .unwrap()
    }

    fn module(
        &self,
        name: &str,
        path: &str,
        source: SourceHandle,
        is_standard: bool,
    ) -> ModuleHandle {
        self.store
            .retain_module(
                &self.control,
                self.root.root(),
                &Arc::from(name),
                &Arc::from(path),
                source,
                is_standard,
            )
            .unwrap()
    }

    fn role_named(&self, root: &str, purpose: AnalysisPurpose) -> RoleHandle {
        self.store
            .retain_role(
                &self.control,
                self.root.root(),
                &AnalysisRole {
                    root: Arc::from(root),
                    purpose,
                },
            )
            .unwrap()
    }

    fn role(&self, purpose: AnalysisPurpose) -> RoleHandle {
        self.role_named("main.wzi", purpose)
    }

    fn phase(
        &self,
        key: PhaseKey,
        value: PhaseValue,
        exclusive: CompilerUsage,
        dependencies: PhaseDependencies,
    ) -> Arc<CompletedPhase> {
        CompletedPhase::new(key, value, exclusive, dependencies)
    }

    fn publish(&self, node: &Arc<CompletedPhase>) {
        self.store
            .prepare_cell(&self.control, node.key())
            .unwrap()
            .publish(Arc::clone(node));
    }

    /// A one-module program over `module`, owned by the fixture's root.
    fn program_of(&self, module: ModuleHandle) -> ProgramHandle {
        self.store
            .retain_program(&self.control, self.root.root(), &[module], 0, None)
            .unwrap()
    }

    fn program(&self) -> ProgramHandle {
        let source = self.source("main.wzi", "fn main() {}\n");
        self.program_of(self.module("main", "main.wzi", source, false))
    }

    fn publish_check(&self, program: ProgramHandle, checked: &Arc<CheckedProgram>) {
        self.store
            .prepare_check(&self.control, program)
            .unwrap()
            .publish(Arc::clone(checked));
    }
}

/// One checked program, published into every check cell these tests fill.
fn checked_program() -> Arc<CheckedProgram> {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}\n".into()).unwrap();
    let checked = crate::project::check_modules(std::slice::from_ref(&module), 0).unwrap();
    Arc::new(CheckedProgram {
        modules: vec![module],
        checked: Arc::new(checked),
        inference: None,
    })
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

fn lexed() -> Arc<Lexed> {
    Arc::new(Lexed {
        tokens: vec![Token {
            kind: TokenKind::Eof,
            span: Span::new(0, 0),
        }],
        diagnostics: Vec::new(),
    })
}

fn parsed() -> Arc<Parsed> {
    Arc::new(Parsed {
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
    })
}

fn lowered() -> Arc<Lowered> {
    Arc::new(Lowered {
        module: Module::default(),
        diagnostics: Vec::new(),
    })
}

fn graph_of(fixture: &Fixture, file: &str, source_text: &str) -> Graph {
    let source = fixture.source(file, source_text);
    let lexed = lexed();
    let parsed = parsed();
    let lowered = lowered();
    let lex = fixture.phase(
        PhaseKey::Lex(source),
        PhaseValue::Lex(Arc::clone(&lexed)),
        usage(2, 16),
        PhaseDependencies::Lex,
    );
    let parse = fixture.phase(
        PhaseKey::Parse(source),
        PhaseValue::Parse(Arc::clone(&parsed)),
        usage(3, 24),
        PhaseDependencies::Parse {
            lex: Arc::clone(&lex),
        },
    );
    let lower = fixture.phase(
        PhaseKey::Lower(source),
        PhaseValue::Lower(Arc::clone(&lowered)),
        usage(5, 40),
        PhaseDependencies::Lower {
            lex: Arc::clone(&lex),
            parse: Arc::clone(&parse),
        },
    );
    let module = fixture.module("main", file, source, false);
    let analyzed = ModuleData::from_analysis(
        "main".into(),
        file.into(),
        source_text.into(),
        AnalysisIdentity::new(
            text("main"),
            text(file),
            text(source_text),
            lexed,
            parsed,
            lowered,
        ),
        None,
    );
    let analyze = fixture.phase(
        PhaseKey::Analyze { module, source },
        PhaseValue::Analyze(Arc::new(analyzed)),
        usage(7, 56),
        PhaseDependencies::Analyze {
            lower: Arc::clone(&lower),
        },
    );
    Graph {
        lex,
        parse,
        lower,
        analyze,
    }
}

fn graph(fixture: &Fixture) -> Graph {
    graph_of(fixture, "main.wzi", "")
}

fn rekeyed(fixture: &Fixture, node: &CompletedPhase, key: PhaseKey) -> Arc<CompletedPhase> {
    let dependencies = match &node.dependencies {
        PhaseDependencies::Lex => PhaseDependencies::Lex,
        PhaseDependencies::Parse { lex } => PhaseDependencies::Parse {
            lex: Arc::clone(lex),
        },
        PhaseDependencies::Lower { lex, parse } => PhaseDependencies::Lower {
            lex: Arc::clone(lex),
            parse: Arc::clone(parse),
        },
        PhaseDependencies::Analyze { lower } => PhaseDependencies::Analyze {
            lower: Arc::clone(lower),
        },
    };
    fixture.phase(key, node.value.clone(), node.exclusive, dependencies)
}

fn with_dependencies(
    fixture: &Fixture,
    node: &CompletedPhase,
    dependencies: PhaseDependencies,
) -> Arc<CompletedPhase> {
    fixture.phase(node.key(), node.value.clone(), node.exclusive, dependencies)
}

#[test]
fn fixed_phase_topologies_accept_only_their_named_children() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    for node in graph.nodes() {
        validate_node(&generous_control(), node).unwrap();
    }

    let other_lex = fixture.phase(
        PhaseKey::Lex(fixture.source("other.wzi", "")),
        graph.lex.value.clone(),
        graph.lex.exclusive,
        PhaseDependencies::Lex,
    );
    let invalid = [
        with_dependencies(&fixture, &graph.parse, PhaseDependencies::Lex),
        with_dependencies(
            &fixture,
            &graph.parse,
            PhaseDependencies::Parse {
                lex: Arc::clone(&graph.parse),
            },
        ),
        with_dependencies(
            &fixture,
            &graph.parse,
            PhaseDependencies::Parse { lex: other_lex },
        ),
        fixture.phase(
            graph.lex.key(),
            graph.parse.value.clone(),
            graph.lex.exclusive,
            PhaseDependencies::Lex,
        ),
    ];
    for node in invalid {
        assert_eq!(
            validate_node(&generous_control(), &node),
            Err(CompilerError::Invalidated)
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RoleSnapshot {
    role: RoleHandle,
    capacity: u64,
    phases: Vec<(PhaseKey, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EntrySnapshot {
    charged: CompilerUsage,
    begun: bool,
    completed: Option<(usize, PhaseKey)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LedgerSnapshot {
    roles_capacity: u64,
    entries_capacity: u64,
    roles: Vec<RoleSnapshot>,
    entries: Vec<EntrySnapshot>,
}

fn snapshot(ledger: &Ledger) -> LedgerSnapshot {
    let mut roles = ledger
        .roles
        .iter()
        .map(|(role, entry)| {
            let mut phases: Vec<_> = entry
                .phases
                .iter()
                .map(|(key, index)| (*key, *index))
                .collect();
            phases.sort_by_key(|(_, index)| *index);
            RoleSnapshot {
                role: *role,
                capacity: entry.capacity,
                phases,
            }
        })
        .collect::<Vec<_>>();
    roles.sort_by_key(|role| format!("{:?}", role.role));
    LedgerSnapshot {
        roles_capacity: ledger.roles_capacity,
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
                    .map(|completed| (Arc::as_ptr(completed) as usize, completed.key())),
            })
            .collect(),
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
    role: RoleHandle,
    graph: &Graph,
    schedule: Schedule,
) -> Result<(), CompilerError> {
    match schedule {
        Schedule::Cold => {
            for node in graph.nodes() {
                let account = ledger.begin(role, node.key())?;
                ledger.precharge(&account, node.exclusive)?;
                ledger.admit(role, Arc::clone(node))?;
            }
        }
        Schedule::Warm => {
            ledger.admit(role, Arc::clone(&graph.analyze))?;
        }
        Schedule::Mixed => {
            let lower = ledger.begin(role, graph.lower.key())?;
            ledger.precharge(&lower, usage(2, 16))?;
            let lex = ledger.begin(role, graph.lex.key())?;
            ledger.precharge(&lex, usage(1, 8))?;
            ledger.admit(role, Arc::clone(&graph.lex))?;
            ledger.admit(role, Arc::clone(&graph.analyze))?;
        }
    }
    Ok(())
}

fn schedule_usage(schedule: Schedule) -> CompilerUsage {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    run_schedule(
        &mut ledger,
        fixture.role(AnalysisPurpose::Check),
        &graph(&fixture),
        schedule,
    )
    .unwrap();
    control.usage()
}

fn begin_with_budget(
    ledger: &mut Ledger,
    budget: &dyn Budget,
    role: RoleHandle,
    key: PhaseKey,
) -> Result<PhaseAccount, CompilerError> {
    let prepared = ledger.prepare_begin(budget, role, key)?;
    Ok(ledger.commit_begin(prepared))
}

#[test]
fn admission_commits_the_complete_graph_child_first_with_nested_indexes() {
    let fixture = Fixture::new();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    let role = fixture.role(AnalysisPurpose::Check);
    let graph = graph(&fixture);
    let retained = ledger
        .admit_with(&budget, role, Arc::clone(&graph.analyze))
        .unwrap();
    assert!(Arc::ptr_eq(&retained, &graph.analyze));
    assert_eq!(ledger.entries.len(), MAX_PHASE_NODES);
    for (entry, expected) in ledger.entries.iter().zip(graph.nodes()) {
        assert!(!entry.begun);
        assert_eq!(entry.charged, expected.exclusive);
        assert!(Arc::ptr_eq(entry.completed.as_ref().unwrap(), expected));
    }
    assert_eq!(ledger.roles.len(), 1);
    let phases = &ledger.roles[&role];
    let mut indexed: Vec<_> = phases
        .phases
        .iter()
        .map(|(key, index)| (key.kind(), *index))
        .collect();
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
            .charged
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
fn ledger_bills_are_independent_of_source_length() {
    let mut bills = Vec::new();
    for source_text in ["", &"w".repeat(4_096)] {
        let fixture = Fixture::new();
        let control = generous_control();
        let mut ledger = Ledger::new(control.clone());
        let role = fixture.role(AnalysisPurpose::Speculation {
            selection: text("one"),
        });
        let graph = graph_of(&fixture, "main.wzi", source_text);
        ledger.admit(role, Arc::clone(&graph.analyze)).unwrap();
        ledger.admit(role, Arc::clone(&graph.analyze)).unwrap();
        assert!(ledger.lookup(role, graph.lex.key()).unwrap().is_some());
        ledger
            .begin(fixture.role(AnalysisPurpose::Check), graph.lex.key())
            .unwrap();
        bills.push(control.usage());
    }
    assert_eq!(bills[0], bills[1]);
}

#[test]
fn admission_refuses_exact_one_under_without_partial_state() {
    let expected = schedule_usage(Schedule::Warm);
    for (work, storage) in [
        (expected.work, expected.storage),
        (expected.work - 1, expected.storage),
        (expected.work, expected.storage - 1),
    ] {
        let fixture = Fixture::new();
        let role = fixture.role(AnalysisPurpose::Check);
        let graph = graph(&fixture);
        let control = control(work, storage);
        let mut ledger = Ledger::new(control.clone());
        let before = snapshot(&ledger);
        let result = ledger.admit(role, Arc::clone(&graph.analyze));
        if (work, storage) == (expected.work, expected.storage) {
            result.unwrap();
            assert_ne!(snapshot(&ledger), before);
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(snapshot(&ledger), before);
            assert_eq!(control.stop_reason(), Some(error.clone()));
            assert_eq!(ledger.lookup(role, graph.lex.key()).err().unwrap(), error);
        }
    }
}

fn begin_usage() -> CompilerUsage {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    ledger
        .begin(
            fixture.role(AnalysisPurpose::Check),
            PhaseKey::Lex(fixture.source("main.wzi", "")),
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
        let fixture = Fixture::new();
        let role = fixture.role(AnalysisPurpose::Check);
        let key = PhaseKey::Lex(fixture.source("main.wzi", ""));
        let control = control(work, storage);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        let result = ledger.begin(role, key);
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
        let fixture = Fixture::new();
        let control = generous_control();
        let mut ledger = Ledger::new(control);
        let role = fixture.role(AnalysisPurpose::Check);
        let graph = graph(&fixture);
        ledger.admit(role, Arc::clone(&graph.lex)).unwrap();
        let before = snapshot(&ledger);

        let parse = match invalid {
            0 => with_dependencies(&fixture, &graph.parse, PhaseDependencies::Lex),
            1 => with_dependencies(
                &fixture,
                &graph.parse,
                PhaseDependencies::Parse {
                    lex: fixture.phase(
                        graph.lex.key(),
                        graph.lex.value.clone(),
                        usage(3, 16),
                        PhaseDependencies::Lex,
                    ),
                },
            ),
            2 => with_dependencies(
                &fixture,
                &graph.parse,
                PhaseDependencies::Parse {
                    lex: Arc::clone(&graph.parse),
                },
            ),
            3 => with_dependencies(
                &fixture,
                &graph.parse,
                PhaseDependencies::Parse {
                    lex: rekeyed(
                        &fixture,
                        &graph.lex,
                        PhaseKey::Lex(fixture.source("other.wzi", "")),
                    ),
                },
            ),
            _ => unreachable!(),
        };
        let lower = with_dependencies(
            &fixture,
            &graph.lower,
            PhaseDependencies::Lower {
                lex: Arc::clone(&graph.lex),
                parse,
            },
        );
        assert_eq!(
            ledger.admit(role, lower).err().unwrap(),
            CompilerError::Invalidated
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

fn admission_boundaries() -> (usize, usize) {
    let fixture = Fixture::new();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    ledger
        .admit_with(
            &budget,
            fixture.role(AnalysisPurpose::Check),
            Arc::clone(&graph(&fixture).analyze),
        )
        .unwrap();
    (budget.charges.get(), budget.polls.get())
}

#[test]
fn cancellation_at_each_admission_prepare_boundary_leaves_no_partial_state() {
    let (charges, polls) = admission_boundaries();
    for fault in ProbeBudget::faults(charges, polls) {
        let fixture = Fixture::new();
        let control = generous_control();
        let budget = ProbeBudget::new(control.clone(), fault);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        assert_eq!(
            ledger
                .admit_with(
                    &budget,
                    fixture.role(AnalysisPurpose::Check),
                    Arc::clone(&graph(&fixture).analyze),
                )
                .err()
                .unwrap(),
            CompilerError::Cancelled
        );
        assert_eq!(snapshot(&ledger), before);
    }
}

fn begin_boundaries() -> (usize, usize) {
    let fixture = Fixture::new();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::None);
    let mut ledger = Ledger::new(control);
    begin_with_budget(
        &mut ledger,
        &budget,
        fixture.role(AnalysisPurpose::Check),
        PhaseKey::Lex(fixture.source("main.wzi", "")),
    )
    .unwrap();
    (budget.charges.get(), budget.polls.get())
}

#[test]
fn cancellation_at_each_begin_prepare_boundary_leaves_no_partial_state() {
    let (charges, polls) = begin_boundaries();
    for fault in ProbeBudget::faults(charges, polls) {
        let fixture = Fixture::new();
        let control = generous_control();
        let budget = ProbeBudget::new(control.clone(), fault);
        let mut ledger = Ledger::new(control);
        let before = snapshot(&ledger);
        assert_eq!(
            begin_with_budget(
                &mut ledger,
                &budget,
                fixture.role(AnalysisPurpose::Check),
                PhaseKey::Lex(fixture.source("main.wzi", "")),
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
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let (charges, _) = admission_boundaries();
    let control = generous_control();
    let budget = ProbeBudget::new(control.clone(), Fault::PanicAfterCharge(charges));
    let mut ledger = Ledger::new(control);
    let before = snapshot(&ledger);
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = ledger.admit_with(
            &budget,
            fixture.role(AnalysisPurpose::Check),
            Arc::clone(&graph.analyze),
        );
    }));
    assert!(result.is_err());
    assert_eq!(snapshot(&ledger), before);
}

#[test]
fn warm_replay_retains_the_original_graph_and_has_deterministic_overhead() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let role = fixture.role(AnalysisPurpose::Check);
    let original = graph(&fixture);
    ledger.admit(role, Arc::clone(&original.analyze)).unwrap();
    let before = snapshot(&ledger);
    let before_usage = control.usage();
    let equivalent = graph(&fixture);
    let retained = ledger.admit(role, Arc::clone(&equivalent.analyze)).unwrap();
    let first_replay = control.usage().checked_sub(before_usage).unwrap();
    assert!(Arc::ptr_eq(&retained, &original.analyze));
    assert_eq!(snapshot(&ledger), before);

    let before_usage = control.usage();
    let retained = ledger.admit(role, Arc::clone(&equivalent.analyze)).unwrap();
    let second_replay = control.usage().checked_sub(before_usage).unwrap();
    assert!(Arc::ptr_eq(&retained, &original.analyze));
    assert_eq!(second_replay, first_replay);
    assert_eq!(snapshot(&ledger), before);
}

#[test]
fn exact_source_and_role_identities_remain_distinct() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control);
    let graph = graph(&fixture);
    let first = fixture.role(AnalysisPurpose::Speculation {
        selection: text("expected-type:main.wzi:0"),
    });
    ledger.admit(first, Arc::clone(&graph.lex)).unwrap();
    for key in [
        PhaseKey::Lex(fixture.source("other.wzi", "")),
        PhaseKey::Lex(fixture.source("main.wzi", " ")),
    ] {
        assert_ne!(key, graph.lex.key());
        assert!(ledger.lookup(first, key).unwrap().is_none());
    }
    for second in [
        fixture.role(AnalysisPurpose::Speculation {
            selection: text("expected-type:main.wzi:1"),
        }),
        fixture.role_named(
            "other.wzi",
            AnalysisPurpose::Speculation {
                selection: text("expected-type:main.wzi:0"),
            },
        ),
    ] {
        assert_ne!(second, first);
        assert!(ledger.lookup(second, graph.lex.key()).unwrap().is_none());
        ledger.admit(second, Arc::clone(&graph.lex)).unwrap();
    }
    assert_eq!(ledger.roles.len(), 3);
    assert_eq!(
        fixture.role(AnalysisPurpose::Speculation {
            selection: text("expected-type:main.wzi:0"),
        }),
        first
    );

    let source = fixture.source(&crate::project::file_key("main.wzi"), "");
    let alias = fixture.source(&crate::project::file_key("./main.wzi"), "");
    assert_eq!(PhaseKey::Lex(source), PhaseKey::Lex(alias));
    let module = fixture.module("main", "main.wzi", source, false);
    let renamed = fixture.module("main", "./main.wzi", alias, false);
    assert_ne!(
        PhaseKey::Analyze { module, source },
        PhaseKey::Analyze {
            module: renamed,
            source: alias
        }
    );
}

#[test]
fn phase_accounts_are_bound_to_one_ledger_and_retire_on_completion() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let role = fixture.role(AnalysisPurpose::Check);
    let first_control = generous_control();
    let mut first = Ledger::new(first_control.clone());
    let account = first.begin(role, graph.lex.key()).unwrap();
    let second_control = generous_control();
    let mut second = Ledger::new(second_control.clone());
    assert_eq!(
        second.precharge(&account, graph.lex.exclusive),
        Err(CompilerError::Invalidated)
    );
    first.precharge(&account, graph.lex.exclusive).unwrap();
    first.admit(role, Arc::clone(&graph.lex)).unwrap();
    assert_eq!(
        first.precharge(&account, usage(1, 8)),
        Err(CompilerError::Invalidated)
    );
}

#[test]
fn active_and_completed_phases_cannot_begin_again() {
    for complete in [false, true] {
        let fixture = Fixture::new();
        let control = generous_control();
        let mut ledger = Ledger::new(control);
        let role = fixture.role(AnalysisPurpose::Check);
        let graph = graph(&fixture);
        let account = ledger.begin(role, graph.lex.key()).unwrap();
        if complete {
            ledger.precharge(&account, graph.lex.exclusive).unwrap();
            ledger.admit(role, Arc::clone(&graph.lex)).unwrap();
        }
        assert_eq!(
            ledger.begin(role, graph.lex.key()).err(),
            Some(CompilerError::Invalidated)
        );
    }
}

#[test]
fn stopped_ledger_returns_its_sticky_reason() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let role = fixture.role(AnalysisPurpose::Check);
    let graph = graph(&fixture);
    ledger.admit(role, Arc::clone(&graph.lex)).unwrap();
    assert!(control.cancel_handle().cancel());
    assert_eq!(
        ledger.lookup(role, graph.lex.key()).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ledger.begin(role, graph.parse.key()).err(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(
        ledger.admit(role, Arc::clone(&graph.parse)).err(),
        Some(CompilerError::Cancelled)
    );
}

#[test]
fn published_cells_live_and_die_with_their_records_which_results_never_own() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    for node in graph.nodes() {
        fixture.publish(node);
    }
    let store = Arc::clone(&fixture.store);
    let counts = store.counts();
    assert_eq!(
        (
            counts.sources,
            counts.modules,
            counts.roots,
            counts.cache_cells
        ),
        (1, 1, 1, 4)
    );
    for node in graph.nodes() {
        let published = store
            .published(&generous_control(), node.key())
            .unwrap()
            .expect("a published cell");
        assert!(Arc::ptr_eq(&published, node));
    }
    let Fixture { control, root, .. } = fixture;
    drop(root);
    let counts = store.counts();
    assert_eq!(
        (
            counts.texts,
            counts.sources,
            counts.modules,
            counts.roots,
            counts.cache_cells
        ),
        (0, 0, 0, 0, 0)
    );
    // What is left is the graph itself: each node and the dependents that name it.
    for (node, references) in graph.nodes().into_iter().zip([3, 2, 2, 1]) {
        assert_eq!(Arc::strong_count(node), references);
    }
    drop((graph, control));
}

/// The record's resolution, then the retained reference's retirement.
const PUBLISHED_READ: u64 = 1 + 1;

#[test]
fn reading_a_cell_charges_its_resolution_and_reference_and_refuses_one_under() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let key = graph.lower.key();
    let empty = control(1, 0);
    assert!(fixture.store.published(&empty, key).unwrap().is_none());
    assert_eq!(empty.usage(), usage(1, 0));
    fixture.publish(&graph.lower);
    let exact = control(PUBLISHED_READ, 0);
    let read = fixture.store.published(&exact, key).unwrap().unwrap();
    assert!(Arc::ptr_eq(&read, &graph.lower));
    assert_eq!(exact.usage(), usage(PUBLISHED_READ, 0));
    let short = control(PUBLISHED_READ - 1, 0);
    assert!(matches!(
        fixture.store.published(&short, key),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    drop(read);
    // The graph's own, the analysis's dependency and the cell's.
    assert_eq!(Arc::strong_count(&graph.lower), 3);
}

#[test]
fn a_cell_publishes_once_into_a_live_record_that_names_it() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let PhaseKey::Analyze { module, source } = graph.analyze.key() else {
        panic!("the graph analyzes a module")
    };
    fixture.publish(&graph.lex);
    let other = fixture.source("other.wzi", "x");
    for key in [
        graph.lex.key(),
        PhaseKey::Analyze {
            module,
            source: other,
        },
    ] {
        let refused = generous_control();
        assert_eq!(
            fixture.store.prepare_cell(&refused, key).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(refused.poll(), Err(CompilerError::Invalidated));
    }
    assert_eq!(fixture.store.counts().cache_cells, 1);
    let stale = PhaseKey::Lex(source);
    let Fixture {
        control,
        store,
        root,
    } = fixture;
    drop(root);
    assert_eq!(store.counts().sources, 0);
    assert_eq!(
        store.prepare_cell(&generous_control(), stale).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(
        store.published(&generous_control(), stale).err(),
        Some(CompilerError::Invalidated)
    );
    drop(ScopedRoot::new(Arc::clone(&store), &control).unwrap());
}

#[test]
fn cancellation_or_a_panic_reading_a_cell_leaves_it_published_and_the_store_whole() {
    let probe_fixture = Fixture::new();
    let probe_graph = graph(&probe_fixture);
    probe_fixture.publish(&probe_graph.parse);
    let probe = ProbeBudget::new(generous_control(), Fault::None);
    probe_fixture
        .store
        .published(&probe, probe_graph.parse.key())
        .unwrap()
        .unwrap();
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    let faults =
        ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
    for fault in faults {
        let fixture = Fixture::new();
        let graph = graph(&fixture);
        fixture.publish(&graph.parse);
        let probe = ProbeBudget::new(generous_control(), fault);
        let result = catch_unwind(AssertUnwindSafe(|| {
            fixture.store.published(&probe, graph.parse.key()).map(drop)
        }));
        match fault {
            Fault::PanicAfterCharge(_) => assert!(result.is_err()),
            _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        }
        assert_eq!(Arc::strong_count(&graph.parse), 3);
        let read = fixture
            .store
            .published(&generous_control(), graph.parse.key())
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&read, &graph.parse));
    }
}

type CollidingPrograms = Programs<BuildHasherDefault<Collision>>;

/// Two modules over one source, from the arenas a program's handles index.
fn two_modules() -> (Arenas, ModuleHandle, ModuleHandle) {
    let budget = generous_control();
    let mut arenas = Arenas::default();
    let source = arenas
        .intern_source(&budget, &text("main.wzi"), &text(""))
        .unwrap();
    let mut module = |name: &str| {
        arenas
            .intern_module(&budget, &text(name), &text(name), source, false)
            .unwrap()
    };
    let a = module("a");
    let b = module("b");
    (arenas, a, b)
}

fn find_program<S: BuildHasher>(
    programs: &Programs<S>,
    budget: &dyn Budget,
    modules: &[ModuleHandle],
) -> Option<ProgramHandle> {
    let fingerprint = programs.fingerprint(budget, modules, 0, None).unwrap();
    programs
        .find(budget, fingerprint, modules, 0, None)
        .unwrap()
}

fn insert_program<S: BuildHasher>(
    programs: &mut Programs<S>,
    budget: &dyn Budget,
    modules: &[ModuleHandle],
) -> ProgramHandle {
    let fingerprint = programs.fingerprint(budget, modules, 0, None).unwrap();
    let found = programs
        .find(budget, fingerprint, modules, 0, None)
        .unwrap();
    assert_eq!(found, None);
    let prepared = programs.reserve(budget, fingerprint).unwrap();
    programs.insert(
        prepared,
        ProgramRecord {
            modules: modules.to_vec(),
            entry: 0,
            implicit_prelude: None,
            fingerprint,
            position: 0,
            check: None,
        },
    )
}

/// A one-module program's fingerprint: its length, its module, its entry and fallback.
const PROGRAM_FINGERPRINT: u64 = 1 + 1 + 1;
/// `same_program` over one-module lists that differ: entry, length, the module.
const PROGRAM_MISMATCH: u64 = 1 + 1 + 1;
/// `same_program` over equal one-module lists: entry, length, the module, the fallback.
const PROGRAM_MATCH: u64 = 1 + 1 + 1 + 1;

#[test]
fn colliding_programs_share_a_bucket_and_resolve_by_their_module_handles() {
    let (_arenas, a, b) = two_modules();
    let mut colliding = CollidingPrograms::default();
    let first = insert_program(&mut colliding, &generous_control(), &[a]);
    let budget = generous_control();
    let second = insert_program(&mut colliding, &budget, &[b]);
    assert_ne!(first, second);
    assert_eq!(colliding.buckets.len(), 1);
    // The fingerprint and bucket lookup, the first program's visit, resolution
    // and differing comparison, then the slot's retirement and the existing
    // bucket's lookup; the slot and bucket already have room.
    assert_eq!(
        budget.usage(),
        usage(
            PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MISMATCH) + 1 + (8 + 1),
            0
        )
    );

    let mut plain = Programs::<RandomState>::default();
    insert_program(&mut plain, &generous_control(), &[a]);
    let budget = generous_control();
    insert_program(&mut plain, &budget, &[b]);
    assert_eq!(plain.buckets.len(), 2);
    // No candidate to compare, and a fresh bucket's retirement and first slots.
    assert_eq!(
        budget.usage(),
        usage(
            PROGRAM_FINGERPRINT + (8 + 1) + 1 + (8 + 1) + 1,
            4 * LOGICAL_SLOT_BYTES
        )
    );

    for (modules, found, work) in [
        (
            [a],
            first,
            PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MATCH),
        ),
        (
            [b],
            second,
            PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MISMATCH) + (1 + 1 + PROGRAM_MATCH),
        ),
    ] {
        let budget = generous_control();
        assert_eq!(find_program(&colliding, &budget, &modules), Some(found));
        assert_eq!(budget.usage(), usage(work, 0));
    }

    assert!(colliding.release(first).is_some());
    let budget = generous_control();
    assert_eq!(find_program(&colliding, &budget, &[b]), Some(second));
    assert_eq!(
        budget.usage(),
        usage(PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MATCH), 0)
    );
    assert_eq!(find_program(&colliding, &generous_control(), &[a]), None);
    assert!(colliding.release(second).is_some());
    assert_eq!(colliding.buckets.len(), 0);
}

#[test]
fn a_reused_slot_never_matches_a_key_from_before_its_release() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control);
    let role = fixture.role(AnalysisPurpose::Check);
    let stale = PhaseKey::Lex(fixture.source("main.wzi", ""));
    ledger.begin(role, stale).unwrap();
    let Fixture {
        control: setup,
        store,
        root,
    } = fixture;
    drop(root);
    assert_eq!(store.counts().sources, 0);
    let root = ScopedRoot::new(Arc::clone(&store), &setup).unwrap();
    let reused = PhaseKey::Lex(
        store
            .retain_source(&setup, root.root(), &text("other.wzi"), &text("x"))
            .unwrap(),
    );
    assert_ne!(reused, stale);
    assert!(ledger.lookup(role, reused).unwrap().is_none());
    ledger.begin(role, reused).unwrap();
    assert_eq!(
        ledger.begin(role, stale).err(),
        Some(CompilerError::Invalidated)
    );
}

/// The program record's resolution: the whole bill of reading a check cell.
const CHECK_READ: u64 = 1;

#[test]
fn a_check_cell_reads_for_one_unit_and_publishes_once_into_a_live_program() {
    let fixture = Fixture::new();
    let program = fixture.program();
    let checked = checked_program();
    for published in [false, true] {
        if published {
            // Its revalidation was admitted before the work, so publishing charges nothing.
            let free = control(0, 0);
            fixture
                .store
                .prepare_check(&free, program)
                .unwrap()
                .publish(Arc::clone(&checked));
            assert_eq!(free.usage(), CompilerUsage::default());
            assert_eq!(fixture.store.counts().cache_cells, 1);
        }
        let exact = control(CHECK_READ, 0);
        let read = fixture.store.published_check(&exact, program).unwrap();
        assert_eq!(read.is_some(), published);
        assert!(read.is_none_or(|read| Arc::ptr_eq(&read, &checked)));
        assert_eq!(exact.usage(), usage(CHECK_READ, 0));
        let short = control(CHECK_READ - 1, 0);
        assert!(matches!(
            fixture.store.published_check(&short, program),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let refused = generous_control();
    assert_eq!(
        fixture.store.prepare_check(&refused, program).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(refused.poll(), Err(CompilerError::Invalidated));
    // The test's and the cell's.
    assert_eq!(Arc::strong_count(&checked), 2);
    let Fixture {
        control: setup,
        store,
        root,
    } = fixture;
    drop(root);
    let counts = store.counts();
    assert_eq!((counts.programs, counts.cache_cells), (0, 0));
    assert_eq!(Arc::strong_count(&checked), 1);
    assert_eq!(
        store.published_check(&generous_control(), program).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(
        store.prepare_check(&generous_control(), program).err(),
        Some(CompilerError::Invalidated)
    );
    drop(ScopedRoot::new(Arc::clone(&store), &setup).unwrap());
}

#[test]
fn cancellation_or_a_panic_while_a_check_cell_is_leased_leaves_it_as_it_was() {
    let checked = checked_program();
    let published = |fixture: &Fixture| {
        let program = fixture.program();
        fixture.publish_check(program, &checked);
        program
    };
    let probe_fixture = Fixture::new();
    let program = published(&probe_fixture);
    let probe = ProbeBudget::new(generous_control(), Fault::None);
    probe_fixture
        .store
        .published_check(&probe, program)
        .unwrap()
        .unwrap();
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    drop(probe_fixture);
    let faults =
        ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
    for fault in faults {
        let fixture = Fixture::new();
        let program = published(&fixture);
        let probe = ProbeBudget::new(generous_control(), fault);
        let result = catch_unwind(AssertUnwindSafe(|| {
            fixture.store.published_check(&probe, program).map(drop)
        }));
        match fault {
            Fault::PanicAfterCharge(_) => assert!(result.is_err()),
            _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        }
        // The test's and the cell's: the interrupted read kept none.
        assert_eq!(Arc::strong_count(&checked), 2);
        let read = fixture
            .store
            .published_check(&generous_control(), program)
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&read, &checked));
    }

    let probe_fixture = Fixture::new();
    let program = probe_fixture.program();
    let probe = ProbeBudget::new(generous_control(), Fault::None);
    drop(probe_fixture.store.prepare_check(&probe, program).unwrap());
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    drop(probe_fixture);
    let faults = ProbeBudget::faults(charges, polls)
        .map(Some)
        .chain((1..=charges).map(|charge| Some(Fault::PanicAfterCharge(charge))))
        .chain([None]);
    for fault in faults {
        let fixture = Fixture::new();
        let program = fixture.program();
        let result = catch_unwind(AssertUnwindSafe(|| match fault {
            Some(fault) => {
                let probe = ProbeBudget::new(generous_control(), fault);
                fixture.store.prepare_check(&probe, program).map(drop)
            }
            None => {
                fixture
                    .store
                    .inside_next_lease(|| panic!("a panic inside the lease"));
                fixture
                    .store
                    .prepare_check(&generous_control(), program)
                    .map(drop)
            }
        }));
        match fault {
            Some(Fault::CancelAfterCharge(_) | Fault::CancelBeforePoll(_)) => {
                assert_eq!(result.unwrap(), Err(CompilerError::Cancelled));
            }
            _ => assert!(result.is_err()),
        }
        assert!(fixture.store.mutex_is_available());
        assert_eq!(fixture.store.counts().cache_cells, 0);
        assert!(
            fixture
                .store
                .published_check(&generous_control(), program)
                .unwrap()
                .is_none()
        );
        fixture.publish_check(program, &checked);
        assert_eq!(fixture.store.counts().cache_cells, 1);
    }
}

/// A release frees one record per lease and drops what the record held only
/// once that lease is back: every lease returns while the results of the
/// record it freed are alive, and none is alive when the release is over.
#[test]
fn a_release_returns_the_lease_before_dropping_what_a_freed_record_held() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    for node in graph.nodes() {
        fixture.publish(node);
    }
    let PhaseKey::Analyze { module, .. } = graph.analyze.key() else {
        panic!("the graph analyzes a module")
    };
    let program = fixture.program_of(module);
    let checked = checked_program();
    fixture.publish_check(program, &checked);
    assert_eq!(fixture.store.counts().cache_cells, 5);
    let check = Arc::downgrade(&checked);
    let analysis = Arc::downgrade(&graph.analyze);
    let source_cells = [&graph.lex, &graph.parse, &graph.lower].map(Arc::downgrade);
    drop((graph, checked));

    let returns = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&returns);
    let watched = (check.clone(), analysis.clone(), source_cells.clone());
    let _observing = observe_returns(move |counts| {
        let (check, analysis, source_cells) = &watched;
        observed.lock().unwrap().push((
            counts,
            check.strong_count() > 0,
            analysis.strong_count() > 0,
            source_cells.iter().all(|cell| cell.strong_count() > 0),
        ));
    });
    let Fixture { store, root, .. } = fixture;
    drop(root);

    let returns = returns.lock().unwrap();
    let freeing = |freed: fn(&ArenaCounts) -> bool| {
        *returns
            .iter()
            .find(|(counts, ..)| freed(counts))
            .expect("a lease freed the record")
    };
    assert!(freeing(|counts| counts.programs == 0).1);
    assert!(freeing(|counts| counts.modules == 0).2);
    assert!(freeing(|counts| counts.sources == 0).3);
    assert_eq!(check.strong_count() + analysis.strong_count(), 0);
    assert!(source_cells.iter().all(|cell| cell.strong_count() == 0));
    let counts = store.counts();
    assert_eq!(
        (
            counts.programs,
            counts.modules,
            counts.sources,
            counts.cache_cells
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn canonical_phase_usage_reads_the_live_entry_and_refuses_invalid_accounts() {
    for invalid in 0..4 {
        let fixture = Fixture::new();
        let graph = graph(&fixture);
        let control = generous_control();
        let mut ledger = Ledger::new(control.clone());
        let mut account = ledger
            .begin(fixture.role(AnalysisPurpose::Check), graph.lex.key())
            .unwrap();
        assert_eq!(
            ledger.charged_with(&control, &account).unwrap(),
            CompilerUsage::default()
        );
        ledger.precharge(&account, usage(2, 16)).unwrap();
        ledger.precharge(&account, usage(3, 24)).unwrap();
        assert_eq!(
            ledger.charged_with(&control, &account).unwrap(),
            usage(5, 40)
        );
        let before = control.usage();
        let charged = ledger.entries[0].charged;
        match invalid {
            0 => account.brand = Arc::new(()),
            1 => account.index = usize::MAX,
            2 => ledger.entries[0].begun = false,
            3 => {
                ledger.entries[0].completed = Some(graph.lex);
            }
            _ => unreachable!(),
        }
        assert_eq!(
            ledger.charged_with(&control, &account),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(
            ledger.charged_with(&control, &account),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(ledger.entries[0].charged, charged);
        assert_eq!(control.usage(), before);
    }
}

#[test]
fn canonical_phase_snapshot_preserves_usage_on_error_cancellation_and_panic() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let control = generous_control();
    let mut ledger = Ledger::new(control.clone());
    let account = ledger
        .begin(fixture.role(AnalysisPurpose::Check), graph.lex.key())
        .unwrap();
    ledger.precharge(&account, usage(5, 40)).unwrap();
    let cancelled = ProbeBudget::new(generous_control(), Fault::CancelBeforePoll(1));
    assert_eq!(
        ledger.charged_with(&cancelled, &account),
        Err(CompilerError::Cancelled)
    );
    let refused = self::control(0, 0);
    let error = refused.work(1).unwrap_err();
    assert_eq!(ledger.charged_with(&refused, &account), Err(error));
    let panicking = ProbeBudget::new(generous_control(), Fault::None)
        .watching(|| panic!("injected snapshot poll panic"));
    assert!(
        catch_unwind(AssertUnwindSafe(
            || ledger.charged_with(&panicking, &account)
        ))
        .is_err()
    );
    assert_eq!(
        ledger.charged_with(&control, &account).unwrap(),
        usage(5, 40)
    );
}

#[test]
fn scalar_phase_admissions_match_full_usage_and_abnormal_commit_boundaries() {
    for amount in [0, 7] {
        for storage in [false, true] {
            for invalid in 0..5 {
                for fault in [
                    Fault::None,
                    Fault::CancelBeforePoll(1),
                    Fault::PanicAfterCharge(1),
                ] {
                    let fixture = Fixture::new();
                    let graph = graph(&fixture);
                    let role = fixture.role(AnalysisPurpose::Check);
                    let mut scalar = Ledger::new(generous_control());
                    let mut full = Ledger::new(generous_control());
                    let mut scalar_account = scalar.begin(role, graph.lex.key()).unwrap();
                    let mut full_account = full.begin(role, graph.lex.key()).unwrap();
                    for (ledger, account) in [
                        (&mut scalar, &mut scalar_account),
                        (&mut full, &mut full_account),
                    ] {
                        match invalid {
                            0 => {}
                            1 => account.brand = Arc::new(()),
                            2 => account.index = usize::MAX,
                            3 => ledger.entries[0].begun = false,
                            4 => ledger.entries[0].completed = Some(Arc::clone(&graph.lex)),
                            _ => unreachable!(),
                        }
                    }
                    let scalar_budget = ProbeBudget::new(generous_control(), fault);
                    let full_budget = ProbeBudget::new(generous_control(), fault);
                    let left = catch_unwind(AssertUnwindSafe(|| {
                        if storage {
                            scalar.precharge_storage_with(&scalar_budget, &scalar_account, amount)
                        } else {
                            scalar.precharge_work_with(&scalar_budget, &scalar_account, amount)
                        }
                    }));
                    let right = catch_unwind(AssertUnwindSafe(|| {
                        full.precharge_with(
                            &full_budget,
                            &full_account,
                            if storage {
                                usage(0, amount)
                            } else {
                                usage(amount, 0)
                            },
                        )
                    }));
                    match (left, right) {
                        (Ok(left), Ok(right)) => assert_eq!(left, right),
                        (Err(_), Err(_)) => {}
                        _ => panic!("scalar and full admissions disagree"),
                    }
                    assert_eq!(scalar.entries[0].charged, full.entries[0].charged);
                    assert_eq!(scalar_budget.control.usage(), full_budget.control.usage());
                    assert_eq!(
                        *scalar_budget.charged.borrow(),
                        *full_budget.charged.borrow()
                    );
                    assert_eq!(scalar_budget.polls.get(), full_budget.polls.get());
                }
            }
        }
    }
}

#[test]
fn scalar_phase_admissions_preserve_exact_limits_and_overflow() {
    for storage in [false, true] {
        for limit in [6, 7] {
            let fixture = Fixture::new();
            let graph = graph(&fixture);
            let role = fixture.role(AnalysisPurpose::Check);
            let mut scalar = Ledger::new(generous_control());
            let mut full = Ledger::new(generous_control());
            let scalar_account = scalar.begin(role, graph.lex.key()).unwrap();
            let full_account = full.begin(role, graph.lex.key()).unwrap();
            let scalar_budget = if storage {
                control(100, limit)
            } else {
                control(limit, 100)
            };
            let full_budget = if storage {
                control(100, limit)
            } else {
                control(limit, 100)
            };
            let left = if storage {
                scalar.precharge_storage_with(&scalar_budget, &scalar_account, 7)
            } else {
                scalar.precharge_work_with(&scalar_budget, &scalar_account, 7)
            };
            let right = full.precharge_with(
                &full_budget,
                &full_account,
                if storage { usage(0, 7) } else { usage(7, 0) },
            );
            assert_eq!(left, right);
            assert_eq!(left.is_ok(), limit == 7);
            assert_eq!(scalar.entries[0].charged, full.entries[0].charged);
            assert_eq!(scalar_budget.usage(), full_budget.usage());
        }
        let fixture = Fixture::new();
        let graph = graph(&fixture);
        let role = fixture.role(AnalysisPurpose::Check);
        let mut scalar = Ledger::new(generous_control());
        let mut full = Ledger::new(generous_control());
        let scalar_account = scalar.begin(role, graph.lex.key()).unwrap();
        let full_account = full.begin(role, graph.lex.key()).unwrap();
        let prior = if storage {
            usage(0, u64::MAX)
        } else {
            usage(u64::MAX, 0)
        };
        scalar.entries[0].charged = prior;
        full.entries[0].charged = prior;
        let scalar_budget = generous_control();
        let full_budget = generous_control();
        let left = if storage {
            scalar.precharge_storage_with(&scalar_budget, &scalar_account, 1)
        } else {
            scalar.precharge_work_with(&scalar_budget, &scalar_account, 1)
        };
        let right = full.precharge_with(
            &full_budget,
            &full_account,
            if storage { usage(0, 1) } else { usage(1, 0) },
        );
        assert_eq!(left, right);
        assert!(left.is_err());
        assert_eq!(scalar.entries[0].charged, prior);
        assert_eq!(full.entries[0].charged, prior);
        assert_eq!(scalar_budget.usage(), full_budget.usage());
    }
}
