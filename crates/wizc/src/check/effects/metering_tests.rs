use super::*;
use crate::check::types::materialize::Controlled;
use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};

fn declare(
    effects: &mut Effects,
    budget: &dyn Budget,
    path: &str,
) -> Result<EffectId, CompilerError> {
    effects
        .declare_for(&Controlled(budget), path, None)
        .map(|id| id.expect("standard declarations accept repeated paths"))
}

fn declare_in(
    effects: &mut Effects,
    budget: &dyn Budget,
    path: &str,
    module: ModuleId,
    is_pub: bool,
) -> Result<Result<EffectId, DeclareError>, CompilerError> {
    effects
        .declare_for(&Controlled(budget), path, Some((module, is_pub)))
        .map(|id| id.ok_or(DeclareError::Duplicate))
}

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

type Meaning = (
    String,
    Option<EffectId>,
    Vec<EffectId>,
    bool,
    Option<(ModuleId, bool)>,
);

fn meanings(effects: &Effects) -> Vec<Meaning> {
    effects
        .infos
        .iter()
        .map(|info| {
            (
                info.path.clone(),
                info.parent,
                info.children.clone(),
                info.declared,
                info.owner,
            )
        })
        .collect()
}

#[test]
fn dotted_prefix_scanning_preserves_utf8_and_existing_unvalidated_spellings() {
    let mut ordinary = Effects::default();
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let mut controlled = Effects::new_for(&Controlled(&budget)).unwrap();
    for path in ["", "a.", "a..b", "\u{e9}.\u{3bb}"] {
        assert_eq!(
            declare(&mut controlled, &budget, path).unwrap(),
            ordinary.declare(path)
        );
    }
    assert_eq!(meanings(&controlled), meanings(&ordinary));
    let paths: Vec<_> = controlled.all().map(|id| controlled.path(id)).collect();
    assert_eq!(paths, ["", "a", "a.", "a..b", "\u{e9}", "\u{e9}.\u{3bb}"]);
    let child = controlled.lookup("\u{e9}.\u{3bb}").unwrap();
    assert_eq!(controlled.parent(child), controlled.lookup("\u{e9}"));
}

#[test]
fn construction_and_first_declaration_have_exact_refusal_boundaries() {
    for (work, storage, succeeds) in [(1, 64, true), (0, 64, false), (1, 63, false)] {
        let budget = limited(work, storage);
        let result = Effects::new_for(&Controlled(&budget));
        if succeeds {
            assert!(result.unwrap().infos.is_empty());
            assert_eq!(budget.usage().work, 1);
            assert_eq!(budget.usage().storage, 64);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for (work, storage, succeeds) in [(27, 428, true), (26, 428, false), (27, 427, false)] {
        let mut effects = Effects::default();
        let budget = limited(work, storage);
        let result = declare(&mut effects, &budget, "a");
        if succeeds {
            assert_eq!(result.unwrap(), EffectId(0));
            assert_eq!(effects.lookup("a"), Some(EffectId(0)));
            assert_eq!(budget.usage().work, 27);
            assert_eq!(budget.usage().storage, 428);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert!(effects.infos.is_empty());
            assert!(effects.by_path.is_empty());
            let fresh = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
            assert_eq!(declare(&mut effects, &fresh, "a").unwrap(), EffectId(0));
        }
    }
}

#[test]
fn ordinary_capacity_metadata_survives_controlled_map_growth() {
    for (work, storage, succeeds) in [(43, 428, true), (42, 428, false), (43, 427, false)] {
        let mut effects = Effects::default();
        for path in ["a", "b", "c", "d"] {
            effects.declare(path);
        }
        assert_eq!(effects.infos_capacity, 4);
        assert_eq!(effects.paths_capacity, 4);
        assert_eq!(effects.path_hash_work, 8);
        let before = meanings(&effects);
        let budget = limited(work, storage);
        let result = declare(&mut effects, &budget, "e");
        if succeeds {
            assert_eq!(result.unwrap(), EffectId(4));
            assert_eq!(budget.usage().work, 43);
            assert_eq!(budget.usage().storage, 428);
            assert_eq!(effects.infos_capacity, 8);
            assert_eq!(effects.paths_capacity, 8);
            assert_eq!(effects.path_hash_work, 10);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert_eq!(meanings(&effects), before);
            assert_eq!(effects.lookup("e"), None);
            assert_eq!(effects.path_hash_work, 8);
        }
    }
}

#[test]
fn controlled_namespaces_keep_parent_identity_visibility_and_duplicate_rules() {
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let mut controlled = Effects::new_for(&Controlled(&budget)).unwrap();
    let mut ordinary = Effects::default();
    for path in ["io", "io.extra", "fs.read", "fs.write"] {
        assert_eq!(
            declare(&mut controlled, &budget, path).unwrap(),
            ordinary.declare(path)
        );
    }
    for (path, module, public) in [
        ("io.extra", ModuleId(6), true),
        ("io", ModuleId(6), false),
        ("io", ModuleId(6), true),
        ("io.extra", ModuleId(7), false),
        ("io.hidden", ModuleId(7), true),
    ] {
        assert_eq!(
            declare_in(&mut controlled, &budget, path, module, public).unwrap(),
            ordinary.declare_in(path, module, public)
        );
    }
    assert_eq!(meanings(&controlled), meanings(&ordinary));
    let standard = controlled
        .lookup_with_budget(&budget, "io")
        .unwrap()
        .unwrap();
    let local = controlled
        .lookup_for(&Controlled(&budget), Some(ModuleId(6)), "io")
        .unwrap()
        .unwrap();
    let foreign = controlled
        .lookup_for(&Controlled(&budget), Some(ModuleId(7)), "io")
        .unwrap()
        .unwrap();
    assert_ne!(standard, local);
    assert_ne!(local, foreign);
    assert_eq!(controlled.owner(standard), None);
    assert_eq!(controlled.owner(local), Some(ModuleId(6)));
    assert!(
        !controlled
            .visible_for(&Controlled(&budget), local, ModuleId(7))
            .unwrap()
    );
    assert!(
        !controlled
            .visible_for(&Controlled(&budget), foreign, ModuleId(6))
            .unwrap()
    );
    let read = controlled.lookup("fs.read").unwrap();
    let write = controlled.lookup("fs.write").unwrap();
    assert_eq!(controlled.render(&EffectSet::of([read, write])), "fs");
    assert_eq!(
        controlled.render(&EffectSet::of([controlled.lookup("io.extra").unwrap()])),
        "io.extra"
    );
    assert!(!format!("{controlled:?}").contains("capacity"));
    assert!(!format!("{controlled:?}").contains("hash_work"));
}

#[test]
fn child_capacity_is_retained_when_new_siblings_are_declared() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    for path in ["a.b", "a.c", "a.d", "a.e"] {
        effects.declare(path);
    }
    assert_eq!(effects.infos[root.0 as usize].children_capacity, 4);
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let leaf = declare(&mut effects, &budget, "a.f").unwrap();
    assert_eq!(
        effects.children(root),
        [EffectId(1), EffectId(2), EffectId(3), EffectId(4), leaf]
    );
    assert_eq!(effects.parent(leaf), Some(root));
    assert_eq!(effects.infos[root.0 as usize].children_capacity, 8);
}

#[test]
fn lookup_and_ancestry_queries_have_small_exact_bills() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let child = effects.declare("a.b");
    let local = effects.declare_in("a", ModuleId(6), false).unwrap();
    for (module, work) in [(None, 7), (Some(ModuleId(6)), 12)] {
        for (work_limit, storage, succeeds) in
            [(work, 68, true), (work - 1, 68, false), (work, 67, false)]
        {
            let budget = limited(work_limit, storage);
            let result = match module {
                Some(module) => effects.lookup_for(&Controlled(&budget), Some(module), "a"),
                None => effects.lookup_with_budget(&budget, "a"),
            };
            if succeeds {
                assert_eq!(
                    result.unwrap(),
                    Some(if module.is_some() { local } else { root })
                );
                assert_eq!(budget.usage().work, work);
                assert_eq!(budget.usage().storage, 68);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
    for work in [2, 3] {
        let budget = limited(work, 0);
        let result = effects.covers_with_budget(&budget, root, child);
        if work == 3 {
            assert_eq!(result, Ok(true));
            assert_eq!(budget.usage().work, 3);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for (id, reader, work, expected) in [
        (root, ModuleId(7), 4, true),
        (local, ModuleId(6), 5, true),
        (local, ModuleId(7), 7, false),
    ] {
        let budget = limited(work, 96);
        assert_eq!(
            effects
                .visible_for(&Controlled(&budget), id, reader)
                .unwrap(),
            expected
        );
        assert_eq!(budget.usage().work, work);
        assert_eq!(budget.usage().storage, 96);
    }
}

#[test]
fn scoped_declarations_hash_all_module_bytes_on_lookup_insert_and_growth() {
    for (prior, path, work) in [(0, "a", 38), (4, "e", 70)] {
        for (work_limit, storage, succeeds) in [
            (work, 428, true),
            (work - 1, 428, false),
            (work, 427, false),
        ] {
            let mut effects = Effects::default();
            for path in ["a", "b", "c", "d"].into_iter().take(prior) {
                effects.declare_in(path, ModuleId(6), false).unwrap();
            }
            assert_eq!(effects.path_hash_work, 6 * prior);
            let before = meanings(&effects);
            let budget = limited(work_limit, storage);
            let result = declare_in(&mut effects, &budget, path, ModuleId(6), true);
            if succeeds {
                assert_eq!(result.unwrap(), Ok(EffectId(prior as u32)));
                assert_eq!(effects.path_hash_work, 6 * (prior + 1));
                assert_eq!(budget.usage().work, work);
                assert_eq!(budget.usage().storage, 428);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                assert_eq!(meanings(&effects), before);
                assert_eq!(effects.path_hash_work, 6 * prior);
            }
        }
    }
}

struct CancelAtFinalDeclaration {
    control: CompilerControl,
}

impl Budget for CancelAtFinalDeclaration {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == 27 {
            self.control.cancel_handle().cancel();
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
fn cancellation_before_reading_or_after_preparation_keeps_the_registry_unmodified() {
    let mut effects = Effects::default();
    let before = limited(27, 428);
    assert!(before.cancel_handle().cancel());
    assert_eq!(
        declare(&mut effects, &before, "a"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(before.usage(), CompilerUsage::default());
    let late = CancelAtFinalDeclaration {
        control: limited(27, 428),
    };
    assert_eq!(
        declare(&mut effects, &late, "a"),
        Err(CompilerError::Cancelled)
    );
    assert!(effects.infos.is_empty());
    assert!(effects.by_path.is_empty());
    assert_eq!(effects.path_hash_work, 0);
    assert_eq!(late.control.usage().work, 27);
    assert_eq!(late.control.usage().storage, 428);
}
