use super::*;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::types::{ConstId, EnumId};
use crate::check::world::ValueDef;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::span::Span;

fn control(work: u64, storage: u64, diagnostics: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            diagnostics,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

fn import(path: &[&str], binding: Option<&str>, offset: u32) -> ast::Import {
    let span = Span::new(offset, offset + 1);
    ast::Import {
        path: path
            .iter()
            .map(|text| ast::Name {
                text: (*text).into(),
                span,
            })
            .collect(),
        binding: binding.map(|text| ast::Name {
            text: text.into(),
            span,
        }),
        span,
    }
}

fn module(imports: impl IntoIterator<Item = ast::Import>) -> ast::Module {
    let mut module = ast::Module::default();
    module.items = imports.into_iter().map(ast::Item::Import).collect();
    module
}

fn world() -> (World, ModuleId, HashMap<String, ModuleId>) {
    let mut world = World::new();
    let mut diagnostics = Vec::new();
    let main = world.register_module("m", &ast::Module::default(), &mut diagnostics);
    let target = world.register_module("x", &ast::Module::default(), &mut diagnostics);
    assert!(diagnostics.is_empty());
    (
        world,
        main,
        HashMap::from([("x".into(), target), ("m".into(), main)]),
    )
}

#[test]
fn declared_names_borrow_text_and_pay_for_growth_and_selected_disposal() {
    for (work, storage, success) in [(14, 160, true), (13, 160, false), (14, 159, false)] {
        let budget = control(work, storage, 0);
        let meter = Controlled(&budget);
        let name = String::from("a");
        let result = (|| {
            let mut declared = Declared::new(&meter)?;
            assert!(declared.insert(&meter, &name)?);
            assert!(!declared.insert(&meter, &name)?);
            assert_eq!(
                declared.names.iter().next().unwrap().as_ptr(),
                name.as_ptr()
            );
            declared.prepare_drop(&meter)
        })();
        if success {
            result.unwrap();
            assert_eq!(budget.usage(), usage(14, 160));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let budget = control(52, 448, 0);
    let meter = Controlled(&budget);
    let mut declared = Declared::new(&meter).unwrap();
    for name in ["a", "b", "c", "d", "e"] {
        assert!(declared.insert(&meter, name).unwrap());
    }
    assert_eq!(declared.capacity, 8);
    declared.prepare_drop(&meter).unwrap();
    assert_eq!(budget.usage(), usage(52, 448));
}

#[test]
fn empty_ordinary_and_marked_imports_have_independent_exact_bills() {
    for (marked, work, storage) in [(false, 37, 324), (true, 30, 292)] {
        for (work_limit, storage_limit, success) in [
            (work, storage, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let (mut world, main, users) = world();
            let ast = module([import(&["x"], if marked { None } else { Some("a") }, 0)]);
            let mut diagnostics = Vec::new();
            let bank = TableStorage::default();
            let budget = control(work_limit, storage_limit, 0);
            let result =
                world.resolve_imports_in(&budget, main, &ast, &users, &mut diagnostics, &bank);
            if success {
                result.unwrap();
                assert_eq!(budget.usage(), usage(work, storage));
                if marked {
                    assert!(world.module(main).imports.is_empty());
                    assert_eq!(world.module(main).marked_imports["x"], Some(users["x"]));
                } else {
                    assert_eq!(world.module(main).imports["a"], users["x"]);
                    assert!(world.module(main).marked_imports.is_empty());
                }
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert!(diagnostics.is_empty());
        }
    }
    let (mut world, main, users) = world();
    let budget = control(4, 64, 0);
    world
        .resolve_imports_in(
            &budget,
            main,
            &ast::Module::default(),
            &users,
            &mut Vec::new(),
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.usage(), usage(4, 64));
}

#[test]
fn ordinary_alias_admission_precedes_target_failure_and_namespace_collisions() {
    let (mut controlled, main, users) = world();
    let (mut ordinary, ordinary_main, ordinary_users) = world();
    let ast = module([import(&["z"], Some("a"), 1), import(&["x"], Some("a"), 2)]);
    let budget = CompilerControl::new(Default::default());
    let mut diagnostics = Vec::new();
    controlled
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    let mut expected = Vec::new();
    ordinary.resolve_imports(ordinary_main, &ast, &ordinary_users, &mut expected);
    assert_eq!(diagnostics, expected);
    assert_eq!(
        diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
        ["unknown-module", "duplicate-name"]
    );
    assert_eq!(
        diagnostics[0].message,
        "cannot find module `z` \u{2014} expected `z.wzi` in this project"
    );
    assert_eq!(
        diagnostics[1].message,
        "import binding `a` is already declared in this module"
    );
    assert!(controlled.module(main).imports.is_empty());

    for value_collision in [false, true] {
        let (mut world, main, users) = world();
        world.modules[main.0 as usize]
            .types
            .insert("a".into(), TypeDef::Enum(EnumId(0)));
        if value_collision {
            world.modules[main.0 as usize]
                .values
                .insert("a".into(), ValueDef::Const(ConstId(0)));
        }
        let ast = module([import(&["z"], Some("a"), 1), import(&["x"], Some("a"), 2)]);
        let budget = CompilerControl::new(Default::default());
        let mut diagnostics = Vec::new();
        world
            .resolve_imports_in(
                &budget,
                main,
                &ast,
                &users,
                &mut diagnostics,
                &TableStorage::default(),
            )
            .unwrap();
        assert_eq!(
            diagnostics
                .iter()
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>(),
            [
                "`a` is already defined in this module",
                "import binding `a` is already declared in this module"
            ]
        );
        assert!(world.module(main).imports.is_empty());
    }
}

#[test]
fn marked_replacements_do_not_claim_ordinary_aliases_or_types() {
    let (mut resolved, main, users) = world();
    let ast = module([import(&["x"], None, 1), import(&["x"], None, 2)]);
    let budget = control(55, 420, 0);
    let mut diagnostics = Vec::new();
    resolved
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.usage(), usage(55, 420));
    assert_eq!(resolved.module(main).marked_imports["x"], Some(users["x"]));
    assert!(resolved.module(main).imports.is_empty());
    assert!(diagnostics.is_empty());

    for (work, storage) in [(54, 420), (55, 419)] {
        let (mut limited, limited_main, limited_users) = world();
        let result = limited.resolve_imports_in(
            &control(work, storage, 0),
            limited_main,
            &ast,
            &limited_users,
            &mut Vec::new(),
            &TableStorage::default(),
        );
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    }

    let ast = module([
        import(&["x"], Some("x"), 3),
        import(&["std", "fs", "Error"], None, 4),
    ]);
    let budget = CompilerControl::new(Default::default());
    resolved
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(resolved.module(main).imports["x"], users["x"]);
    assert_eq!(resolved.module(main).marked_imports["x"], Some(users["x"]));
    assert_eq!(resolved.module(main).marked_imports["Error"], None);
    assert!(!resolved.module(main).types.contains_key("Error"));
    assert!(diagnostics.is_empty());

    let ast = module([import(&["wrong", "x"], None, 5)]);
    resolved
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(resolved.module(main).marked_imports["x"], None);
    assert_eq!(resolved.module(main).imports["x"], users["x"]);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "unknown-module");
}

#[test]
fn type_targets_keep_declared_ownership_visibility_and_path_classification() {
    let (mut world, main, mut users) = world();
    let budget = CompilerControl::new(Default::default());
    let bank = TableStorage::default();
    let mut diagnostics = Vec::new();
    let ast = module([import(&["std", "fs", "Error"], Some("E"), 0)]);
    world
        .resolve_imports_in(&budget, main, &ast, &users, &mut diagnostics, &bank)
        .unwrap();
    assert_eq!(world.module(main).types["E"], TypeDef::Enum(world.fs_error));
    assert!(diagnostics.is_empty());
    let second = world.register_module("y", &ast::Module::default(), &mut diagnostics);
    users.insert("y".into(), second);
    let ast = module([import(&["m", "E"], Some("E"), 1)]);
    world
        .resolve_imports_in(&budget, second, &ast, &users, &mut diagnostics, &bank)
        .unwrap();
    assert_eq!(
        diagnostics.last().unwrap().message,
        "`m` has no type or interface `E`"
    );
    assert!(world.module(second).types.is_empty());
    world.enums[world.fs_error.0 as usize].is_pub = false;
    let ast = module([import(&["std", "fs", "Error"], Some("Private"), 2)]);
    world
        .resolve_imports_in(&budget, second, &ast, &users, &mut diagnostics, &bank)
        .unwrap();
    assert_eq!(
        diagnostics.last().unwrap().message,
        "`Error` is not `pub` in `fs`"
    );
    for path in [&["Error"][..], &["std", "std"], &["x", "other"]] {
        let mut diagnostics = Vec::new();
        let found = world
            .import_target_with(
                &Controlled(&budget),
                &import(path, Some("a"), 3),
                &users,
                &mut diagnostics,
                &TableStorage::default(),
            )
            .unwrap();
        assert!(found.is_none());
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "unknown-module");
    }
}

#[derive(Clone, Copy)]
enum AdmissionStop {
    Error,
    Cancel,
    Panic,
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(Default::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn assert_stopped_without_cleanup_charge(&self, expected: &[u64]) {
        assert_eq!(self.seen.get(), expected.len());
        assert_eq!(self.admitted.borrow().as_slice(), expected);
        assert_eq!(
            self.control.usage(),
            self.usage_at_stop.get().expect("admission stop usage")
        );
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
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            AdmissionStop::Error => Err(CompilerError::Invalidated),
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Panic => panic!("import retirement admission {target}"),
        }
    }
}

fn assert_fresh_import_admission_stops(ast: &ast::Module, admissions: &[u64]) {
    for target in 1..=admissions.len() {
        for stop in [
            AdmissionStop::Error,
            AdmissionStop::Cancel,
            AdmissionStop::Panic,
        ] {
            let (mut world, main, users) = world();
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut diagnostics = Vec::new();
            match stop {
                AdmissionStop::Error | AdmissionStop::Cancel => {
                    let result = world.resolve_imports_in(
                        &budget,
                        main,
                        ast,
                        &users,
                        &mut diagnostics,
                        &TableStorage::default(),
                    );
                    match stop {
                        AdmissionStop::Error => {
                            assert_eq!(result, Err(CompilerError::Invalidated));
                        }
                        AdmissionStop::Cancel => {
                            assert_eq!(result, Err(CompilerError::Cancelled));
                        }
                        AdmissionStop::Panic => unreachable!(),
                    }
                }
                AdmissionStop::Panic => {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        world.resolve_imports_in(
                            &budget,
                            main,
                            ast,
                            &users,
                            &mut diagnostics,
                            &TableStorage::default(),
                        )
                    }));
                    assert!(result.is_err());
                }
            }
            budget.assert_stopped_without_cleanup_charge(&admissions[..target]);
            let info = world.module(main);
            assert!(info.imports.is_empty());
            assert!(info.marked_imports.is_empty());
            assert!(info.types.is_empty());
            let storage = &world.modules[main.0 as usize].storage;
            assert_eq!(storage.imports.key_bytes, 0);
            assert_eq!(storage.marked_imports.key_bytes, 0);
            assert_eq!(storage.types.key_bytes, 0);
            assert!(diagnostics.is_empty());
        }
    }
}

#[test]
fn ordinary_import_admits_every_owner_before_abnormal_exit() {
    const ADMISSIONS: [u64; 5] = [1, 1, 1, 1, 1];
    let (mut world, main, users) = world();
    let ast = module([import(&["x"], Some("a"), 0)]);
    let budget = AdmissionBudget::new(None);
    let mut diagnostics = Vec::new();
    world
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.admitted.borrow().as_slice(), ADMISSIONS);
    assert_eq!(budget.control.usage(), usage(37, 324));
    assert_eq!(world.module(main).imports["a"], users["x"]);
    assert!(diagnostics.is_empty());
    assert_fresh_import_admission_stops(&ast, &ADMISSIONS);
}

#[test]
fn marked_import_admits_every_owner_before_abnormal_exit() {
    const ADMISSIONS: [u64; 4] = [1, 2, 1, 1];
    let (mut world, main, users) = world();
    let ast = module([import(&["x"], None, 0)]);
    let budget = AdmissionBudget::new(None);
    let mut diagnostics = Vec::new();
    world
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.admitted.borrow().as_slice(), ADMISSIONS);
    assert_eq!(budget.control.usage(), usage(30, 292));
    assert_eq!(world.module(main).marked_imports["x"], Some(users["x"]));
    assert!(diagnostics.is_empty());
    assert_fresh_import_admission_stops(&ast, &ADMISSIONS);
}

fn world_with_marked_none() -> (World, ModuleId, HashMap<String, ModuleId>) {
    let (mut world, main, mut users) = world();
    let mut diagnostics = Vec::new();
    world.resolve_imports(
        main,
        &module([import(&["std", "fs", "Error"], None, 0)]),
        &users,
        &mut diagnostics,
    );
    assert!(diagnostics.is_empty());
    assert_eq!(world.module(main).marked_imports["Error"], None);
    let target = users["x"];
    users.insert("Error".into(), target);
    (world, main, users)
}

#[test]
fn marked_replacement_admits_the_new_value_before_abnormal_exit() {
    const ADMISSIONS: [u64; 2] = [1, 2];
    let ast = module([import(&["Error"], None, 1)]);
    let (mut world, main, users) = world_with_marked_none();
    let budget = AdmissionBudget::new(None);
    let mut diagnostics = Vec::new();
    world
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.admitted.borrow().as_slice(), ADMISSIONS);
    assert_eq!(budget.control.usage(), usage(48, 192));
    assert_eq!(
        world.module(main).marked_imports["Error"],
        Some(users["Error"])
    );
    assert!(diagnostics.is_empty());

    for target in 1..=ADMISSIONS.len() {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let (mut world, main, users) = world_with_marked_none();
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut diagnostics = Vec::new();
            let result = world.resolve_imports_in(
                &budget,
                main,
                &ast,
                &users,
                &mut diagnostics,
                &TableStorage::default(),
            );
            match stop {
                AdmissionStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                AdmissionStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                AdmissionStop::Panic => unreachable!(),
            }
            budget.assert_stopped_without_cleanup_charge(&ADMISSIONS[..target]);
            assert_eq!(world.module(main).marked_imports["Error"], None);
            assert!(diagnostics.is_empty());
        }

        let (mut world, main, users) = world_with_marked_none();
        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let mut diagnostics = Vec::new();
        let result = catch_unwind(AssertUnwindSafe(|| {
            world.resolve_imports_in(
                &budget,
                main,
                &ast,
                &users,
                &mut diagnostics,
                &TableStorage::default(),
            )
        }));
        assert!(result.is_err());
        budget.assert_stopped_without_cleanup_charge(&ADMISSIONS[..target]);
        assert_eq!(world.module(main).marked_imports["Error"], None);
        assert!(diagnostics.is_empty());
    }
}

#[test]
fn type_import_values_have_their_own_admissions() {
    let (mut typed_world, main, users) = world();
    let ast = module([import(&["std", "fs", "Error"], Some("E"), 0)]);
    let budget = AdmissionBudget::new(None);
    let mut diagnostics = Vec::new();
    typed_world
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.admitted.borrow().as_slice(), [1, 1, 1, 1, 1]);
    assert_eq!(budget.control.usage(), usage(67, 324));
    assert_eq!(
        typed_world.module(main).types["E"],
        TypeDef::Enum(typed_world.fs_error)
    );
    assert!(diagnostics.is_empty());
    assert_fresh_import_admission_stops(&ast, &[1, 1, 1, 1, 1]);

    let (mut marked_world, main, users) = world();
    let ast = module([import(&["std", "fs", "Error"], None, 0)]);
    let budget = AdmissionBudget::new(None);
    let mut diagnostics = Vec::new();
    marked_world
        .resolve_imports_in(
            &budget,
            main,
            &ast,
            &users,
            &mut diagnostics,
            &TableStorage::default(),
        )
        .unwrap();
    assert_eq!(budget.admitted.borrow().as_slice(), [1, 1, 1, 1]);
    assert_eq!(budget.control.usage(), usage(80, 229));
    assert_eq!(marked_world.module(main).marked_imports["Error"], None);
    assert!(diagnostics.is_empty());
    assert_fresh_import_admission_stops(&ast, &[1, 1, 1, 1]);
}

struct CancelAt {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAt {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work {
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
fn duplicate_declared_name_observes_cancellation_before_returning() {
    let budget = CancelAt {
        control: control(14, 160, 0),
        work: 10,
    };
    let meter = Controlled(&budget);
    let mut declared = Declared::new(&meter).unwrap();
    assert!(declared.insert(&meter, "a").unwrap());
    assert_eq!(declared.insert(&meter, "a"), Err(CompilerError::Cancelled));
    let stopped = budget.control.usage();
    drop(declared);
    assert_eq!(budget.control.usage(), stopped);
    assert_eq!(stopped, usage(10, 160));
}

#[test]
fn stopped_diagnostics_and_late_cancelled_insertions_never_publish_partial_success() {
    let (mut world, main, users) = world();
    let bank = TableStorage::default();
    let mut diagnostics = Vec::new();
    let ast = module([import(&["z"], Some("a"), 0)]);
    let budget = control(100, 1000, 0);
    let error = world
        .resolve_imports_in(&budget, main, &ast, &users, &mut diagnostics, &bank)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(budget.usage(), usage(21, 160));
    assert_eq!(budget.poll(), Err(error));
    assert!(diagnostics.is_empty());
    assert!(world.module(main).imports.is_empty());

    let ast = module([import(&["x"], Some("a"), 0)]);
    let stopped = control(37, 324, 0);
    stopped.cancel_handle().cancel();
    assert_eq!(
        world.resolve_imports_in(&stopped, main, &ast, &users, &mut diagnostics, &bank),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let late = CancelAt {
        control: control(37, 324, 0),
        work: 33,
    };
    assert_eq!(
        world.resolve_imports_in(&late, main, &ast, &users, &mut diagnostics, &bank),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(late.control.usage(), usage(33, 324));
    assert!(world.module(main).imports.is_empty());
    assert_eq!(world.modules[main.0 as usize].storage.imports.capacity, 4);
    assert_eq!(world.modules[main.0 as usize].storage.imports.key_bytes, 0);
    let fresh = control(37, 292, 0);
    world
        .resolve_imports_in(&fresh, main, &ast, &users, &mut diagnostics, &bank)
        .unwrap();
    assert_eq!(fresh.usage(), usage(37, 292));
    assert_eq!(world.module(main).imports["a"], users["x"]);
}
