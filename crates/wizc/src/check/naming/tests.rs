use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

fn name(text: &str, start: u32) -> ast::Name {
    ast::Name {
        text: text.into(),
        span: Span::new(start, start + 1),
    }
}

fn constant(text: &str, start: u32) -> ast::Item {
    ast::Item::Const(ast::ConstDef {
        docs: String::new(),
        name: name(text, start),
        ty: None,
        value: ast::ExprId(0),
        is_pub: false,
        span: Span::new(start, start + 1),
    })
}

fn path(text: &str, start: u32) -> ast::Pat {
    ast::Pat {
        kind: ast::PatKind::Path {
            segments: vec![name(text, start)],
            args: None,
        },
        span: Span::new(start, start + 1),
    }
}

#[test]
fn canonical_item_and_pattern_scans_have_exact_work_boundaries() {
    let mut constant_module = ast::Module::default();
    constant_module.items.push(constant("a", 0));
    let mut struct_module = ast::Module::default();
    struct_module.items.push(ast::Item::Struct(ast::StructDef {
        docs: String::new(),
        is_resource: false,
        is_opaque: false,
        name: name("T", 0),
        generics: vec![ast::GenericParam {
            name: name("U", 1),
            bounds: Vec::new(),
        }],
        fields: vec![ast::Field {
            name: name("x", 2),
            ty: ast::TypeId(0),
        }],
        is_pub: false,
        span: Span::new(0, 3),
    }));
    let mut binder_module = ast::Module::default();
    binder_module.pats.push(path("a", 0));
    let mut variant_module = ast::Module::default();
    variant_module.pats.push(path("A", 0));
    for (module, work) in [
        (ast::Module::default(), 1),
        (constant_module, 5),
        (struct_module, 13),
        (binder_module, 7),
        (variant_module, 3),
    ] {
        for limit in [work - 1, work, work + 1] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work: limit,
                    storage: 0,
                    diagnostics: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = check_module(&budget, &module);
            if limit < work {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            } else {
                assert_eq!(result.unwrap(), (Vec::new(), 0));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        ..CompilerUsage::default()
                    }
                );
            }
        }
    }
}

#[test]
fn diagnostic_quota_refusal_does_not_publish_a_partial_name_result() {
    for diagnostics in [0, 1, 2] {
        let budget = CompilerControl::new(
            CompilerLimits {
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut names = Names {
            budget: &budget,
            diagnostics: Vec::new(),
            capacity: 0,
        };
        let result = names.check(&name("A", 0), NameClass::Snake, "function");
        if diagnostics == 0 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(names.diagnostics.is_empty());
            assert_eq!(names.capacity, 0);
            assert_eq!(budget.usage().diagnostics, 0);
        } else {
            result.unwrap();
            assert_eq!(
                names.diagnostics,
                [Diagnostic::error(
                    "noncanonical-name",
                    Span::new(0, 1),
                    "`A` is not a canonical function name; use `a` (snake_case)",
                )]
            );
            assert_eq!(names.capacity, 4);
            assert_eq!(budget.usage().diagnostics, 1);
        }
    }
}

#[test]
fn canonicalized_diagnostics_own_text_slots_and_suggestion_disposal() {
    for (work, storage, succeeds) in [
        (147, 192, true),
        (148, 193, true),
        (146, 192, false),
        (147, 191, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics: 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut names = Names {
            budget: &budget,
            diagnostics: Vec::new(),
            capacity: 0,
        };
        let result = names.check(&name("A", 0), NameClass::Snake, "function");
        if succeeds {
            result.unwrap();
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 147,
                    storage: 192,
                    diagnostics: 1,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(names.diagnostics.len(), 1);
            assert_eq!(names.capacity, 4);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(names.diagnostics.is_empty());
            assert_eq!(names.capacity, 0);
        }
    }
}

#[test]
fn declarations_import_classification_and_binding_patterns_keep_diagnostic_order() {
    let mut module = ast::Module::default();
    module.items.push(ast::Item::Import(ast::Import {
        path: vec![name("BadPath", 0), name("Thing", 1)],
        binding: Some(name("alias", 2)),
        span: Span::new(0, 3),
    }));
    module.items.push(ast::Item::Import(ast::Import {
        path: vec![name("snake_mod", 3)],
        binding: Some(name("Alias", 4)),
        span: Span::new(3, 5),
    }));
    module.items.push(ast::Item::Struct(ast::StructDef {
        docs: String::new(),
        is_resource: false,
        is_opaque: false,
        name: name("bad_type", 5),
        generics: vec![ast::GenericParam {
            name: name("bad_t", 6),
            bounds: vec![name("bad_bound", 7)],
        }],
        fields: vec![ast::Field {
            name: name("BadField", 8),
            ty: ast::TypeId(0),
        }],
        is_pub: false,
        span: Span::new(5, 9),
    }));
    module.items.push(ast::Item::Enum(ast::EnumDef {
        docs: String::new(),
        is_opaque: false,
        name: name("bad_enum", 9),
        generics: Vec::new(),
        variants: vec![ast::Variant {
            name: name("bad_case", 10),
            payload: Vec::new(),
        }],
        is_pub: false,
        span: Span::new(9, 11),
    }));
    module.items.push(ast::Item::Fn(ast::FnDef {
        site: ast::ItemId::Item(0),
        docs: String::new(),
        name: name("BadFn", 11),
        generics: Vec::new(),
        params: Vec::new(),
        ret: None,
        uses: None,
        sig_end: 12,
        body: ast::ExprId(0),
        is_pub: false,
        span: Span::new(11, 12),
    }));
    module.items.push(constant("BadConst", 12));
    module.items.push(ast::Item::Effect(ast::EffectDef {
        path: vec![name("BadEffect", 13)],
        is_pub: false,
        span: Span::new(13, 14),
    }));
    module.pats.extend([
        path("BadBinding", 14),
        path("__a", 15),
        path("\u{00c9}clair", 16),
    ]);
    let budget = CompilerControl::new(CompilerProfile::default());
    let (diagnostics, capacity) = check_module(&budget, &module).unwrap();
    let expected = [
        (
            0,
            "`BadPath` is not a canonical module path name; use `bad_path` (snake_case)",
        ),
        (
            2,
            "`alias` is not a canonical import binding name; use `Alias` (UpperCamel)",
        ),
        (
            4,
            "`Alias` is not a canonical import binding name; use `alias` (snake_case)",
        ),
        (
            5,
            "`bad_type` is not a canonical type name; use `BadType` (UpperCamel)",
        ),
        (
            6,
            "`bad_t` is not a canonical generic parameter name; use `BadT` (UpperCamel)",
        ),
        (
            8,
            "`BadField` is not a canonical field name; use `bad_field` (snake_case)",
        ),
        (
            9,
            "`bad_enum` is not a canonical type name; use `BadEnum` (UpperCamel)",
        ),
        (
            10,
            "`bad_case` is not a canonical enum variant name; use `BadCase` (UpperCamel)",
        ),
        (
            11,
            "`BadFn` is not a canonical function name; use `bad_fn` (snake_case)",
        ),
        (
            12,
            "`BadConst` is not a canonical module value name; use `bad_const` (snake_case)",
        ),
        (
            13,
            "`BadEffect` is not a canonical effect name; use `bad_effect` (snake_case)",
        ),
        (
            15,
            "`__a` is not a canonical binding name; use `_a` (snake_case with at most one leading underscore)",
        ),
        (
            16,
            "`\u{00c9}clair` is not a canonical binding name (snake_case with at most one leading underscore)",
        ),
    ];
    assert_eq!(diagnostics.len(), expected.len());
    for (diagnostic, (start, message)) in diagnostics.iter().zip(expected) {
        assert_eq!(
            *diagnostic,
            Diagnostic::error("noncanonical-name", Span::new(start, start + 1), message)
        );
    }
    assert_eq!(budget.usage().diagnostics, 13);
    assert_eq!(capacity, 16);
}

struct CancelOnDiagnostic(CompilerControl);

impl Budget for CancelOnDiagnostic {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)?;
        if usage.diagnostics != 0 {
            assert!(self.0.cancel_handle().cancel());
        }
        Ok(())
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.0.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.0.overflow_error()
    }
}

#[test]
fn cancellation_is_typed_at_entry_and_during_diagnostic_preparation() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        check_module(&budget, &ast::Module::default()),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());

    let budget = CancelOnDiagnostic(CompilerControl::new(CompilerProfile::default()));
    let mut names = Names {
        budget: &budget,
        diagnostics: Vec::new(),
        capacity: 0,
    };
    assert_eq!(
        names.check(&name("A", 0), NameClass::Snake, "function"),
        Err(CompilerError::Cancelled)
    );
    assert!(names.diagnostics.is_empty());
    assert_eq!(names.capacity, 0);
    assert_eq!(budget.0.usage().diagnostics, 1);
}
