use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::materialize::Controlled;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};

use super::super::*;
use super::limited;

type Meaning = (
    String,
    Option<EffectId>,
    Vec<EffectId>,
    bool,
    Option<(ModuleId, bool)>,
);

struct CancelAtFinalDeclaration {
    control: CompilerControl,
}

impl Budget for CancelAtFinalDeclaration {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == 43 {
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct StopAtScratchAdmission {
    control: CompilerControl,
    at: usize,
    admissions: Cell<usize>,
    stop: InjectedStop,
}

impl Budget for StopAtScratchAdmission {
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
        self.control.admit_retirement(work)?;
        let admissions = self.admissions.get() + 1;
        self.admissions.set(admissions);
        if admissions != self.at {
            return Ok(());
        }
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("scratch retirement admission {admissions}"),
        }
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct StopWithOwnedScratch {
    control: CompilerControl,
    work: u64,
    storage: u64,
    stop: InjectedStop,
}

impl Budget for StopWithOwnedScratch {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        let current = self.control.usage();
        if current.work != self.work || current.storage != self.storage {
            return Ok(());
        }
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("owned scratch at {current:?}"),
        }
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
        self.control.admit_retirement(work)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn declare(
    effects: &mut Effects,
    budget: &dyn Budget,
    path: &str,
) -> Result<EffectId, CompilerError> {
    effects
        .declare_with(&Controlled(budget), path, None)
        .map(|id| id.expect("standard declarations accept repeated paths"))
}

fn declare_in(
    effects: &mut Effects,
    budget: &dyn Budget,
    path: &str,
    module: ModuleId,
    public: bool,
) -> Result<Result<EffectId, DeclareError>, CompilerError> {
    effects
        .declare_with(&Controlled(budget), path, Some((module, public)))
        .map(|id| id.ok_or(DeclareError::Duplicate))
}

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

fn assert_scratch_admission<T>(
    at: usize,
    work: u64,
    storage: u64,
    stop: InjectedStop,
    run: impl FnOnce(&StopAtScratchAdmission) -> Result<T, CompilerError>,
) {
    let budget = StopAtScratchAdmission {
        control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
        at,
        admissions: Cell::new(0),
        stop,
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&budget)));
    match stop {
        InjectedStop::Error => {
            let Ok(result) = outcome else {
                panic!("scratch admission error must not unwind")
            };
            assert!(matches!(result, Err(CompilerError::Invalidated)));
        }
        InjectedStop::Cancel => {
            let Ok(result) = outcome else {
                panic!("scratch admission cancellation must not unwind")
            };
            assert!(matches!(result, Err(CompilerError::Cancelled)));
        }
        InjectedStop::Panic => assert!(outcome.is_err()),
    }
    assert_eq!(budget.admissions.get(), at);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
}

fn assert_owned_scratch_stop<T>(
    work: u64,
    storage: u64,
    stop: InjectedStop,
    run: impl FnOnce(&StopWithOwnedScratch) -> Result<T, CompilerError>,
) {
    let budget = StopWithOwnedScratch {
        control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
        work,
        storage,
        stop,
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&budget)));
    match stop {
        InjectedStop::Error => {
            let Ok(result) = outcome else {
                panic!("owned scratch error must not unwind")
            };
            assert!(matches!(result, Err(CompilerError::Invalidated)));
        }
        InjectedStop::Cancel => {
            let Ok(result) = outcome else {
                panic!("owned scratch cancellation must not unwind")
            };
            assert!(matches!(result, Err(CompilerError::Cancelled)));
        }
        InjectedStop::Panic => assert!(outcome.is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn dotted_prefix_scanning_preserves_utf8_and_existing_unvalidated_spellings() {
    let mut ordinary = Effects::default();
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    let mut controlled = Effects::new_with(&Controlled(&budget)).unwrap();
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
    for (work, storage, succeeds) in [(4, 64, true), (3, 64, false), (4, 63, false)] {
        let budget = limited(work, storage);
        let result = Effects::new_with(&Controlled(&budget));
        if succeeds {
            assert!(result.unwrap().infos.is_empty());
            assert_eq!(budget.usage().work, 4);
            assert_eq!(budget.usage().storage, 64);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for (work, storage, succeeds) in [(43, 428, true), (42, 428, false), (43, 427, false)] {
        let mut effects = Effects::default();
        let budget = limited(work, storage);
        let result = declare(&mut effects, &budget, "a");
        if succeeds {
            assert_eq!(result.unwrap(), EffectId(0));
            assert_eq!(effects.lookup("a"), Some(EffectId(0)));
            assert_eq!(budget.usage().work, 43);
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
    for (work, storage, succeeds) in [(59, 428, true), (58, 428, false), (59, 427, false)] {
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
            assert_eq!(budget.usage().work, 59);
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
    let mut controlled = Effects::new_with(&Controlled(&budget)).unwrap();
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
    let standard = controlled.lookup_in(&budget, "io").unwrap().unwrap();
    let local = controlled
        .lookup_with(&Controlled(&budget), Some(ModuleId(6)), "io")
        .unwrap()
        .unwrap();
    let foreign = controlled
        .lookup_with(&Controlled(&budget), Some(ModuleId(7)), "io")
        .unwrap()
        .unwrap();
    assert_ne!(standard, local);
    assert_ne!(local, foreign);
    assert_eq!(controlled.owner(standard), None);
    assert_eq!(controlled.owner(local), Some(ModuleId(6)));
    assert!(
        !controlled
            .visible_with(&Controlled(&budget), local, ModuleId(7))
            .unwrap()
    );
    assert!(
        !controlled
            .visible_with(&Controlled(&budget), foreign, ModuleId(6))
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
    for (module, work) in [(None, 8), (Some(ModuleId(6)), 13)] {
        for (work_limit, storage, succeeds) in
            [(work, 68, true), (work - 1, 68, false), (work, 67, false)]
        {
            let budget = limited(work_limit, storage);
            let result = match module {
                Some(module) => effects.lookup_with(&Controlled(&budget), Some(module), "a"),
                None => effects.lookup_in(&budget, "a"),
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
        let result = effects.covers_in(&budget, root, child);
        if work == 3 {
            assert_eq!(result, Ok(true));
            assert_eq!(budget.usage().work, 3);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    for (id, reader, work, expected) in [
        (root, ModuleId(7), 6, true),
        (local, ModuleId(6), 7, true),
        (local, ModuleId(7), 9, false),
    ] {
        for (work_limit, storage, succeeds) in
            [(work, 96, true), (work - 1, 96, false), (work, 95, false)]
        {
            let budget = limited(work_limit, storage);
            let result = effects.visible_with(&Controlled(&budget), id, reader);
            if succeeds {
                assert_eq!(result, Ok(expected));
                assert_eq!(budget.usage().work, work);
                assert_eq!(budget.usage().storage, 96);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
    let branch = effects
        .declare_in("branch.leaf", ModuleId(8), true)
        .unwrap();
    let branch_root = effects.lookup_of(ModuleId(8), "branch").unwrap();
    assert_eq!(effects.parent(branch), Some(branch_root));
    for (work, storage, succeeds) in [(15, 160, true), (14, 160, false), (15, 159, false)] {
        let budget = limited(work, storage);
        let result = effects.visible_with(&Controlled(&budget), branch_root, ModuleId(9));
        if succeeds {
            assert_eq!(result, Ok(true));
            assert_eq!(budget.usage().work, 15);
            assert_eq!(budget.usage().storage, 160);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn scoped_declarations_hash_all_module_bytes_on_lookup_insert_and_growth() {
    for (prior, path, work) in [(0, "a", 54), (4, "e", 86)] {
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

#[test]
fn cancellation_before_reading_or_after_preparation_keeps_the_registry_unmodified() {
    let mut effects = Effects::default();
    let before = limited(43, 428);
    assert!(before.cancel_handle().cancel());
    assert_eq!(
        declare(&mut effects, &before, "a"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(before.usage(), CompilerUsage::default());
    let late = CancelAtFinalDeclaration {
        control: limited(43, 428),
    };
    assert_eq!(
        declare(&mut effects, &late, "a"),
        Err(CompilerError::Cancelled)
    );
    assert!(effects.infos.is_empty());
    assert!(effects.by_path.is_empty());
    assert_eq!(effects.path_hash_work, 0);
    assert_eq!(late.control.usage().work, 43);
    assert_eq!(late.control.usage().storage, 428);
}

#[test]
fn lookup_and_visibility_scratch_stop_at_their_exact_owner_admissions() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let leaf = effects
        .declare_in("branch.leaf", ModuleId(6), true)
        .unwrap();
    let branch = effects.lookup_of(ModuleId(6), "branch").unwrap();
    assert_eq!(effects.parent(leaf), Some(branch));

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        assert_scratch_admission(1, 1, 0, stop, |budget| {
            effects.lookup_with(&Controlled(budget), None, "a")
        });
        assert_scratch_admission(1, 1, 0, stop, |budget| {
            effects.visible_with(&Controlled(budget), root, ModuleId(7))
        });
        assert_scratch_admission(2, 3, 0, stop, |budget| {
            effects.visible_with(&Controlled(budget), root, ModuleId(7))
        });
        assert_scratch_admission(3, 9, 96, stop, |budget| {
            effects.visible_with(&Controlled(budget), branch, ModuleId(7))
        });
    }
}

#[test]
fn admitted_scratch_needs_no_cleanup_charge_after_it_is_populated() {
    let mut effects = Effects::default();
    let root = effects.declare("a");
    let leaf = effects
        .declare_in("branch.leaf", ModuleId(6), true)
        .unwrap();
    let branch = effects.lookup_of(ModuleId(6), "branch").unwrap();
    assert_eq!(effects.parent(leaf), Some(branch));

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        assert_owned_scratch_stop(5, 68, stop, |budget| {
            effects.lookup_with(&Controlled(budget), None, "a")
        });
        assert_owned_scratch_stop(5, 96, stop, |budget| {
            effects.visible_with(&Controlled(budget), root, ModuleId(7))
        });
        assert_owned_scratch_stop(11, 160, stop, |budget| {
            effects.visible_with(&Controlled(budget), branch, ModuleId(7))
        });
    }
}
