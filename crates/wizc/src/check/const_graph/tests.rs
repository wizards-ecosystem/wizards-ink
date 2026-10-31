use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::{Arg, BinOp, ConstDef, Expr, ExprId, ExprKind, Item, Name, StrPart, UnOp};
use crate::check::types::ModuleId;
use crate::check::world::ValueDef;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

struct CancelAfter {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAfter {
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

#[derive(Clone, Copy)]
enum AdmissionStop {
    Cancel,
    Error,
    Panic,
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, AdmissionStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, AdmissionStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
        }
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
        self.control.work(work)?;
        self.admitted.borrow_mut().push(work);
        let next = self.seen.get() + 1;
        self.seen.set(next);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if next != target {
            return Ok(());
        }
        match stop {
            AdmissionStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            AdmissionStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            AdmissionStop::Panic => panic!("retirement admission {target}"),
        }
    }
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

fn expression(module: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(module.exprs.len() as u32);
    module.exprs.push(Expr {
        kind,
        span: Span::new(id.0, id.0 + 1),
    });
    id
}

fn named(text: &str) -> Name {
    Name {
        text: text.into(),
        span: Span::new(0, 1),
    }
}

fn constant(module: &mut ast::Module, text: &str, value: ExprId) {
    let start = module.items.len() as u32;
    module.items.push(Item::Const(ConstDef {
        docs: String::new(),
        name: named(text),
        ty: None,
        value,
        public: false,
        span: Span::new(start, start + 1),
    }));
}

fn registered(module: &ast::Module) -> (World, ModuleId) {
    let mut world = World::new();
    assert!(world.consts.is_empty());
    let mut diagnostics = Vec::new();
    let id = world.register_module("test", module, &mut diagnostics);
    assert_eq!(id.0 as usize, STD_MODULES);
    assert!(diagnostics.is_empty());
    (world, id)
}

fn checked(
    budget: &dyn Budget,
    world: &World,
    module: &ast::Module,
    table: &mut ModuleTables,
) -> Result<ConstGraph, CompilerError> {
    check(
        budget,
        world,
        &[("test".into(), module)],
        std::slice::from_mut(table),
        &[TableStorage::default()],
    )
}

#[test]
fn empty_and_literal_graphs_have_exact_refusal_boundaries() {
    for (count, work, storage) in [(0, 17, 64), (1, 56, 640), (3, 134, 1472)] {
        let mut module = ast::Module::default();
        for name in ["a", "b", "c"].into_iter().take(count) {
            let value = expression(
                &mut module,
                ExprKind::Int(crate::numeric::Exact::from_i64(1)),
            );
            constant(&mut module, name, value);
        }
        let (world, _) = registered(&module);
        for (work_limit, storage_limit, admitted) in [
            (work, storage, true),
            (work + 1, storage + 1, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let budget = limited(work_limit, storage_limit);
            let mut table = ModuleTables::default();
            let result = checked(&budget, &world, &module, &mut table);
            if admitted {
                let graph = result.unwrap();
                assert_eq!(
                    graph.order,
                    (0..count as u32).map(ConstId).collect::<Vec<_>>()
                );
                assert_eq!(graph.deps.len(), count);
                assert!(graph.deps.iter().all(Vec::is_empty));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert!(table.diagnostics.is_empty());
        }
    }
}

#[test]
fn collector_bills_full_name_keys_and_only_inspected_string_parts() {
    let mut module = ast::Module::default();
    let int = expression(
        &mut module,
        ExprKind::Int(crate::numeric::Exact::from_i64(1)),
    );
    constant(&mut module, "a", int);
    let (world, id) = registered(&module);
    for (kind, work, storage, expected) in [
        (
            ExprKind::Int(crate::numeric::Exact::from_i64(1)),
            10,
            160,
            vec![],
        ),
        (ExprKind::Name("a".into()), 14, 256, vec![ConstId(0)]),
        (ExprKind::Name("name".into()), 15, 160, vec![]),
        (ExprKind::Name("\u{e9}".into()), 13, 160, vec![]),
        (
            ExprKind::Str(vec![StrPart::Text("text".into())]),
            11,
            160,
            vec![],
        ),
    ] {
        let expr = expression(&mut module, kind);
        for (work_limit, storage_limit) in
            [(work, storage), (work - 1, storage), (work, storage - 1)]
        {
            let budget = limited(work_limit, storage_limit);
            let result = dependencies::collect(&budget, &world, id, &module, expr);
            if work_limit == work && storage_limit == storage {
                assert_eq!(result.unwrap(), expected);
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
}

#[test]
fn supported_expression_edges_preserve_order_and_duplicates() {
    let mut module = ast::Module::default();
    let a = expression(&mut module, ExprKind::Name("a".into()));
    let b = expression(&mut module, ExprKind::Name("b".into()));
    let c = expression(&mut module, ExprKind::Name("c".into()));
    for (name, value) in [("a", a), ("b", b), ("c", c)] {
        constant(&mut module, name, value);
    }
    let unary = expression(
        &mut module,
        ExprKind::Unary {
            op: UnOp::Neg,
            operand: a,
        },
    );
    let binary = expression(
        &mut module,
        ExprKind::Binary {
            op: BinOp::Add,
            lhs: b,
            rhs: c,
        },
    );
    let range = expression(
        &mut module,
        ExprKind::Range {
            start: c,
            end: a,
            inclusive: false,
        },
    );
    let list = expression(&mut module, ExprKind::List(vec![b, a]));
    let map = expression(&mut module, ExprKind::MapLit(vec![(a, b), (c, a)]));
    let argument = |value| Arg {
        label: None,
        value,
        by_ref: false,
        base: false,
    };
    let call = expression(
        &mut module,
        ExprKind::Call {
            callee: c,
            type_args: vec![],
            args: vec![argument(a), argument(b)],
        },
    );
    let method = expression(
        &mut module,
        ExprKind::MethodCall {
            base: b,
            name: named("c"),
            type_args: vec![],
            args: vec![argument(a), argument(c)],
            optional: false,
            access_span: None,
            open_paren_span: None,
        },
    );
    let string = expression(
        &mut module,
        ExprKind::Str(vec![
            StrPart::Hole {
                expr: a,
                source_text: "a".into(),
                format: None,
            },
            StrPart::Text("text".into()),
            StrPart::Hole {
                expr: c,
                source_text: "c".into(),
                format: None,
            },
        ]),
    );
    let ignored = expression(&mut module, ExprKind::Index { base: a, index: b });
    let root = expression(
        &mut module,
        ExprKind::Tuple(vec![
            unary, binary, range, list, map, call, method, string, ignored,
        ]),
    );
    let (world, id) = registered(&module);
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        dependencies::collect(&budget, &world, id, &module, root).unwrap(),
        [0, 1, 2, 2, 0, 1, 0, 0, 1, 2, 0, 2, 0, 1, 1, 0, 2, 0, 2].map(ConstId)
    );
}

#[test]
fn imported_fields_preserve_direct_resolution_and_base_fallback() {
    let mut module = ast::Module::default();
    let base = expression(&mut module, ExprKind::Name("dep".into()));
    constant(&mut module, "dep", base);
    let (mut world, id) = registered(&module);
    let mut imported = ast::Module::default();
    let value = expression(
        &mut imported,
        ExprKind::Int(crate::numeric::Exact::from_i64(1)),
    );
    constant(&mut imported, "item", value);
    let imported_id = world.register_module("imported", &imported, &mut vec![]);
    world.modules[id.0 as usize]
        .imports
        .insert("dep".into(), imported_id);
    world.modules[imported_id.0 as usize].values.insert(
        "function".into(),
        ValueDef::Fns(crate::check::world::FunctionSet::new()),
    );
    for (name, optional, expected, work, storage) in [
        ("item", false, ConstId(1), 22, 256),
        ("missing", false, ConstId(0), 34, 320),
        ("function", false, ConstId(0), 35, 320),
        ("item", true, ConstId(0), 21, 320),
    ] {
        let expr = expression(
            &mut module,
            ExprKind::Field {
                base,
                name: named(name),
                optional,
            },
        );
        let budget = limited(work, storage);
        assert_eq!(
            dependencies::collect(&budget, &world, id, &module, expr).unwrap(),
            [expected]
        );
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
    world.modules[id.0 as usize].imports.clear();
    let expr = expression(
        &mut module,
        ExprKind::Field {
            base,
            name: named("item"),
            optional: false,
        },
    );
    assert_eq!(
        dependencies::collect(&limited(26, 320), &world, id, &module, expr).unwrap(),
        [ConstId(0)]
    );
}

#[test]
fn three_node_graph_keeps_dependency_and_backedge_diagnostic_order() {
    for cyclic in [false, true] {
        let mut module = ast::Module::default();
        let a = expression(&mut module, ExprKind::Name("a".into()));
        let b = expression(&mut module, ExprKind::Name("b".into()));
        let c = expression(&mut module, ExprKind::Name("c".into()));
        let first = expression(&mut module, ExprKind::Tuple(vec![b, b, c]));
        let last = expression(
            &mut module,
            if cyclic {
                ExprKind::Tuple(vec![a, b])
            } else {
                ExprKind::Int(crate::numeric::Exact::from_i64(1))
            },
        );
        constant(&mut module, "a", first);
        constant(&mut module, "b", c);
        constant(&mut module, "c", last);
        let (world, _) = registered(&module);
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut table = ModuleTables::default();
        let graph = checked(&budget, &world, &module, &mut table).unwrap();
        assert_eq!(graph.deps[0], [ConstId(1), ConstId(1), ConstId(2)]);
        assert_eq!(graph.deps[1], [ConstId(2)]);
        assert_eq!(
            graph.deps[2],
            if cyclic {
                vec![ConstId(0), ConstId(1)]
            } else {
                vec![]
            }
        );
        assert_eq!(graph.order, [ConstId(2), ConstId(1), ConstId(0)]);
        let expected = if cyclic {
            vec![
                crate::diagnostics::Diagnostic::error(
                    "const-cycle",
                    Span::new(0, 1),
                    "`a` depends on itself through other constants",
                ),
                crate::diagnostics::Diagnostic::error(
                    "const-cycle",
                    Span::new(1, 2),
                    "`b` depends on itself through other constants",
                ),
            ]
        } else {
            vec![]
        };
        assert_eq!(table.diagnostics, expected);
        assert_eq!(budget.usage().diagnostics, if cyclic { 2 } else { 0 });
    }
}

#[test]
fn self_cycle_diagnostic_has_exact_admission_and_append_boundaries() {
    let mut module = ast::Module::default();
    let value = expression(&mut module, ExprKind::Name("a".into()));
    constant(&mut module, "a", value);
    let (world, _) = registered(&module);
    for (work, storage, diagnostics, admitted) in [
        (119, 877, 1, true),
        (118, 877, 1, false),
        (119, 876, 1, false),
        (119, 877, 0, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut table = ModuleTables::default();
        let result = checked(&budget, &world, &module, &mut table);
        if admitted {
            assert_eq!(result.unwrap().order, [ConstId(0)]);
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 119,
                    storage: 877,
                    diagnostics: 1,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        if storage < 877 || diagnostics == 0 {
            assert!(table.diagnostics.is_empty());
        }
    }
}

#[test]
fn every_owner_is_admitted_before_failure_cancellation_or_panic() {
    let mut module = ast::Module::default();
    let value = expression(&mut module, ExprKind::Name("a".into()));
    constant(&mut module, "a", value);
    let (world, _) = registered(&module);

    let success = AdmissionBudget::new(None);
    let mut table = ModuleTables::default();
    let graph = checked(&success, &world, &module, &mut table).unwrap();
    assert_eq!(
        success.admitted.borrow().as_slice(),
        &[1_u64, 1, 1, 1, 1, 5, 1, 1, 3, 1, 4, 1]
    );
    assert_eq!(success.control.usage().work, 119);
    let oracle = CompilerControl::new(CompilerProfile::default());
    assert_eq!(graph.retirement_work_in(&oracle).unwrap(), 6);
    assert_eq!(oracle.usage().work, 6);
    assert_eq!(table.diagnostics.len(), 1);
    let diagnostic_oracle = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        table.diagnostics[0]
            .retirement_work_in(&diagnostic_oracle)
            .unwrap(),
        4
    );
    assert_eq!(diagnostic_oracle.usage().work, 4);

    for target in 1..=12 {
        for stop in [AdmissionStop::Error, AdmissionStop::Cancel] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut table = ModuleTables::default();
            let result = checked(&budget, &world, &module, &mut table);
            match stop {
                AdmissionStop::Error => {
                    assert!(matches!(result, Err(CompilerError::Invalidated)))
                }
                AdmissionStop::Cancel => {
                    assert!(matches!(result, Err(CompilerError::Cancelled)))
                }
                AdmissionStop::Panic => unreachable!(),
            }
            assert_eq!(budget.seen.get(), target);
            assert_eq!(table.diagnostics.len(), if target == 12 { 1 } else { 0 });
        }

        let budget = AdmissionBudget::new(Some((target, AdmissionStop::Panic)));
        let mut table = ModuleTables::default();
        let result = catch_unwind(AssertUnwindSafe(|| {
            checked(&budget, &world, &module, &mut table)
        }));
        assert!(result.is_err());
        assert_eq!(budget.seen.get(), target);
        assert_eq!(table.diagnostics.len(), if target == 12 { 1 } else { 0 });
    }
}

#[test]
fn cancellation_keeps_graph_unpublished_and_stop_cleanup_nonrejecting() {
    let module = ast::Module::default();
    let (world, _) = registered(&module);
    let mut table = ModuleTables::default();
    let initial = limited(17, 64);
    assert!(initial.cancel_handle().cancel());
    assert!(matches!(
        checked(&initial, &world, &module, &mut table),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(initial.usage(), CompilerUsage::default());
    let late = CancelAfter {
        control: limited(17, 64),
        work: 17,
    };
    assert!(matches!(
        checked(&late, &world, &module, &mut table),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(
        late.control.usage(),
        CompilerUsage {
            work: 17,
            storage: 64,
            ..CompilerUsage::default()
        }
    );
    assert!(table.diagnostics.is_empty());
}
