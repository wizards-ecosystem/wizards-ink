use super::*;

use crate::ast;
use crate::compiler_control::CompilerProfile;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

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

fn world_with_main(count: u32) -> (World, ModuleId) {
    let mut module = ast::Module::default();
    for index in 0..count {
        module.items.push(ast::Item::Fn(ast::FnDef {
            site: ast::ItemId::Item(index),
            docs: String::new(),
            name: ast::Name {
                text: "main".into(),
                span: Span::new(index, index + 1),
            },
            generics: Vec::new(),
            params: Vec::new(),
            return_type: None,
            uses: None,
            signature_end: 0,
            body: ast::ExprId(index),
            public: false,
            span: Span::new(index, index + 1),
            conformance: None,
        }));
    }
    let mut world = World::new();
    let id = world.register_module("app", &module, &mut Vec::new());
    (world, id)
}

#[test]
fn missing_and_ambient_main_have_exact_controlled_admission() {
    let (world, entry) = world_with_main(0);
    let mut table = ModuleTables::default();
    let storage = TableStorage::default();
    let exact = control(9, 0);
    assert!(
        validate(&exact, &world, entry, &mut table, &storage)
            .unwrap()
            .as_ref()
            .is_none()
    );
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 9,
            ..CompilerUsage::default()
        }
    );
    let stopped = control(8, 0);
    assert!(matches!(
        validate(&stopped, &world, entry, &mut table, &storage),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let (world, entry) = world_with_main(1);
    let exact = control(17, 64);
    let main = validate(&exact, &world, entry, &mut table, &storage)
        .unwrap()
        .into_inner()
        .unwrap();
    assert_eq!(main.function, crate::check::types::FnId(0));
    assert!(matches!(main.abi, MainAbi::Ambient));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 17,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    for (work, bytes) in [(16, 64), (17, 63)] {
        let stopped = control(work, bytes);
        let Err(error) = validate(&stopped, &world, entry, &mut table, &storage) else {
            panic!("entry validation unexpectedly succeeded")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(stopped.try_publish(), Err(error));
    }
    assert!(table.diagnostics.is_empty());
}

#[test]
fn caps_abi_uses_nominal_identity_and_by_value_admission() {
    let (mut world, entry) = world_with_main(1);
    world.fns[0].params.push(crate::check::world::ParamSig {
        label: None,
        pattern: ast::PatId(0),
        inout: false,
        read: false,
        ty: Ty::Struct(world.caps, Vec::new()),
        default: None,
        span: Span::new(0, 0),
        nonescaping: false,
    });
    let exact = control(19, 64);
    let mut table = ModuleTables::default();
    let storage = TableStorage::default();
    let main = validate(&exact, &world, entry, &mut table, &storage)
        .unwrap()
        .into_inner()
        .unwrap();
    assert!(matches!(main.abi, MainAbi::RootCaps));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 19,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    for (inout, read, default, ty) in [
        (true, false, None, Ty::Struct(world.caps, Vec::new())),
        (false, true, None, Ty::Struct(world.caps, Vec::new())),
        (
            false,
            false,
            Some(ast::ExprId(0)),
            Ty::Struct(world.caps, Vec::new()),
        ),
        (false, false, None, Ty::Struct(world.range, Vec::new())),
    ] {
        world.fns[0].params[0].inout = inout;
        world.fns[0].params[0].read = read;
        world.fns[0].params[0].default = default;
        world.fns[0].params[0].ty = ty;
        let request = CompilerControl::new(CompilerProfile::default());
        let mut table = ModuleTables::default();
        assert!(
            validate(
                &request,
                &world,
                entry,
                &mut table,
                &TableStorage::default()
            )
            .unwrap()
            .as_ref()
            .is_none()
        );
        assert_eq!(table.diagnostics.len(), 1);
        assert_eq!(table.diagnostics[0].code, "main-signature");
    }
}

#[test]
fn diagnostic_refusal_and_cancellation_never_append_a_partial_entry_error() {
    let (world, entry) = world_with_main(2);
    let stopped = CompilerControl::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut table = ModuleTables::default();
    let storage = TableStorage::default();
    assert!(matches!(
        validate(&stopped, &world, entry, &mut table, &storage),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(table.diagnostics.is_empty());
    let fresh = CompilerControl::new(CompilerProfile::default());
    assert!(
        validate(&fresh, &world, entry, &mut table, &storage)
            .unwrap()
            .as_ref()
            .is_none()
    );
    assert_eq!(table.diagnostics[0].span, Span::new(1, 2));
    assert_eq!(
        table.diagnostics[0].message,
        "`main` is the entry point, so a program has exactly one"
    );
    let stopped = CompilerControl::new(CompilerProfile::default());
    assert!(stopped.cancel_handle().cancel());
    let mut clean = ModuleTables::default();
    assert_eq!(
        invalid_entry_module(&stopped, 8, 1, &mut clean, &TableStorage::default()),
        Err(CompilerError::Cancelled)
    );
    assert!(clean.diagnostics.is_empty());
    let fresh = CompilerControl::new(CompilerProfile::default());
    invalid_entry_module(&fresh, 8, 1, &mut clean, &TableStorage::default()).unwrap();
    assert_eq!(
        clean.diagnostics[0].message,
        "entry module index 8 is out of range for 1 loaded module"
    );
}
