use super::*;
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
    for (work, storage, success) in [(12, 160, true), (11, 160, false), (12, 159, false)] {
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
            assert_eq!(budget.usage(), usage(12, 160));
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let budget = control(46, 448, 0);
    let meter = Controlled(&budget);
    let mut declared = Declared::new(&meter).unwrap();
    for name in ["a", "b", "c", "d", "e"] {
        assert!(declared.insert(&meter, name).unwrap());
    }
    assert_eq!(declared.capacity, 8);
    declared.prepare_drop(&meter).unwrap();
    assert_eq!(budget.usage(), usage(46, 448));
}

#[test]
fn empty_ordinary_and_marked_imports_have_independent_exact_bills() {
    for (marked, work, storage) in [(false, 33, 324), (true, 26, 292)] {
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
    let budget = control(3, 64, 0);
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
    assert_eq!(budget.usage(), usage(3, 64));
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
    let (mut world, main, users) = world();
    let ast = module([import(&["x"], None, 1), import(&["x"], None, 2)]);
    let budget = control(54, 424, 0);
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
    assert_eq!(budget.usage(), usage(54, 424));
    assert_eq!(world.module(main).marked_imports["x"], Some(users["x"]));
    assert!(world.module(main).imports.is_empty());
    assert!(diagnostics.is_empty());

    let ast = module([
        import(&["x"], Some("x"), 3),
        import(&["std", "fs", "Error"], None, 4),
    ]);
    let budget = CompilerControl::new(Default::default());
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
    assert_eq!(world.module(main).imports["x"], users["x"]);
    assert_eq!(world.module(main).marked_imports["x"], Some(users["x"]));
    assert_eq!(world.module(main).marked_imports["Error"], None);
    assert!(!world.module(main).types.contains_key("Error"));
    assert!(diagnostics.is_empty());

    let ast = module([import(&["wrong", "x"], None, 5)]);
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
    assert_eq!(world.module(main).marked_imports["x"], None);
    assert_eq!(world.module(main).imports["x"], users["x"]);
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
    assert_eq!(diagnostics.last().unwrap().message, "`m` has no type `E`");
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
    assert_eq!(budget.usage(), usage(17, 160));
    assert_eq!(budget.poll(), Err(error));
    assert!(diagnostics.is_empty());
    assert!(world.module(main).imports.is_empty());

    let ast = module([import(&["x"], Some("a"), 0)]);
    let stopped = control(33, 324, 0);
    stopped.cancel_handle().cancel();
    assert_eq!(
        world.resolve_imports_in(&stopped, main, &ast, &users, &mut diagnostics, &bank),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let late = CancelAt {
        control: control(33, 324, 0),
        work: 29,
    };
    assert_eq!(
        world.resolve_imports_in(&late, main, &ast, &users, &mut diagnostics, &bank),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(late.control.usage(), usage(29, 324));
    assert!(world.module(main).imports.is_empty());
    assert_eq!(world.modules[main.0 as usize].storage.imports.capacity, 4);
    assert_eq!(world.modules[main.0 as usize].storage.imports.key_bytes, 0);
    let fresh = control(33, 292, 0);
    world
        .resolve_imports_in(&fresh, main, &ast, &users, &mut diagnostics, &bank)
        .unwrap();
    assert_eq!(fresh.usage(), usage(33, 292));
    assert_eq!(world.module(main).imports["a"], users["x"]);
}
