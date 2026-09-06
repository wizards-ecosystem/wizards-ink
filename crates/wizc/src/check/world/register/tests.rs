use super::*;
use crate::check::types::materialize::Materializer;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn usage(control: &CompilerControl, work: u64, storage: u64) {
    assert_eq!(
        control.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
}

fn name(text: &str, start: u32) -> ast::Name {
    ast::Name {
        text: text.into(),
        span: Span::new(start, start),
    }
}

fn functions(names: &[&str]) -> ast::Module {
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ast::ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 0),
    });
    for (index, text) in names.iter().enumerate() {
        module.items.push(ast::Item::Fn(ast::FnDef {
            site: ast::ItemId::Item(index as u32),
            docs: String::new(),
            name: name(text, index as u32),
            generics: Vec::new(),
            params: Vec::new(),
            ret: None,
            uses: None,
            sig_end: 0,
            body: ast::ExprId(0),
            is_pub: false,
            span: Span::new(index as u32, index as u32),
        }));
    }
    module
}

#[test]
fn empty_module_admission_has_an_exact_publication_boundary() {
    for (work, storage, success) in [
        (5, 452, true),
        (6, 453, true),
        (4, 452, false),
        (5, 451, false),
    ] {
        let mut world = World::new();
        let initial = world.modules.len();
        let control = control(work, storage);
        let result = world.register_module_in(
            &control,
            "m",
            &ast::Module::default(),
            &mut Vec::new(),
            &TableStorage::default(),
        );
        if success {
            let id = result.unwrap();
            assert_eq!(id, ModuleId(initial as u32));
            assert_eq!(world.modules[id.0 as usize].name, "m");
            usage(&control, 5, 452);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(world.modules.len(), initial);
        }
    }
}

#[test]
fn function_sites_pay_for_their_complete_portable_key() {
    for (site, work) in [(ast::ItemId::Item(0), 51), (ast::ItemId::Main, 43)] {
        let mut module = functions(&["f"]);
        let ast::Item::Fn(def) = &mut module.items[0] else {
            unreachable!()
        };
        def.site = site;
        for (limit_work, storage, success) in [
            (work, 1424, true),
            (work - 1, 1424, false),
            (work, 1423, false),
        ] {
            let mut world = World::new();
            let initial = world.modules.len();
            let control = control(limit_work, storage);
            let mut diagnostics = Vec::new();
            let result = world.register_module_in(
                &control,
                "m",
                &module,
                &mut diagnostics,
                &TableStorage::default(),
            );
            if success {
                let id = result.unwrap();
                assert_eq!(world.fn_sites[&(id, site)], FnId(0));
                assert_eq!(world.fns[0].site, site);
                let ValueDef::Fns(set) = &world.modules[id.0 as usize].values["f"] else {
                    unreachable!()
                };
                assert_eq!(&**set, &[FnId(0)]);
                assert!(diagnostics.is_empty());
                usage(&control, work, 1424);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                assert_eq!(world.modules.len(), initial);
            }
        }
    }
}

#[test]
fn interleaved_overload_groups_keep_independent_growth_and_source_order() {
    let module = functions(&["f", "g", "f", "f", "f", "f"]);
    for (work, storage, success) in [(293, 4988, true), (292, 4988, false), (293, 4987, false)] {
        let mut world = World::new();
        let initial = world.modules.len();
        let control = control(work, storage);
        let mut diagnostics = Vec::new();
        let result = world.register_module_in(
            &control,
            "m",
            &module,
            &mut diagnostics,
            &TableStorage::default(),
        );
        if success {
            let id = result.unwrap();
            let values = &world.modules[id.0 as usize].values;
            let ValueDef::Fns(f) = &values["f"] else {
                unreachable!()
            };
            let ValueDef::Fns(g) = &values["g"] else {
                unreachable!()
            };
            assert_eq!(&**f, &[FnId(0), FnId(2), FnId(3), FnId(4), FnId(5)]);
            assert_eq!(&**g, &[FnId(1)]);
            for index in 0..6 {
                assert_eq!(world.fn_sites[&(id, ast::ItemId::Item(index))], FnId(index));
            }
            assert_eq!(
                world
                    .fns
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>(),
                ["f", "g", "f", "f", "f", "f"]
            );
            assert!(diagnostics.is_empty());
            usage(&control, 293, 4988);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(world.modules.len(), initial);
        }
    }
}

struct CancelAtWork {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAtWork {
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
fn final_cancellation_cannot_publish_the_prepared_module() {
    for (module, work, storage) in [
        (ast::Module::default(), 5, 452),
        (functions(&["f"]), 51, 1424),
    ] {
        let mut world = World::new();
        let initial = world.modules.len();
        let budget = CancelAtWork {
            control: CompilerControl::new(CompilerProfile::default()),
            work,
        };
        let result = world.register_module_in(
            &budget,
            "m",
            &module,
            &mut Vec::new(),
            &TableStorage::default(),
        );
        assert_eq!(result, Err(CompilerError::Cancelled));
        assert_eq!(world.modules.len(), initial);
        usage(&budget.control, work, storage);
    }
    let mut world = World::new();
    let initial = world.modules.len();
    let control = CompilerControl::new(CompilerProfile::default());
    control.cancel_handle().cancel();
    assert_eq!(
        world.register_module_in(
            &control,
            "m",
            &ast::Module::default(),
            &mut Vec::new(),
            &TableStorage::default()
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(world.modules.len(), initial);
    assert_eq!(control.usage(), CompilerUsage::default());
}

#[test]
fn registration_preserves_diagnostic_prefixes_and_malformed_type_identities() {
    let mut module = functions(&["f"]);
    module.items.insert(
        0,
        ast::Item::Const(ast::ConstDef {
            docs: String::new(),
            name: name("f", 10),
            ty: None,
            value: ast::ExprId(0),
            is_pub: false,
            span: Span::new(10, 10),
        }),
    );
    let ast::Item::Fn(def) = &mut module.items[1] else {
        unreachable!()
    };
    def.site = ast::ItemId::Item(1);
    for (text, start) in [("Int", 12), ("", 20), ("", 24)] {
        module.items.push(ast::Item::Struct(ast::StructDef {
            docs: String::new(),
            is_resource: false,
            is_opaque: false,
            name: name(text, start),
            generics: Vec::new(),
            fields: Vec::new(),
            is_pub: false,
            span: Span::new(start, start),
        }));
    }
    let control = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&control);
    let bank = TableStorage::default();
    let mut diagnostics = Vec::new();
    meter
        .diagnostic(&mut diagnostics, &bank, "prefix", Span::new(0, 0), || {
            meter.format(format_args!("earlier"))
        })
        .unwrap();
    let prefix = diagnostics[0].clone();
    let mut world = World::new();
    let id = world
        .register_module_in(&control, "m", &module, &mut diagnostics, &bank)
        .unwrap();
    assert_eq!(diagnostics[0], prefix);
    assert_eq!(
        diagnostics.iter().map(|d| d.code).collect::<Vec<_>>(),
        ["prefix", "duplicate-name", "reserved-type-name"]
    );
    assert_eq!(
        diagnostics[1].message,
        "`f` is already defined in this module, and not as a function"
    );
    assert_eq!(diagnostics[2].message, "`Int` is a built-in type name");
    assert_eq!(diagnostics[1].span, Span::new(0, 0));
    assert_eq!(diagnostics[2].span, Span::new(12, 12));
    assert_eq!(control.usage().diagnostics, 3);
    assert!(world.fns.is_empty());
    assert_eq!(world.consts.len(), 1);
    let info = &world.modules[id.0 as usize];
    assert!(info.types.contains_key("\u{0}20"));
    assert!(info.types.contains_key("\u{0}24"));
    assert_ne!(info.types["\u{0}20"], info.types["\u{0}24"]);
}
