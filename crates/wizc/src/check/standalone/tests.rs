use super::*;

use crate::check::types::ModuleId;
use crate::check::world::STD_MODULES;
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits, LimitField};
use crate::span::Span;

fn limits(modules: u64, import_edges: u64, program_targets: u64) -> CompilerLimits {
    CompilerLimits {
        modules,
        import_edges,
        program_targets,
        ..CompilerLimits::default()
    }
}

fn name(text: &str) -> ast::Name {
    ast::Name {
        text: text.to_string(),
        span: Span::new(0, 0),
    }
}

fn import(path: &[&str], binding: &str) -> ast::Item {
    ast::Item::Import(ast::Import {
        path: path.iter().map(|segment| name(segment)).collect(),
        binding: Some(name(binding)),
        span: Span::new(0, 0),
    })
}

fn supplied() -> ast::Module {
    let mut module = ast::Module::default();
    module.items.extend([
        import(&["missing"], "first"),
        ast::Item::Effect(ast::EffectDef {
            path: vec![name("local_effect")],
            public: false,
            span: Span::new(0, 0),
        }),
        import(&["missing"], "second"),
        import(&["std", "io"], "io"),
    ]);
    module
}

#[test]
fn borrowed_slots_and_all_import_occurrences_have_exact_cardinality() {
    let module = supplied();
    let modules = [
        ("same".to_string(), &module),
        ("missing".to_string(), &module),
    ];
    let prelude = ast::Module::default();
    for extra in [0, 1] {
        let measured =
            CompilerRequest::new(limits(3 + extra, 6 + extra, 1 + extra).validate().unwrap());
        admit(&measured, &modules, 0, &prelude).unwrap();
        let usage = measured.usage();
        assert_eq!(
            (usage.program_targets, usage.operation_source_bytes),
            (1, 0)
        );
        measured.try_publish().unwrap();
        let exact = CompilerRequest::new(
            CompilerLimits {
                source_bytes: 0,
                operation_source_bytes: 0,
                work: usage.work,
                storage: usage.storage,
                ..limits(3 + extra, 6 + extra, 1 + extra)
            }
            .validate()
            .unwrap(),
        );
        admit(&exact, &modules, 0, &prelude).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
    }
}

#[test]
fn a_refused_cardinality_stays_stopped_without_refunding_admission() {
    let module = supplied();
    let modules = [
        ("same".to_string(), &module),
        ("missing".to_string(), &module),
    ];
    for (limits, field) in [
        (limits(1, 6, 1), LimitField::Modules),
        (limits(2, 5, 1), LimitField::ImportEdges),
        (limits(2, 6, 0), LimitField::ProgramTargets),
    ] {
        let control = CompilerRequest::new(limits.validate().unwrap());
        let error = CompilerError::BudgetExceeded {
            accounting_version: ACCOUNTING_VERSION,
            limits,
            field,
        };
        let prelude = ast::Module::default();
        assert_eq!(admit(&control, &modules, 0, &prelude), Err(error.clone()));
        let spent = control.usage();
        assert_eq!(admit(&control, &[], 0, &prelude), Err(error.clone()));
        assert_eq!(control.usage(), spent);
        assert_eq!(control.try_publish(), Err(error));
    }
}

#[test]
fn a_program_is_what_its_entry_reaches_counted_in_program_order() {
    let held = [
        ("b", ""),
        ("a", ""),
        ("main", "import a\nimport b\nfn main() {}\n"),
        ("t", ""),
    ]
    .map(|(name, source)| {
        crate::project::analyze_source(name, &format!("{name}.wzi"), source.to_string()).unwrap()
    });
    let modules = held
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect::<Vec<_>>();
    // Held order would pass two modules at main; program order passes one edge there first. Main, its
    // imports and the prelude fill four modules, since `t` is held but not reached.
    for (limits, answer) in [
        (limits(2, 1, 1), Some(LimitField::ImportEdges)),
        (limits(4, 2, 1), None),
    ] {
        let expected = answer.map_or(Ok(()), |field| {
            Err(CompilerError::BudgetExceeded {
                accounting_version: ACCOUNTING_VERSION,
                limits,
                field,
            })
        });
        let request = CompilerRequest::new(limits.validate().unwrap());
        assert_eq!(
            admit(&request, &modules, 2, &ast::Module::default()),
            expected
        );
        let request = CompilerRequest::new(limits.validate().unwrap());
        assert_eq!(
            crate::project::check_modules_with_request(
                &request,
                &crate::RootDatabase::default(),
                &held,
                2
            )
            .map(|_| ()),
            expected
        );
    }
}

#[test]
fn cancelled_ast_admission_does_not_charge_or_publish() {
    let module = supplied();
    let modules = [("main".to_string(), &module)];
    let control = CompilerRequest::new(limits(1, 3, 1).validate().unwrap());
    assert!(control.cancel_handle().cancel());
    assert_eq!(
        admit(&control, &modules, 0, &ast::Module::default()),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(control.usage(), CompilerUsage::default());
    assert_eq!(control.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn private_check_preserves_supplied_order_entry_and_authentic_prelude() {
    let first = ast::Module::default();
    let second = ast::Module::default();
    let modules = [("alpha".to_string(), &first), ("beta".to_string(), &second)];
    let checked = check(&modules, 1, limits(3, 0, 1).validate().unwrap()).unwrap();
    assert_eq!(checked.module_tables().len(), 3);
    assert_eq!(checked.entry(), ModuleId(STD_MODULES as u32 + 1));
    for (offset, expected) in ["alpha", "beta", crate::project::PRELUDE]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            checked
                .world()
                .module(ModuleId((STD_MODULES + offset) as u32))
                .name,
            expected
        );
    }
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty())
    );
}

#[test]
fn the_implicit_prelude_counts_toward_modules_as_on_every_other_path() {
    let module = ast::Module::default();
    let modules = [("alpha".to_string(), &module)];
    assert!(matches!(
        check(&modules, 0, limits(1, 0, 1).validate().unwrap()),
        Err(CompilerError::BudgetExceeded {
            field: LimitField::Modules,
            ..
        })
    ));
    let request = CompilerRequest::new(limits(1, 0, 1).validate().unwrap());
    let db = crate::RootDatabase::default();
    let alpha = crate::project::analyze_source_with_request(
        &request,
        &db,
        "alpha",
        "alpha.wzi",
        String::new(),
    )
    .unwrap();
    assert!(matches!(
        crate::project::check_modules_with_request(&request, &db, &[alpha], 0),
        Err(CompilerError::BudgetExceeded {
            field: LimitField::Modules,
            ..
        })
    ));
    check(&modules, 0, limits(2, 0, 1).validate().unwrap()).unwrap();
}

#[test]
fn cardinality_does_not_rewrite_an_out_of_range_entry() {
    let module = ast::Module::default();
    let modules = [("alpha".to_string(), &module)];
    let checked = check(&modules, 9, limits(2, 0, 1).validate().unwrap()).unwrap();
    assert_eq!(checked.entry(), ModuleId(STD_MODULES as u32));
    let diagnostic = checked.module_tables()[0]
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "invalid-entry-module")
        .expect("the ordinary invalid-entry diagnostic");
    assert_eq!(diagnostic.span, Span::new(0, 0));
    assert_eq!(
        diagnostic.message,
        "entry module index 9 is out of range for 2 loaded modules"
    );
}
