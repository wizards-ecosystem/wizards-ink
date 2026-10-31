mod admission;
mod cells;
mod phases;

use super::*;

use std::hash::BuildHasherDefault;
use std::panic::{AssertUnwindSafe, catch_unwind};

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

pub(super) const SCHEDULES: [Schedule; 3] = [Schedule::Cold, Schedule::Warm, Schedule::Mixed];

/// One store with one root, paid for by its own control so ledger bills stay pure.
pub(super) struct Fixture {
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

pub(super) struct Graph {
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

#[derive(Clone, PartialEq, Eq, Debug)]
struct RoleSnapshot {
    role: RoleHandle,
    capacity: u64,
    phases: Vec<(PhaseKey, usize)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct EntrySnapshot {
    charged: CompilerUsage,
    begun: bool,
    completed: Option<(usize, PhaseKey)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct LedgerSnapshot {
    roles_capacity: u64,
    entries_capacity: u64,
    roles: Vec<RoleSnapshot>,
    entries: Vec<EntrySnapshot>,
}

#[derive(Clone, Copy)]
pub(super) enum Schedule {
    Cold,
    Warm,
    Mixed,
}

pub(super) fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

pub(super) fn control(work: u64, storage: u64) -> CompilerControl {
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

pub(super) fn generous_control() -> CompilerControl {
    control(1_000_000, 1_000_000)
}

pub(super) fn text(value: &str) -> Arc<str> {
    Arc::from(value)
}

/// One checked program, published into every check cell these tests fill.
pub(super) fn checked_program() -> Arc<CheckedProgram> {
    let module =
        crate::project::analyze_source("main", "main.wzi", "fn main() {}\n".into()).unwrap();
    let checked = crate::project::check_modules(std::slice::from_ref(&module), 0).unwrap();
    Arc::new(CheckedProgram {
        modules: vec![module],
        checked: Arc::new(checked),
        inference: None,
    })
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

pub(super) fn graph_of(fixture: &Fixture, file: &str, source_text: &str) -> Graph {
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

pub(super) fn graph(fixture: &Fixture) -> Graph {
    graph_of(fixture, "main.wzi", "")
}

pub(super) fn rekeyed(
    fixture: &Fixture,
    node: &CompletedPhase,
    key: PhaseKey,
) -> Arc<CompletedPhase> {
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

pub(super) fn with_dependencies(
    fixture: &Fixture,
    node: &CompletedPhase,
    dependencies: PhaseDependencies,
) -> Arc<CompletedPhase> {
    fixture.phase(node.key(), node.value.clone(), node.exclusive, dependencies)
}

pub(super) fn snapshot(ledger: &Ledger) -> LedgerSnapshot {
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

pub(super) fn schedule_usage(schedule: Schedule) -> CompilerUsage {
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

pub(super) fn begin_with_budget(
    ledger: &mut Ledger,
    budget: &dyn Budget,
    role: RoleHandle,
    key: PhaseKey,
) -> Result<PhaseAccount, CompilerError> {
    let prepared = ledger.prepare_begin(budget, role, key)?;
    Ok(ledger.commit_begin(prepared))
}
