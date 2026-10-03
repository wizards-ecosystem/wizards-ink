use super::*;
use crate::check::effects::EffectId;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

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
            conformance: None,
        }));
    }
    module
}

fn comprehensive_module() -> ast::Module {
    let mut module = functions(&["f"]);
    module.items.extend([
        ast::Item::Struct(ast::StructDef {
            docs: String::new(),
            is_resource: false,
            is_opaque: false,
            name: name("S", 10),
            generics: Vec::new(),
            fields: Vec::new(),
            is_pub: false,
            span: Span::new(10, 10),
        }),
        ast::Item::Enum(ast::EnumDef {
            docs: String::new(),
            is_opaque: false,
            name: name("E", 11),
            generics: Vec::new(),
            variants: Vec::new(),
            is_pub: false,
            span: Span::new(11, 11),
        }),
        ast::Item::Const(ast::ConstDef {
            docs: String::new(),
            name: name("c", 12),
            ty: None,
            value: ast::ExprId(0),
            is_pub: false,
            span: Span::new(12, 12),
        }),
        ast::Item::Effect(ast::EffectDef {
            path: vec![name("local", 14)],
            is_pub: false,
            span: Span::new(14, 14),
        }),
        ast::Item::Test(ast::TestDef {
            name: "works".to_owned(),
            body: ast::ExprId(0),
            span: Span::new(15, 15),
        }),
    ]);
    module
}

fn diagnostic_module() -> ast::Module {
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ast::ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 0),
    });
    for start in [1, 2] {
        module.items.push(ast::Item::Const(ast::ConstDef {
            docs: String::new(),
            name: name("c", start),
            ty: None,
            value: ast::ExprId(0),
            is_pub: false,
            span: Span::new(start, start),
        }));
    }
    module
}

fn interface_module() -> ast::Module {
    let mut module = ast::Module::default();
    module.types.push(ast::TypeRef {
        kind: ast::TypeRefKind::Path {
            segments: vec![name("Describe", 30)],
            args: Vec::new(),
        },
        span: Span::new(30, 30),
    });
    module.items.push(ast::Item::Interface(ast::InterfaceDef {
        docs: String::new(),
        name: name("Describe", 10),
        generics: Vec::new(),
        requirements: Vec::new(),
        is_pub: false,
        span: Span::new(0, 20),
    }));
    module.items.push(ast::Item::Conform(ast::ConformDef {
        target: vec![name("shapes", 22), name("Point", 29)],
        generics: Vec::new(),
        interface: ast::TypeId(0),
        span: Span::new(21, 40),
    }));
    module
}

#[derive(Debug, PartialEq, Eq)]
struct EffectSnapshot {
    path: String,
    parent: Option<EffectId>,
    children: Vec<EffectId>,
    declared: bool,
    owner: Option<ModuleId>,
}

#[derive(Debug, PartialEq, Eq)]
struct RegistrationSnapshot {
    lengths: [usize; 7],
    fn_sites: std::collections::HashMap<(ModuleId, ast::ItemId), FnId>,
    effects: Vec<EffectSnapshot>,
    trait_tables: (bool, usize),
    storage: ([u64; 6], (u64, usize), (u64, u64, usize)),
    diagnostics: Vec<Diagnostic>,
    diagnostic_capacity: u64,
}

fn snapshot(
    world: &World,
    diagnostics: &[Diagnostic],
    storage: &TableStorage,
) -> RegistrationSnapshot {
    RegistrationSnapshot {
        lengths: [
            world.modules.len(),
            world.structs.len(),
            world.enums.len(),
            world.fns.len(),
            world.consts.len(),
            world.tests.len(),
            world.effects.all().count(),
        ],
        fn_sites: world.fn_sites.clone(),
        effects: world
            .effects
            .all()
            .map(|id| EffectSnapshot {
                path: world.effects.path(id).to_owned(),
                parent: world.effects.parent(id),
                children: world.effects.children(id).to_vec(),
                declared: world.effects.is_declared(id),
                owner: world.effects.owner(id),
            })
            .collect(),
        trait_tables: (
            world.trait_tables.is_settled(),
            world.trait_tables.entries(),
        ),
        storage: (
            [
                world.storage.modules,
                world.storage.structs,
                world.storage.enums,
                world.storage.fns,
                world.storage.consts,
                world.storage.tests,
            ],
            world.storage.fn_sites.state(),
            world.effects.storage_state(),
        ),
        diagnostics: diagnostics.to_vec(),
        diagnostic_capacity: storage.diagnostic_capacity(),
    }
}

#[test]
fn empty_module_admission_has_an_exact_publication_boundary() {
    for (work, storage, success) in [
        (51, 1220, true),
        (52, 1221, true),
        (50, 1220, false),
        (51, 1219, false),
    ] {
        let mut world = World::new();
        let initial = world.modules.len();
        let control = control(work, storage);
        let table_storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let before = snapshot(&world, &diagnostics, &table_storage);
        let result = world.register_module_in(
            &control,
            "m",
            &ast::Module::default(),
            &mut diagnostics,
            &table_storage,
        );
        if success {
            let id = result.unwrap();
            assert_eq!(id, ModuleId(initial as u32));
            assert_eq!(world.modules[id.0 as usize].name, "m");
            usage(&control, 51, 1220);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(world.modules.len(), initial);
            assert_eq!(snapshot(&world, &diagnostics, &table_storage), before);
        }
    }
}

#[test]
fn function_sites_pay_for_their_complete_portable_key() {
    for (site, work) in [(ast::ItemId::Item(0), 134), (ast::ItemId::Main, 121)] {
        let mut module = functions(&["f"]);
        let ast::Item::Fn(def) = &mut module.items[0] else {
            unreachable!()
        };
        def.site = site;
        for (limit_work, storage, success) in [
            (work, 2416, true),
            (work - 1, 2416, false),
            (work, 2415, false),
        ] {
            let mut world = World::new();
            let initial = world.modules.len();
            let control = control(limit_work, storage);
            let mut diagnostics = Vec::new();
            let table_storage = TableStorage::default();
            let before = snapshot(&world, &diagnostics, &table_storage);
            let result =
                world.register_module_in(&control, "m", &module, &mut diagnostics, &table_storage);
            if success {
                let id = result.unwrap();
                assert_eq!(world.fn_sites[&(id, site)], FnId(0));
                assert_eq!(world.fns[0].site, site);
                let ValueDef::Fns(set) = &world.modules[id.0 as usize].values["f"] else {
                    unreachable!()
                };
                assert_eq!(&**set, &[FnId(0)]);
                assert!(diagnostics.is_empty());
                usage(&control, work, 2416);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                assert_eq!(world.modules.len(), initial);
                assert_eq!(snapshot(&world, &diagnostics, &table_storage), before);
            }
        }
    }
}

#[test]
fn interleaved_overload_groups_keep_independent_growth_and_source_order() {
    let module = functions(&["f", "g", "f", "f", "f", "f"]);
    for (work, storage, success) in [(541, 6684, true), (540, 6684, false), (541, 6683, false)] {
        let mut world = World::new();
        let initial = world.modules.len();
        let control = control(work, storage);
        let mut diagnostics = Vec::new();
        let table_storage = TableStorage::default();
        let before = snapshot(&world, &diagnostics, &table_storage);
        let result =
            world.register_module_in(&control, "m", &module, &mut diagnostics, &table_storage);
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
            usage(&control, 541, 6684);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(world.modules.len(), initial);
            assert_eq!(snapshot(&world, &diagnostics, &table_storage), before);
        }
    }
}

struct AdmissionBoundary {
    control: CompilerControl,
    at: usize,
    calls: Cell<usize>,
    panic: bool,
}

#[derive(Clone, Copy)]
enum PublicationStop {
    Error,
    Cancel,
    Panic,
}

struct PublicationBoundary {
    control: CompilerControl,
    target: Option<(usize, PublicationStop)>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl PublicationBoundary {
    fn new(target: Option<(usize, PublicationStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }
}

impl Budget for PublicationBoundary {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if let Some((target, stop)) = self.target
            && poll == target
        {
            self.usage_at_stop.set(Some(self.control.usage()));
            match stop {
                PublicationStop::Error => return Err(CompilerError::Invalidated),
                PublicationStop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                PublicationStop::Panic => panic!("module publication poll {target}"),
            }
        }
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

fn register_after_naming(
    world: &mut World,
    budget: &dyn Budget,
    module: &ast::Module,
    diagnostics: &mut Vec<Diagnostic>,
    storage: &TableStorage,
) -> Result<ModuleId, CompilerError> {
    let staged = crate::check::naming::check_module(budget, module)?;
    world.register_module_after_naming_in(budget, "m", module, diagnostics, storage, staged)
}

impl Budget for AdmissionBoundary {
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
        let calls = self.calls.get() + 1;
        self.calls.set(calls);
        if calls == self.at {
            if self.panic {
                panic!("panic after the last retirement admission");
            }
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }
}

#[test]
fn final_cancellation_cannot_publish_the_prepared_module() {
    for (module, admission, work, storage) in [
        (ast::Module::default(), 21, 43, 1220),
        (functions(&["f"]), 40, 126, 2416),
    ] {
        let mut world = World::new();
        let table_storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let before = snapshot(&world, &diagnostics, &table_storage);
        let budget = AdmissionBoundary {
            control: CompilerControl::new(CompilerProfile::default()),
            at: admission,
            calls: Cell::new(0),
            panic: false,
        };
        let result =
            world.register_module_in(&budget, "m", &module, &mut diagnostics, &table_storage);
        assert_eq!(result, Err(CompilerError::Cancelled));
        assert_eq!(budget.calls.get(), admission);
        usage(&budget.control, work, storage);
        assert_eq!(snapshot(&world, &diagnostics, &table_storage), before);
    }
    let mut world = World::new();
    let table_storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    let before = snapshot(&world, &diagnostics, &table_storage);
    let control = CompilerControl::new(CompilerProfile::default());
    control.cancel_handle().cancel();
    assert_eq!(
        world.register_module_in(
            &control,
            "m",
            &ast::Module::default(),
            &mut diagnostics,
            &table_storage
        ),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(snapshot(&world, &diagnostics, &table_storage), before);
    assert_eq!(control.usage(), CompilerUsage::default());
}

#[test]
fn last_admission_cancellation_and_panic_leave_the_whole_registration_unpublished() {
    let module = comprehensive_module();
    let mut counted_world = World::new();
    let counted_storage = TableStorage::with_diagnostics(1);
    let mut counted_diagnostics = Vec::with_capacity(1);
    counted_diagnostics.push(Diagnostic::error("prefix", Span::new(0, 0), "earlier"));
    let counter = AdmissionBoundary {
        control: CompilerControl::new(CompilerProfile::default()),
        at: usize::MAX,
        calls: Cell::new(0),
        panic: false,
    };
    let module_id = counted_world
        .register_module_in(
            &counter,
            "m",
            &module,
            &mut counted_diagnostics,
            &counted_storage,
        )
        .unwrap();
    assert_eq!(counted_world.modules.len(), module_id.0 as usize + 1);
    assert_eq!(counted_world.structs.len(), 3);
    assert_eq!(counted_world.enums.len(), 6);
    assert_eq!(counted_world.fns.len(), 1);
    assert_eq!(counted_world.consts.len(), 1);
    assert_eq!(counted_world.tests.len(), 1);
    let local = counted_world.effects.lookup_in(module_id, "local").unwrap();
    assert_eq!(counted_world.effects.owner(local), Some(module_id));
    assert_eq!(counted_diagnostics.len(), 1);
    let last = counter.calls.get();
    assert!(last > 0);

    for panic in [false, true] {
        let mut world = World::new();
        let storage = TableStorage::with_diagnostics(1);
        let mut diagnostics = Vec::with_capacity(1);
        diagnostics.push(Diagnostic::error("prefix", Span::new(0, 0), "earlier"));
        let before = snapshot(&world, &diagnostics, &storage);
        let budget = AdmissionBoundary {
            control: CompilerControl::new(CompilerProfile::default()),
            at: last,
            calls: Cell::new(0),
            panic,
        };
        if panic {
            assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    let _ =
                        world.register_module_in(&budget, "m", &module, &mut diagnostics, &storage);
                }))
                .is_err()
            );
        } else {
            assert_eq!(
                world.register_module_in(&budget, "m", &module, &mut diagnostics, &storage,),
                Err(CompilerError::Cancelled)
            );
        }
        assert_eq!(budget.calls.get(), last);
        assert_eq!(snapshot(&world, &diagnostics, &storage), before);
    }
}

#[test]
fn failed_staged_diagnostics_preserve_the_caller_and_its_logical_capacity() {
    let module = diagnostic_module();
    let mut counted_world = World::new();
    let counted_storage = TableStorage::with_diagnostics(1);
    let mut counted_diagnostics = Vec::with_capacity(1);
    counted_diagnostics.push(Diagnostic::error("prefix", Span::new(0, 0), "earlier"));
    let counter = AdmissionBoundary {
        control: CompilerControl::new(CompilerProfile::default()),
        at: usize::MAX,
        calls: Cell::new(0),
        panic: false,
    };
    counted_world
        .register_module_in(
            &counter,
            "m",
            &module,
            &mut counted_diagnostics,
            &counted_storage,
        )
        .unwrap();
    assert_eq!(counted_diagnostics.len(), 2);
    assert!(counted_storage.diagnostic_capacity() > 1);

    let mut world = World::new();
    let storage = TableStorage::with_diagnostics(1);
    let mut diagnostics = Vec::with_capacity(1);
    diagnostics.push(Diagnostic::error("prefix", Span::new(0, 0), "earlier"));
    let before = snapshot(&world, &diagnostics, &storage);
    let budget = AdmissionBoundary {
        control: CompilerControl::new(CompilerProfile::default()),
        at: counter.calls.get(),
        calls: Cell::new(0),
        panic: false,
    };
    assert_eq!(
        world.register_module_in(&budget, "m", &module, &mut diagnostics, &storage),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.calls.get(), counter.calls.get());
    assert_eq!(snapshot(&world, &diagnostics, &storage), before);
}

#[test]
fn naming_and_registration_publish_one_batch_only_after_the_final_poll() {
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ast::ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 0),
    });
    for start in [1, 2] {
        module.items.push(ast::Item::Const(ast::ConstDef {
            docs: String::new(),
            name: name("BadConst", start),
            ty: None,
            value: ast::ExprId(0),
            is_pub: false,
            span: Span::new(start, start),
        }));
    }

    let mut counted_world = World::new();
    counted_world
        .refresh_resource_shapes_with(&Ordinary)
        .unwrap();
    let counted_storage = TableStorage::default();
    let mut counted_diagnostics = Vec::new();
    let counter = PublicationBoundary::new(None);
    register_after_naming(
        &mut counted_world,
        &counter,
        &module,
        &mut counted_diagnostics,
        &counted_storage,
    )
    .unwrap();
    assert_eq!(
        counted_diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect::<Vec<_>>(),
        ["noncanonical-name", "noncanonical-name", "duplicate-name"]
    );
    let final_poll = counter.polls.get();
    assert_ne!(final_poll, 0);

    for stop in [
        PublicationStop::Error,
        PublicationStop::Cancel,
        PublicationStop::Panic,
    ] {
        let mut world = World::new();
        world.refresh_resource_shapes_with(&Ordinary).unwrap();
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let before = snapshot(&world, &diagnostics, &storage);
        let budget = PublicationBoundary::new(Some((final_poll, stop)));
        match stop {
            PublicationStop::Error => assert!(matches!(
                register_after_naming(&mut world, &budget, &module, &mut diagnostics, &storage,),
                Err(CompilerError::Invalidated)
            )),
            PublicationStop::Cancel => assert!(matches!(
                register_after_naming(&mut world, &budget, &module, &mut diagnostics, &storage,),
                Err(CompilerError::Cancelled)
            )),
            PublicationStop::Panic => assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    let _ = register_after_naming(
                        &mut world,
                        &budget,
                        &module,
                        &mut diagnostics,
                        &storage,
                    );
                }))
                .is_err()
            ),
        }
        assert_eq!(
            budget.control.usage(),
            budget.usage_at_stop.get().expect("publication stop usage")
        );
        assert_eq!(snapshot(&world, &diagnostics, &storage), before);
    }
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
        .diagnostic(
            &mut diagnostics,
            &bank,
            "prefix",
            Span::new(0, 0),
            format_args!("earlier"),
        )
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

/// Until G-046's checker lands, an interface and a conformance are each
/// refused and register nothing, at an exact boundary, and a stop at the last
/// admission publishes neither.
#[test]
fn an_interface_or_conformance_is_refused_and_registers_nothing() {
    let module = interface_module();
    let mut world = World::new();
    let storage = TableStorage::default();
    let mut diagnostics = Vec::new();
    let before = snapshot(&world, &diagnostics, &storage);
    let counter = AdmissionBoundary {
        control: CompilerControl::new(CompilerProfile::default()),
        at: usize::MAX,
        calls: Cell::new(0),
        panic: false,
    };
    world
        .register_module_in(&counter, "m", &module, &mut diagnostics, &storage)
        .unwrap();
    assert_eq!(
        diagnostics
            .iter()
            .map(|diagnostic| (diagnostic.code, diagnostic.span))
            .collect::<Vec<_>>(),
        [
            ("unchecked-interface", Span::new(10, 10)),
            ("unchecked-interface", Span::new(22, 29))
        ]
    );
    assert!(
        diagnostics[0]
            .message
            .starts_with("`interface` declarations")
    );
    assert!(diagnostics[1].message.starts_with("`conform` declarations"));
    let after = snapshot(&world, &diagnostics, &storage);
    assert_eq!(after.lengths[0], before.lengths[0] + 1);
    assert_eq!(after.lengths[1..], before.lengths[1..]);

    let usage = counter.control.usage();
    for (work, limit, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let mut world = World::new();
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let before = snapshot(&world, &diagnostics, &storage);
        let control = control(work, limit);
        let result = world.register_module_in(&control, "m", &module, &mut diagnostics, &storage);
        if success {
            result.unwrap();
            assert_eq!(diagnostics.len(), 2);
            assert_eq!(control.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(snapshot(&world, &diagnostics, &storage), before);
        }
    }

    let last = counter.calls.get();
    assert!(last > 0);
    for panic in [false, true] {
        let mut world = World::new();
        let storage = TableStorage::default();
        let mut diagnostics = Vec::new();
        let before = snapshot(&world, &diagnostics, &storage);
        let budget = AdmissionBoundary {
            control: CompilerControl::new(CompilerProfile::default()),
            at: last,
            calls: Cell::new(0),
            panic,
        };
        if panic {
            assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    let _ =
                        world.register_module_in(&budget, "m", &module, &mut diagnostics, &storage);
                }))
                .is_err()
            );
        } else {
            assert_eq!(
                world.register_module_in(&budget, "m", &module, &mut diagnostics, &storage),
                Err(CompilerError::Cancelled)
            );
        }
        assert_eq!(budget.calls.get(), last);
        assert_eq!(snapshot(&world, &diagnostics, &storage), before);
    }
}
