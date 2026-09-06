use super::*;
use crate::ast::Module;
use crate::compiler_control::CompilerLimits;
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

fn graph() -> [Arc<CompletedPhase>; 3] {
    let source = source("main.wzi", "");
    let a = Arc::new(CompletedPhase {
        key: PhaseKey::Lex(source.clone()),
        value: PhaseValue::Lex(Arc::new(Lexed {
            tokens: vec![Token {
                kind: TokenKind::Eof,
                span: Span::new(0, 0),
            }],
            diagnostics: Vec::new(),
        })),
        exclusive: usage(2, 16),
        dependencies: Vec::new(),
    });
    let b = Arc::new(CompletedPhase {
        key: PhaseKey::Parse(source.clone()),
        value: PhaseValue::Parse(Arc::new(Parsed {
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
        })),
        exclusive: usage(3, 24),
        dependencies: vec![a.clone()],
    });
    let c = Arc::new(CompletedPhase {
        key: PhaseKey::Lower(source),
        value: PhaseValue::Lower(Arc::new(Lowered {
            module: Module::default(),
            diagnostics: Vec::new(),
        })),
        exclusive: usage(5, 40),
        dependencies: vec![a.clone(), b.clone()],
    });
    [a, b, c]
}

#[derive(Clone, Copy)]
enum Schedule {
    Cold,
    Warm,
    Mixed,
}

const SCHEDULES: [Schedule; 3] = [Schedule::Cold, Schedule::Warm, Schedule::Mixed];

fn admit(
    ledger: &mut Ledger,
    role: &AnalysisRole,
    nodes: &[Arc<CompletedPhase>; 3],
    schedule: Schedule,
) -> Result<(), CompilerError> {
    let [a, b, c] = nodes;
    match schedule {
        Schedule::Cold => {
            let a_frame = ledger.begin(role, &a.key)?;
            assert_eq!(ledger.precharge(&a_frame, usage(1, 8))?, usage(1, 8));
            assert_eq!(ledger.precharge(&a_frame, usage(1, 8))?, a.exclusive);
            ledger.admit(role, a.clone())?;
            let b_frame = ledger.begin(role, &b.key)?;
            ledger.precharge(&b_frame, b.exclusive)?;
            ledger.admit(role, b.clone())?;
            let c_frame = ledger.begin(role, &c.key)?;
            ledger.precharge(&c_frame, c.exclusive)?;
        }
        Schedule::Warm => {}
        Schedule::Mixed => {
            let c_frame = ledger.begin(role, &c.key)?;
            ledger.precharge(&c_frame, usage(2, 16))?;
            let a_frame = ledger.begin(role, &a.key)?;
            ledger.precharge(&a_frame, usage(1, 8))?;
            ledger.admit(role, a.clone())?;
            let b_frame = ledger.begin(role, &b.key)?;
            ledger.precharge(&b_frame, usage(1, 8))?;
        }
    }
    ledger.admit(role, c.clone())?;
    Ok(())
}

#[test]
fn cb05_cold_warm_and_mixed_prefixes_have_one_exclusive_bill() {
    for schedule in SCHEDULES {
        let control = control(10, 80);
        let mut ledger = Ledger::new(control.clone());
        let role = role(AnalysisPurpose::Check);
        let nodes = graph();
        admit(&mut ledger, &role, &nodes, schedule).unwrap();
        assert_eq!(control.usage(), usage(10, 80));
        ledger.admit(&role, nodes[2].clone()).unwrap();
        assert_eq!(control.usage(), usage(10, 80));

        let equivalent_key = PhaseKey::Lex(source("main.wzi", ""));
        let retained = ledger.lookup(&role, &equivalent_key).unwrap().unwrap();
        assert!(Arc::ptr_eq(&retained, &nodes[0]));
        let (PhaseValue::Lex(retained), PhaseValue::Lex(original)) =
            (&retained.value, &nodes[0].value)
        else {
            panic!("the retained child is lexical output")
        };
        assert!(Arc::ptr_eq(retained, original));
    }
}

#[test]
fn cb05_two_analysis_roles_each_owe_the_complete_dag() {
    let control = control(20, 160);
    let mut ledger = Ledger::new(control.clone());
    let nodes = graph();
    let check = role(AnalysisPurpose::Check);
    let discovery = role(AnalysisPurpose::ImportDiscovery);
    admit(&mut ledger, &check, &nodes, Schedule::Mixed).unwrap();
    assert!(ledger.lookup(&discovery, &nodes[0].key).unwrap().is_none());
    admit(&mut ledger, &discovery, &nodes, Schedule::Warm).unwrap();
    assert_eq!(control.usage(), usage(20, 160));
}

#[test]
fn cb05_refusal_payloads_do_not_depend_on_cache_or_prefix_state() {
    for (work, storage) in [(9, 80), (10, 79)] {
        let mut errors = Vec::new();
        for schedule in SCHEDULES {
            let control = control(work, storage);
            let mut ledger = Ledger::new(control.clone());
            let nodes = graph();
            let role = role(AnalysisPurpose::Check);
            let error = admit(&mut ledger, &role, &nodes, schedule).unwrap_err();
            assert_eq!(control.stop_reason(), Some(error.clone()));
            let root_index = ledger.indexes[&(role, nodes[2].key.clone())];
            assert!(ledger.entries[root_index].completed.is_none());
            errors.push(error);
        }
        assert!(errors.windows(2).all(|pair| pair[0] == pair[1]));
        assert!(matches!(errors[0], CompilerError::BudgetExceeded { .. }));
    }
}

#[test]
fn exact_source_and_selection_identities_remain_distinct() {
    let control = control(20, 160);
    let mut ledger = Ledger::new(control.clone());
    let [a, _, _] = graph();
    let first = role(AnalysisPurpose::Speculation {
        selection: Arc::from("expected-type:main.wzi:0"),
    });
    ledger.admit(&first, a.clone()).unwrap();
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
        assert!(ledger.lookup(&second, &a.key).unwrap().is_none());
        ledger.admit(&second, a.clone()).unwrap();
    }
    assert_eq!(control.usage(), usage(6, 48));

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
    assert_eq!(
        PhaseKey::Parse(module.source.clone()),
        PhaseKey::Parse(alias.source.clone())
    );
    assert_ne!(
        PhaseKey::Analyze(module.clone()),
        PhaseKey::Analyze(alias.clone())
    );
    let renamed = ModuleKey {
        name: Arc::from("other"),
        ..module.clone()
    };
    let prelude = ModuleKey {
        is_prelude: true,
        ..module.clone()
    };
    assert_ne!(
        PhaseKey::Analyze(module.clone()),
        PhaseKey::Analyze(renamed.clone())
    );
    assert_ne!(
        PhaseKey::Analyze(module.clone()),
        PhaseKey::Analyze(prelude)
    );
}

#[test]
fn phase_accounts_are_bound_to_one_ledger_and_retire_on_completion() {
    let [a, _, _] = graph();
    let role = role(AnalysisPurpose::Check);
    let first_control = control(10, 80);
    let mut first = Ledger::new(first_control.clone());
    let account = first.begin(&role, &a.key).unwrap();
    let second_control = control(10, 80);
    let mut second = Ledger::new(second_control.clone());
    assert_eq!(
        second.precharge(&account, a.exclusive),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(second_control.usage(), CompilerUsage::default());
    first.precharge(&account, a.exclusive).unwrap();
    first.admit(&role, a.clone()).unwrap();
    assert_eq!(first_control.usage(), a.exclusive);
    assert_eq!(
        first.precharge(&account, usage(1, 8)),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(first_control.usage(), a.exclusive);
}

#[test]
fn an_active_or_completed_phase_cannot_be_executed_again() {
    for complete in [false, true] {
        let control = control(10, 80);
        let mut ledger = Ledger::new(control.clone());
        let role = role(AnalysisPurpose::Check);
        let [a, _, _] = graph();
        let account = ledger.begin(&role, &a.key).unwrap();
        if complete {
            ledger.precharge(&account, a.exclusive).unwrap();
            ledger.admit(&role, a.clone()).unwrap();
        }
        let before = control.usage();
        assert_eq!(
            ledger.begin(&role, &a.key).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(control.usage(), before);
    }
}

#[test]
fn incomplete_or_inconsistent_summaries_do_not_become_cache_hits() {
    let [a, b, _] = graph();
    let role = role(AnalysisPurpose::Check);
    for (value, prefix) in [
        (b.value.clone(), usage(0, 0)),
        (a.value.clone(), usage(3, 16)),
    ] {
        let control = control(10, 80);
        let mut ledger = Ledger::new(control.clone());
        let account = ledger.begin(&role, &a.key).unwrap();
        ledger.precharge(&account, prefix).unwrap();
        let mismatched = Arc::new(CompletedPhase {
            key: a.key.clone(),
            value,
            exclusive: a.exclusive,
            dependencies: Vec::new(),
        });
        assert_eq!(
            ledger.admit(&role, mismatched).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(control.usage(), prefix);
        assert!(ledger.entries.iter().all(|entry| entry.completed.is_none()));
    }
}

#[test]
fn cancellation_blocks_hits_and_does_not_poison_a_new_operation() {
    let [a, _, _] = graph();
    let role = role(AnalysisPurpose::Check);
    let first_control = control(10, 80);
    let mut first = Ledger::new(first_control.clone());
    first.admit(&role, a.clone()).unwrap();
    assert!(first_control.cancel_handle().cancel());
    assert_eq!(
        first.lookup(&role, &a.key).err(),
        Some(CompilerError::Cancelled)
    );

    let second_control = control(10, 80);
    let mut second = Ledger::new(second_control.clone());
    second.admit(&role, a.clone()).unwrap();
    assert_eq!(second_control.usage(), a.exclusive);
}
