use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
};

const NESTED_FIXTURE_WORK: u64 = 1_821 + 2 * (1 + 1 + 2) + 6;
const NESTED_FIXTURE_STORAGE: u64 = 15_272 + 2 * 64 + 6 * 64;
const NESTED_FIXTURE_DIAGNOSTICS: u64 = 2;

#[derive(Clone, PartialEq, Debug)]
struct LinearSnapshot {
    diagnostics: Vec<Diagnostic>,
    linear_temps: HashMap<ExprId, u32>,
    drops: Drops,
    unwind_drops: Drops,
    pre_call_drops: CallDrops,
    writeback_drops: WritebackDrops,
    bodies: HashMap<ExprId, crate::check::BodyInfo>,
}

impl LinearSnapshot {
    fn of(tables: &ModuleTables) -> Self {
        Self {
            diagnostics: tables.diagnostics.clone(),
            linear_temps: tables.linear_temps.clone(),
            drops: tables.drops.clone(),
            unwind_drops: tables.unwind_drops.clone(),
            pre_call_drops: tables.pre_call_drops.clone(),
            writeback_drops: tables.writeback_drops.clone(),
            bodies: tables.bodies.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum InjectedStop {
    Error,
    Cancel,
    Panic,
}

struct PollBudget {
    control: CompilerControl,
    target: Cell<Option<(usize, InjectedStop)>>,
    polls: Cell<usize>,
}

impl PollBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            polls: Cell::new(0),
        }
    }

    fn reset(&self) {
        self.target.set(None);
        self.polls.set(0);
    }

    fn stop_at(&self, target: usize, stop: InjectedStop) {
        self.polls.set(0);
        self.target.set(Some((target, stop)));
    }
}

impl Budget for PollBudget {
    fn charge(&self, usage: CompilerUsage) -> std::result::Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> std::result::Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        let Some((target, stop)) = self.target.get() else {
            return self.control.poll();
        };
        if poll != target {
            return self.control.poll();
        }
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected linear poll {target}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    seen: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
}

impl AdmissionBudget {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            seen: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
        }
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> std::result::Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> std::result::Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> std::result::Result<(), CompilerError> {
        self.control.work(work)?;
        self.admitted.borrow_mut().push(work);
        let seen = self.seen.get() + 1;
        self.seen.set(seen);
        let Some((target, stop)) = self.target else {
            return Ok(());
        };
        if seen != target {
            return Ok(());
        }
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                Ok(())
            }
            InjectedStop::Panic => panic!("injected linear admission {target}"),
        }
    }
}

fn consuming_slice_fixture(budget: &dyn Budget) -> Result<()> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut tables = ModuleTables::default();
    let base = push(&mut ast, ExprKind::Name("items".into()));
    let start = push(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let end = push(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(2)));
    let index = push(
        &mut ast,
        ExprKind::Range {
            start,
            end,
            inclusive: false,
        },
    );
    let slice = push(&mut ast, ExprKind::Index { base, index });
    let ty = Ty::List(Box::new(Ty::Param(0)));
    tables.name_res.insert(base, NameRes::Local(0));
    tables.linear_exprs.insert(base, ty.clone());
    tables.linear_exprs.insert(slice, ty.clone());
    tables
        .index_kind
        .insert(slice, crate::check::IndexKind::ListSlice);
    let mut output = ModuleOutput::new(budget)?;
    let body_index = output.temps.start_body(budget, slice)?;
    output
        .temps
        .insert(budget, body_index, base, 1, ty.clone())?;
    output
        .temps
        .insert(budget, body_index, slice, 2, ty.clone())?;
    {
        let mut walk = Walk::new(
            budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            &ast,
            &tables,
            &mut output,
        )?;
        walk.open_block()?;
        walk.declare(0, ast.expr(base).span, &ty)?;
        let flow = walk.expr(slice)?;
        walk.leave_block(flow, Span::new(200_000, 200_001), Some(slice))?;
        walk.finish()?;
    }
    let span = ast.expr(slice).span;
    assert_eq!(
        output.unwind_drops.values[&span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(
        output.drops.values[&span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [1]
    );
    output.diagnostics.finish().finish_in(budget, Ok(()))?;
    let work = retire::record(
        budget,
        [
            &output.temps as &dyn Retirement,
            &output.drops,
            &output.unwind_drops,
            &output.pre_call_drops,
            &output.writeback_drops,
        ],
    )?;
    budget.work(work)?;
    drop((
        output.temps,
        output.drops,
        output.unwind_drops,
        output.pre_call_drops,
        output.writeback_drops,
    ));
    budget.poll()
}

fn tuple_delivery_fixture(budget: &dyn Budget) -> Result<()> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut tables = ModuleTables::default();
    let first = push(&mut ast, ExprKind::Name("first".into()));
    let second = push(&mut ast, ExprKind::Name("second".into()));
    let value = push(&mut ast, ExprKind::Name("rhs".into()));
    let values = push(&mut ast, ExprKind::Name("values".into()));
    let index = push(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(4)));
    let indexed = push(
        &mut ast,
        ExprKind::Index {
            base: values,
            index,
        },
    );
    let inner = push(&mut ast, ExprKind::Tuple(vec![indexed, second]));
    let target = push(&mut ast, ExprKind::Tuple(vec![first, inner]));
    let span = Span::new(200_000, 200_001);
    let body = push(
        &mut ast,
        ExprKind::Block(ast::Block {
            stmts: vec![ast::Stmt {
                kind: StmtKind::Assign {
                    target,
                    value,
                    op: None,
                },
                span,
            }],
            tail: None,
        }),
    );
    let component = Ty::Param(0);
    let tuple = Ty::Tuple(vec![
        component.clone(),
        Ty::Tuple(vec![Ty::Int, component.clone()]),
    ]);
    for (expr, slot) in [(first, 0), (second, 1), (value, 2), (values, 4)] {
        tables.name_res.insert(expr, NameRes::Local(slot));
    }
    tables.linear_exprs.insert(first, component.clone());
    tables.linear_exprs.insert(second, component.clone());
    tables.linear_exprs.insert(value, tuple.clone());
    let mut output = ModuleOutput::new(budget)?;
    let body_index = output.temps.start_body(budget, body)?;
    output
        .temps
        .insert(budget, body_index, value, 3, tuple.clone())?;
    {
        let mut walk = Walk::new(
            budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            &ast,
            &tables,
            &mut output,
        )?;
        walk.open_block()?;
        for slot in 0..2 {
            walk.declare(slot, span, &component)?;
            let moved = Ownership::moved(budget, span)?;
            walk.state
                .get_mut(budget, slot)?
                .unwrap()
                .replace_ownership(budget, moved)?;
        }
        walk.declare(2, span, &tuple)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, ast.expr(body).span, Some(body))?;
        walk.finish()?;
    }
    assert_eq!(
        output.drops.values[&span][0].moved,
        [vec![0], vec![1, 0], vec![1, 1]]
    );
    assert_eq!(
        output.unwind_drops.values[&ast.expr(indexed).span][0].moved,
        [vec![0]]
    );
    output.diagnostics.finish().finish_in(budget, Ok(()))?;
    let work = retire::record(
        budget,
        [
            &output.temps as &dyn Retirement,
            &output.drops,
            &output.unwind_drops,
            &output.pre_call_drops,
            &output.writeback_drops,
        ],
    )?;
    budget.work(work)?;
    drop((
        output.temps,
        output.drops,
        output.unwind_drops,
        output.pre_call_drops,
        output.writeback_drops,
    ));
    budget.poll()
}

fn resource_ancestor_source(statement: &str) -> String {
    format!(
        r#"
resource Marker {{ value: Int }}
resource Parent {{ child: Marker, count: Int, text: String, ints: List<Int>, children: List<Marker> }}
struct Envelope<T> {{ payload: T }}
struct Pair {{ first: Marker, second: Marker }}
fn close(value: Marker) {{ match value {{ Marker(value: _) => {{}} }} }}
fn close(value: Parent) {{
    match value {{ Parent(child: child, count: _, text: _, ints: _, children: children) => {{
        close(child)
        for child in children {{ close(child) }}
    }} }}
}}
fn make() -> Parent {{ Parent(child: Marker(value: 1), count: 1, text: "old", ints: [1], children: []) }}
fn borrow(value: inout Marker) {{}}
fn borrow_parent(value: inout Parent) {{}}
fn update(value: inout Int) {{ value += 1 }}
fn update_text(value: inout String) {{ value = "new" }}
fn main() {{
    var parent = make()
    var envelope = Envelope(payload: make())
    var parents = [make()]
    var pair = Pair(first: Marker(value: 2), second: Marker(value: 3))
    {statement}
}}
"#
    )
}

fn push(ast: &mut ast::Module, kind: ExprKind) -> ExprId {
    let id = ExprId(ast.exprs.len() as u32);
    ast.exprs.push(ast::Expr {
        kind,
        span: Span::new(100_000 + id.0 * 2, 100_001 + id.0 * 2),
    });
    id
}

fn mixed_shape(depth: usize) -> (ast::Module, ExprId) {
    let mut ast = ast::Module::default();
    let condition = push(&mut ast, ExprKind::Bool(false));
    let mut body = push(&mut ast, ExprKind::Tuple(Vec::new()));
    let pattern = ast::PatId(0);
    ast.pats.push(ast::Pat {
        kind: ast::PatKind::Wildcard(Vec::new()),
        span: Span::new(0, 1),
    });
    for level in 0..depth {
        body = match level % 5 {
            0 => push(
                &mut ast,
                ExprKind::If {
                    cond: condition,
                    then_branch: body,
                    else_branch: None,
                },
            ),
            1 => push(
                &mut ast,
                ExprKind::Match {
                    scrutinee: condition,
                    arms: vec![ast::MatchArm {
                        pat: pattern,
                        guard: Some(condition),
                        body,
                    }],
                    source: ast::MatchSource::Match,
                },
            ),
            2 => push(
                &mut ast,
                ExprKind::Block(ast::Block {
                    stmts: vec![ast::Stmt {
                        kind: StmtKind::Loop(ast::LoopKind::While { condition, body }),
                        span: Span::new(0, 1),
                    }],
                    tail: None,
                }),
            ),
            3 => {
                let callee = push(
                    &mut ast,
                    ExprKind::Closure {
                        params: Vec::new(),
                        ret: None,
                        body,
                    },
                );
                push(
                    &mut ast,
                    ExprKind::Call {
                        callee,
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                )
            }
            _ => push(
                &mut ast,
                ExprKind::Scope {
                    body,
                    deterministic: false,
                },
            ),
        };
    }
    (ast, body)
}

fn function_plans(
    world: &World,
    ast: &ast::Module,
    tables: &ModuleTables,
    function: FnId,
) -> (Drops, Drops) {
    let budget = CompilerControl::new(CompilerProfile::default());
    let body = world.fn_info(function).body;
    let mut output = ModuleOutput::new(&budget).unwrap();
    {
        let mut walk = Walk::new(
            &budget,
            world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            ast,
            tables,
            &mut output,
        )
        .unwrap();
        walk.enter_fn(function).unwrap();
        let flow = walk.expr(body).unwrap();
        walk.leave_block(flow, ast.expr(body).span, Some(body))
            .unwrap();
        walk.finish().unwrap();
    }
    assert!(
        output.diagnostics.as_slice().is_empty(),
        "{:?}",
        output.diagnostics.as_slice()
    );
    let mut published = publish_single_output(&budget, output);
    (
        std::mem::take(&mut published.drops),
        std::mem::take(&mut published.unwind_drops),
    )
}

fn publish_single_output(budget: &dyn Budget, output: ModuleOutput) -> ModuleTables {
    let mut outputs = owned_vec(budget).unwrap();
    let mut capacity = 0;
    reserve_vec(budget, &mut outputs, &mut capacity, 1).unwrap();
    budget.work(1).unwrap();
    budget.nodes(1).unwrap();
    outputs.push(output);
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    publish(budget, &mut tables, &storage, outputs).unwrap();
    tables.into_iter().next().unwrap()
}

fn limited(work: u64, storage: u64, diagnostics: u64) -> CompilerControl {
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

fn body_key(module: usize) -> ExprId {
    ExprId(100 + module as u32)
}

fn temp_key(module: usize) -> ExprId {
    ExprId(200 + module as u32)
}

fn drop_key(module: usize) -> Span {
    Span::new(300 + module as u32 * 2, 301 + module as u32 * 2)
}

fn unwind_key(module: usize) -> Span {
    Span::new(400 + module as u32 * 2, 401 + module as u32 * 2)
}

fn pre_call_key(module: usize) -> ExprId {
    ExprId(500 + module as u32)
}

fn nested_body_key(module: usize, body: usize) -> ExprId {
    ExprId(1_000 + module as u32 * 10 + body as u32)
}

fn nested_temp_key(module: usize, body: usize, slot: usize) -> ExprId {
    ExprId(2_000 + module as u32 * 100 + body as u32 * 10 + slot as u32)
}

fn nested_span(base: u32, module: usize, entry: usize) -> Span {
    let start = base + module as u32 * 100 + entry as u32 * 2;
    Span::new(start, start + 1)
}

fn fixture_tables(count: usize) -> Vec<ModuleTables> {
    (0..count)
        .map(|module| {
            let mut tables = ModuleTables::default();
            tables.diagnostics.push(Diagnostic::error(
                "existing",
                Span::new(module as u32, module as u32 + 1),
                "existing",
            ));
            tables.linear_temps.insert(ExprId(10_000), 77);
            tables.drops.insert(Span::new(10_001, 10_002), Vec::new());
            tables
                .unwind_drops
                .insert(Span::new(10_003, 10_004), Vec::new());
            tables.pre_call_drops.insert(ExprId(10_005), Vec::new());
            tables.bodies.insert(
                body_key(module),
                crate::check::BodyInfo {
                    slots: 1,
                    slot_tys: vec![Ty::Bool],
                    ..crate::check::BodyInfo::default()
                },
            );
            tables
        })
        .collect()
}

fn fixture_storage(count: usize) -> Vec<TableStorage> {
    (0..count).map(|_| TableStorage::default()).collect()
}

fn staged_drop_list(budget: &dyn Budget, slot: u32) -> Result<storage::DropList> {
    let mut drops = empty_drop_list(budget)?;
    let moved = empty_path_list(budget)?;
    let ty = Ty::Int.copy_in(budget)?;
    let drop = admit(budget, 1, || Drop { slot, moved, ty })?;
    push_drop(budget, &mut drops, drop)?;
    Ok(drops)
}

fn staged_module(budget: &dyn Budget, module: usize) -> Result<ModuleOutput> {
    let mut output = ModuleOutput::new(budget)?;
    let body = output.temps.start_body(budget, body_key(module))?;
    output
        .temps
        .insert(budget, body, temp_key(module), 1, Ty::Int.copy_in(budget)?)?;
    output
        .drops
        .set(budget, drop_key(module), staged_drop_list(budget, 10)?)?;
    output
        .unwind_drops
        .set(budget, unwind_key(module), staged_drop_list(budget, 11)?)?;
    output
        .pre_call_drops
        .set(budget, pre_call_key(module), staged_drop_list(budget, 12)?)?;
    let diagnostic = retire::prepare_diagnostic(
        budget,
        Severity::Error,
        "linear-fixture",
        Span::new(600 + module as u32, 601 + module as u32),
    )?
    .create(format_args!("linear fixture {module}"))?;
    output.diagnostics.push(budget, diagnostic)?;
    Ok(output)
}

fn staged_outputs(budget: &dyn Budget, count: usize) -> Result<Vec<ModuleOutput>> {
    let mut output = owned_vec(budget)?;
    let mut capacity = 0;
    reserve_vec(budget, &mut output, &mut capacity, count)?;
    for module in 0..count {
        budget.work(1)?;
        budget.nodes(1)?;
        output.push(staged_module(budget, module)?);
    }
    Ok(output)
}

fn add_nested_body_targets(tables: &mut [ModuleTables]) {
    for (module, tables) in tables.iter_mut().enumerate() {
        for body in 0..3 {
            tables.bodies.insert(
                nested_body_key(module, body),
                crate::check::BodyInfo {
                    slots: 1,
                    slot_tys: vec![Ty::Bool],
                    ..crate::check::BodyInfo::default()
                },
            );
        }
    }
}

fn staged_nested_module(budget: &dyn Budget, module: usize) -> Result<ModuleOutput> {
    let mut output = ModuleOutput::new(budget)?;
    for body in 0..3 {
        let patch = output
            .temps
            .start_body(budget, nested_body_key(module, body))?;
        for slot in 0..4 {
            output.temps.insert(
                budget,
                patch,
                nested_temp_key(module, body, slot),
                1 + body as u32 * 4 + slot as u32,
                Ty::Int.copy_in(budget)?,
            )?;
        }
    }
    for entry in 0..3 {
        output.drops.set(
            budget,
            nested_span(3_000, module, entry),
            staged_drop_list(budget, 20 + entry as u32)?,
        )?;
        output.unwind_drops.set(
            budget,
            nested_span(4_000, module, entry),
            staged_drop_list(budget, 30 + entry as u32)?,
        )?;
        output.pre_call_drops.set(
            budget,
            ExprId(5_000 + module as u32 * 10 + entry as u32),
            staged_drop_list(budget, 40 + entry as u32)?,
        )?;
    }
    let diagnostic = retire::prepare_diagnostic(
        budget,
        Severity::Error,
        "nested-linear-fixture",
        nested_span(6_000, module, 0),
    )?
    .create(format_args!("nested linear fixture {module}"))?;
    output.diagnostics.push(budget, diagnostic)?;
    Ok(output)
}

fn run_nested_fixture(
    budget: &dyn Budget,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<()> {
    let mut output = owned_vec(budget)?;
    let mut capacity = 0;
    reserve_vec(budget, &mut output, &mut capacity, tables.len())?;
    for module in 0..tables.len() {
        budget.work(1)?;
        budget.nodes(1)?;
        output.push(staged_nested_module(budget, module)?);
    }
    publish(budget, tables, storage, output)
}

fn assert_nested_published(tables: &[ModuleTables]) {
    for (module, tables) in tables.iter().enumerate() {
        assert_eq!(tables.diagnostics.len(), 2);
        for body in 0..3 {
            let body_info = &tables.bodies[&nested_body_key(module, body)];
            assert_eq!(body_info.slots, 5);
            assert_eq!(body_info.slot_tys.len(), 5);
            assert!(matches!(body_info.slot_tys.first(), Some(Ty::Bool)));
            assert!(body_info.slot_tys[1..].iter().all(|ty| *ty == Ty::Int));
            for slot in 0..4 {
                assert_eq!(
                    tables.linear_temps[&nested_temp_key(module, body, slot)],
                    1 + body as u32 * 4 + slot as u32
                );
            }
        }
        for entry in 0..3 {
            assert_eq!(
                tables.drops[&nested_span(3_000, module, entry)][0].slot,
                20 + entry as u32
            );
            assert_eq!(
                tables.unwind_drops[&nested_span(4_000, module, entry)][0].slot,
                30 + entry as u32
            );
            assert_eq!(
                tables.pre_call_drops[&ExprId(5_000 + module as u32 * 10 + entry as u32)][0].slot,
                40 + entry as u32
            );
        }
    }
}

fn run_fixture(
    budget: &dyn Budget,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<()> {
    let output = staged_outputs(budget, tables.len())?;
    publish(budget, tables, storage, output)
}

fn run_walker_and_merge_fixture(
    budget: &dyn Budget,
    ast: &ast::Module,
    body: ExprId,
    tables: &mut [ModuleTables],
    storage: &[TableStorage],
) -> Result<()> {
    let ty = Ty::Int;
    let (left, right) = merge_states(budget, &ty, 8)?;
    merge(budget, left, right)?.finish(budget)?;

    let world = World::new();
    let mut module = ModuleOutput::new(budget)?;
    {
        let mut walk = Walk::new(
            budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            ast,
            &tables[0],
            &mut module,
        )?;
        walk.open_block()?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, ast.expr(body).span, None)?;
        walk.finish()?;
    }
    let mut output = owned_vec(budget)?;
    let mut capacity = 0;
    reserve_vec(budget, &mut output, &mut capacity, 1)?;
    budget.work(1)?;
    budget.nodes(1)?;
    output.push(module);
    publish(budget, tables, storage, output)
}

fn snapshots(tables: &[ModuleTables]) -> Vec<LinearSnapshot> {
    tables.iter().map(LinearSnapshot::of).collect()
}

fn assert_storage_settled(storage: &[TableStorage], diagnostic_capacity: u64) {
    for storage in storage {
        assert!(storage.settled());
        assert_eq!(storage.diagnostic_capacity(), diagnostic_capacity);
    }
}

fn assert_published(tables: &[ModuleTables]) {
    for (module, tables) in tables.iter().enumerate() {
        assert_eq!(tables.diagnostics.len(), 2);
        assert_eq!(tables.linear_temps[&temp_key(module)], 1);
        assert_eq!(tables.drops[&drop_key(module)][0].slot, 10);
        assert_eq!(tables.unwind_drops[&unwind_key(module)][0].slot, 11);
        assert_eq!(tables.pre_call_drops[&pre_call_key(module)][0].slot, 12);
        let body = &tables.bodies[&body_key(module)];
        assert_eq!(body.slots, 2);
        assert!(matches!(body.slot_tys.as_slice(), [Ty::Bool, Ty::Int]));
    }
}

fn assert_injected_stop(stop: InjectedStop, run: impl FnOnce() -> Result<()>) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}

fn merge_states<'ty>(
    budget: &dyn Budget,
    ty: &'ty Ty,
    count: u32,
) -> Result<(State<'ty>, State<'ty>)> {
    let mut left = State::new(budget)?;
    let mut right = State::new(budget)?;
    for slot in 0..count {
        budget.work(1)?;
        let name = Span::new(slot * 2, slot * 2 + 1);
        let left_status = Status::new(budget, name, ty, Ownership::live(budget)?)?;
        left.insert(budget, slot, left_status)?;
        let ownership = if slot + 1 == count {
            Ownership::moved(budget, name)?
        } else {
            Ownership::live(budget)?
        };
        let right_status = Status::new(budget, name, ty, ownership)?;
        right.insert(budget, slot, right_status)?;
    }
    Ok((left, right))
}

fn writeback_fixture(budget: &dyn Budget, partial: bool) -> Result<ModuleOutput> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut tables = ModuleTables::default();
    let mut names = Vec::new();
    for slot in 0..5 {
        let expr = push(&mut ast, ExprKind::Name(format!("owner{slot}")));
        tables.name_res.insert(expr, NameRes::Local(slot));
        if slot != 0 {
            tables.linear_exprs.insert(expr, Ty::Int);
        }
        names.push(expr);
    }
    let first = if partial {
        let field = push(
            &mut ast,
            ExprKind::Field {
                base: names[1],
                name: ast::Name {
                    text: "first".into(),
                    span: Span::new(10, 11),
                },
                optional: false,
            },
        );
        tables.field_res.insert(field, 0);
        tables.linear_exprs.insert(field, Ty::Int);
        field
    } else {
        names[1]
    };
    let scalar = if partial {
        let expr = push(
            &mut ast,
            ExprKind::Field {
                base: names[1],
                name: ast::Name {
                    text: "scalar".into(),
                    span: Span::new(12, 13),
                },
                optional: false,
            },
        );
        tables.field_res.insert(expr, 2);
        expr
    } else {
        let expr = push(&mut ast, ExprKind::Name("scalar".into()));
        tables.name_res.insert(expr, NameRes::Local(10));
        expr
    };
    let call = push(
        &mut ast,
        ExprKind::Call {
            callee: names[4],
            type_args: Vec::new(),
            args: [names[2], first, scalar, names[3]]
                .into_iter()
                .map(|value| ast::Arg {
                    label: None,
                    value,
                    is_ref: true,
                    is_base: false,
                })
                .collect(),
        },
    );
    tables.call_res.insert(
        call,
        crate::check::CallRes {
            inout_sources: (0..4)
                .map(|param| crate::check::InoutSource {
                    param,
                    mode: crate::check::InoutMode::Move,
                    ty: Ty::Int,
                })
                .collect(),
            target: CallTarget::Value,
            args: [2, 1, 0, 3]
                .into_iter()
                .map(crate::check::ArgSource::Given)
                .collect(),
        },
    );
    let mut output = ModuleOutput::new(budget)?;
    let ty = Ty::Int;
    let partial_ty = Ty::Tuple(vec![Ty::Param(0), Ty::Param(0), Ty::Int]);
    {
        let mut walk = Walk::new(
            budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            &ast,
            &tables,
            &mut output,
        )?;
        walk.open_block()?;
        for slot in 0..5 {
            walk.declare(
                slot,
                Span::new(slot, slot + 1),
                if partial && slot == 1 {
                    &partial_ty
                } else {
                    &ty
                },
            )?;
        }
        let borrowed = Ownership::borrowed(budget)?;
        walk.state
            .get_mut(budget, 3)?
            .unwrap()
            .replace_ownership(budget, borrowed)?;
        let transferred = Ownership::moved(budget, Span::new(20, 21))?;
        walk.state
            .get_mut(budget, 4)?
            .unwrap()
            .replace_ownership(budget, transferred)?;
        if partial {
            let mut path = Path::new(budget)?;
            path.push(budget, 1)?;
            let Ownership::Live { moved } = &mut walk.state.get_mut(budget, 1)?.unwrap().ownership
            else {
                unreachable!()
            };
            moved.insert(budget, path, Span::new(22, 23))?;
        }
        walk.record_writebacks(call)?;
        assert!(matches!(
            walk.state.get(budget, 1)?.unwrap().ownership,
            Ownership::Live { .. }
        ));
        assert!(matches!(
            walk.state.get(budget, 3)?.unwrap().ownership,
            Ownership::Borrowed
        ));
        walk.leave_block(Flow::Normal, Span::new(30, 31), None)?;
        walk.finish()?;
    }
    Ok(output)
}

fn published_writeback_fixture(budget: &dyn Budget, partial: bool) -> Result<ModuleTables> {
    let module = writeback_fixture(budget, partial)?;
    let mut output = owned_vec(budget)?;
    let mut capacity = 0;
    reserve_vec(budget, &mut output, &mut capacity, 1)?;
    budget.work(1)?;
    budget.nodes(1)?;
    output.push(module);
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    publish(budget, &mut tables, &storage, output)?;
    assert!(storage[0].settled());
    Ok(tables.into_iter().next().unwrap())
}

fn spawn_errors(source: &str) -> Vec<(String, String)> {
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    assert!(module.syntax_diagnostics().is_empty(), "{source}");
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    checked.module_tables()[0]
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| (diagnostic.code.to_string(), diagnostic.message.clone()))
        .collect()
}

#[test]
fn consuming_cursor_has_separate_exhaustion_and_jump_cleanup() {
    for body in [
        "close(token)",
        "continue",
        "break",
        "return",
        "panic(\"stop\")",
    ] {
        let source = format!(
            "resource Token {{ n: Int }}\n\
             fn close(token: Token) {{ match token {{ Token(n: _) => {{}} }} }}\n\
             fn main() {{\nlet outer = Token(n: 0)\n\
             for token in [Token(n: 1), Token(n: 2)] {{ {body} }}\n}}\n"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors(), "{:?}", checked.module_tables());
        let ast = modules[0].ast();
        let tables = &checked.module_tables()[0];
        let statement = ast
            .exprs
            .iter()
            .filter_map(|expr| match &expr.kind {
                ExprKind::Block(block) => Some(&block.stmts),
                _ => None,
            })
            .flatten()
            .find(|statement| matches!(statement.kind, StmtKind::Loop(_)))
            .unwrap();
        let StmtKind::Loop(ast::LoopKind::Iter { iterable, .. }) = statement.kind else {
            unreachable!()
        };
        let cursor = tables.iter_slots[&iterable];
        assert_eq!(tables.drops[&statement.span].len(), 1, "{body}");
        let drop = &tables.drops[&statement.span][0];
        assert_eq!(drop.slot, cursor, "{body}");
        assert!(drop.moved.is_empty());
        let unwind = &tables.unwind_drops[&statement.span];
        assert_eq!(unwind.len(), 1, "{body}");
        assert_ne!(unwind[0].slot, cursor, "{body}");
        for expression in &ast.exprs {
            if matches!(expression.kind, ExprKind::Break | ExprKind::Return(_)) {
                assert_eq!(
                    tables.drops[&expression.span]
                        .iter()
                        .filter(|drop| drop.slot == cursor)
                        .count(),
                    1,
                    "{body}"
                );
            }
        }
    }
}

#[test]
fn consuming_cursor_cleanup_observes_every_stop() {
    let source = "resource Token { n: Int }\n\
        fn close(token: Token) { match token { Token(n: _) => {} } }\n\
        fn main() { for token in [Token(n: 1)] { close(token) } }\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    );
    let body = checked.world.fn_info(function).body;
    let before = LinearSnapshot::of(&checked.module_tables[0]);
    let exercise = |budget: &dyn Budget| {
        let mut output = ModuleOutput::new(budget)?;
        let mut walk = Walk::new(
            budget,
            &checked.world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            modules[0].ast(),
            &checked.module_tables[0],
            &mut output,
        )?;
        walk.enter_fn(function)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, modules[0].ast().expr(body).span, Some(body))?;
        walk.finish()?;
        assert!(output.diagnostics.as_slice().is_empty());
        for (span, drops) in &output.drops.values {
            assert_eq!(
                drops.iter().collect::<Vec<_>>(),
                checked.module_tables[0].drops[span]
                    .iter()
                    .collect::<Vec<_>>()
            );
        }
        retire::finish(budget, output, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        assert_eq!(
            exercise(&limited(work, storage, usage.diagnostics)).is_ok(),
            success
        );
    }
    let admissions = AdmissionBudget::new(None);
    exercise(&admissions).unwrap();
    for at in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((at, stop)));
            assert_injected_stop(stop, || exercise(&budget));
            assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
        }
    }
    let polls = PollBudget::new();
    exercise(&polls).unwrap();
    for at in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(at, stop);
            assert_injected_stop(stop, || exercise(&budget));
            assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
        }
    }
}

#[test]
fn consuming_list_slice_keeps_base_until_operation_and_disposes_residue() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) { match token { Token(n: _) => {} } }
fn main() {
    let items = [Token(n: 1), Token(n: 2), Token(n: 3)]
    let selected = items[1..2]
}
"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let ast = modules[0].ast();
    let tables = &checked.module_tables()[0];
    let (expr, base) = ast
        .exprs
        .iter()
        .enumerate()
        .find_map(|(id, expr)| match expr.kind {
            ExprKind::Index { base, .. }
                if tables.index_kind.get(&ExprId(id.try_into().unwrap()))
                    == Some(&crate::check::IndexKind::ListSlice) =>
            {
                Some((ExprId(id.try_into().unwrap()), base))
            }
            _ => None,
        })
        .unwrap();
    let base_slot = tables.linear_temps[&base];
    let result_slot = tables.linear_temps[&expr];
    let span = ast.expr(expr).span;
    assert!(
        tables.unwind_drops[&span]
            .iter()
            .any(|drop| drop.slot == base_slot && drop.moved.is_empty())
    );
    assert!(
        !tables.unwind_drops[&span]
            .iter()
            .any(|drop| drop.slot == result_slot)
    );
    assert_eq!(
        tables.drops[&span]
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [base_slot]
    );
    assert!(tables.drops[&span][0].moved.is_empty());
}

#[test]
fn consuming_list_slice_cleanup_owners_observe_every_stop() {
    let measured = CompilerControl::new(CompilerProfile::default());
    consuming_slice_fixture(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        assert_eq!(
            consuming_slice_fixture(&limited(work, storage, usage.diagnostics)).is_ok(),
            success
        );
    }
    let admissions = AdmissionBudget::new(None);
    consuming_slice_fixture(&admissions).unwrap();
    for at in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((at, stop)));
            assert_injected_stop(stop, || consuming_slice_fixture(&budget));
        }
    }
    let polls = PollBudget::new();
    consuming_slice_fixture(&polls).unwrap();
    for at in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(at, stop);
            assert_injected_stop(stop, || consuming_slice_fixture(&budget));
        }
    }
}

#[test]
fn callable_field_comparisons_borrow_without_mutating_the_receiver() {
    let source = "struct Holder<T> { value: T, read: fn() -> T }\nfn make() -> Int { 7 }\nfn same<T: Eq>(holder: Holder<T>) -> Bool { holder.value == holder.read() }\nfn main() { assert same(Holder(value: 7, read: make)) }\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let errors = checked.module_tables()[0]
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect::<Vec<_>>();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn comparison_loan_owners_have_exact_and_abnormal_boundaries() {
    let source = "fn identity<T>(x: T) -> T { x }\nfn same<T: Eq>(x: T) -> Bool { x == identity(x) }\nfn main() {}\n";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "same")
            .unwrap() as u32,
    );
    let body = checked.world.fn_info(function).body;
    let exercise = |budget: &dyn Budget| {
        let mut output = ModuleOutput::new(budget)?;
        let mut walk = Walk::new(
            budget,
            &checked.world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            modules[0].ast(),
            &checked.module_tables[0],
            &mut output,
        )?;
        walk.enter_fn(function)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, modules[0].ast().expr(body).span, Some(body))?;
        walk.finish()?;
        assert_eq!(output.diagnostics.as_slice().len(), 1);
        assert_eq!(
            output.diagnostics.as_slice()[0].code,
            "resource-borrow-conflict"
        );
        retire::finish(budget, output, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = limited(work, storage, usage.diagnostics);
        assert_eq!(exercise(&budget).is_ok(), success);
    }
    let admissions = AdmissionBudget::new(None);
    exercise(&admissions).unwrap();
    for index in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((index, stop)));
            assert_injected_stop(stop, || exercise(&budget));
        }
    }
    let polls = PollBudget::new();
    exercise(&polls).unwrap();
    for index in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(index, stop);
            assert_injected_stop(stop, || exercise(&budget));
        }
    }
}

#[test]
fn comparison_borrows_protect_noncopy_places_until_the_rhs_finishes() {
    let declarations = "fn identity<T>(x: T) -> T { x }\nfn replace<T>(x: inout T, value: T) -> T { value }\nstruct Pair<T> { first: T, second: T }\nstruct Mixed<T> { value: T, n: Int }\n";
    for (body, refused) in [
        ("fn same<T: Eq>(x: T) -> Bool { x == identity(x) }", true),
        (
            "fn same<T: Eq>(value: T, y: T) -> Bool { var x = value\nx == x.replace(y) }",
            true,
        ),
        (
            "fn same<T: Eq + Copy>(x: T) -> Bool { x == identity(x) }",
            false,
        ),
        ("fn same<T: Eq>(x: T) -> Bool { x == (identity(x)) }", true),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == identity(identity(x)) }",
            true,
        ),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == { let y = identity(x)\nlet zero = 1 / 0\ny } }",
            true,
        ),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == { panic(\"stop\") } }",
            false,
        ),
        (
            "fn same<T: Eq>(x: T, y: T) -> Bool { x == { let f = fn(z: T) -> T { identity(z) }\nf(y) } }",
            false,
        ),
        (
            "fn same<T: Eq>(value: Pair<T>, y: T) -> Bool { var p = value\np.first == replace(&p.second, y) }",
            false,
        ),
        (
            "fn same<T: Eq>(x: T) -> Bool { x == if true { identity(x) } else { identity(x) } }",
            true,
        ),
        (
            "fn same<T: Eq>(value: T, y: T) -> Bool { var x = value
x == replace(&x, y) }",
            true,
        ),
        (
            "fn same<T: Eq>(value: Mixed<T>) -> Bool { var x = value
x == { x.n = 1\nreturn false } }",
            true,
        ),
        (
            "fn same<T: Eq>(p: Pair<T>) -> Bool { p.first == identity(p.second) }",
            false,
        ),
        (
            "fn same<T: Eq>(p: Pair<T>) -> Bool { p.first == identity(p.first) }",
            true,
        ),
        (
            "fn same<T: Eq>(x: T, y: T) -> Bool { identity(x) == identity(y) }",
            false,
        ),
    ] {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source(
                "main",
                "main.wzi",
                format!("{declarations}{body}\nfn main() {{}}\n"),
            )
            .unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        if refused {
            assert!(!errors.is_empty(), "{body}");
            assert!(
                errors
                    .iter()
                    .all(|diagnostic| diagnostic.code == "resource-borrow-conflict"),
                "{body}: {errors:?}"
            );
        } else {
            assert!(errors.is_empty(), "{body}: {errors:?}");
        }
    }
}

#[test]
fn tuple_delivery_plans_follow_the_restored_prefix_and_rhs_holes() {
    let source = r#"
resource Marker { value: Int }
fn close(value: Marker) { match value { Marker(value: _) => {} } }
fn main() {
    var first = Marker(value: 1)
    var second = Marker(value: 2)
    var values = [0]
    close(first)
    close(second)
    (first, (values[4], second)) = (Marker(value: 3), (1, Marker(value: 4)))
}

"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let ast = modules[0].ast();
    let tables = &checked.module_tables()[0];
    let (target, value, span) = ast
        .exprs
        .iter()
        .find_map(|expr| match &expr.kind {
            ExprKind::Block(block) => block.stmts.iter().find_map(|stmt| match stmt.kind {
                StmtKind::Assign { target, value, .. } => Some((target, value, stmt.span)),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    let ExprKind::Tuple(outer) = &ast.expr(target).kind else {
        panic!("tuple target")
    };
    let ExprKind::Tuple(inner) = &ast.expr(outer[1]).kind else {
        panic!("nested tuple target")
    };
    let local = |expr| match tables.name_res[&expr] {
        NameRes::Local(slot) => slot,
        _ => panic!("local destination"),
    };
    let first = local(outer[0]);
    let second = local(inner[1]);
    let rhs = tables.linear_temps[&value];
    let before_first = &tables.unwind_drops[&ast.expr(outer[0]).span];
    assert_eq!(
        before_first
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [rhs]
    );
    assert!(before_first[0].moved.is_empty());
    let before_index = &tables.unwind_drops[&ast.expr(inner[0]).span];
    assert_eq!(
        before_index
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [rhs, first]
    );
    assert_eq!(before_index[0].moved, [vec![0]]);
    let before_second = &tables.unwind_drops[&ast.expr(inner[1]).span];
    assert_eq!(
        before_second
            .iter()
            .map(|drop| drop.slot)
            .collect::<Vec<_>>(),
        [rhs, first]
    );
    assert_eq!(before_second[0].moved, [vec![0], vec![1, 0]]);
    assert!(!before_second.iter().any(|drop| drop.slot == second));
    let residue = &tables.drops[&span];
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].slot, rhs);
    assert_eq!(residue[0].moved, [vec![0], vec![1, 0], vec![1, 1]]);
}

#[test]
fn tuple_delivery_owners_stop_at_every_admission_and_poll() {
    let measured = CompilerControl::new(CompilerProfile::default());
    tuple_delivery_fixture(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = limited(work, storage, usage.diagnostics);
        assert_eq!(tuple_delivery_fixture(&budget).is_ok(), success);
    }
    let admissions = AdmissionBudget::new(None);
    tuple_delivery_fixture(&admissions).unwrap();
    for index in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((index, stop)));
            assert_injected_stop(stop, || tuple_delivery_fixture(&budget));
        }
    }
    let polls = PollBudget::new();
    tuple_delivery_fixture(&polls).unwrap();
    for index in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(index, stop);
            assert_injected_stop(stop, || tuple_delivery_fixture(&budget));
        }
    }
}

#[test]
fn nominal_resource_ancestors_reject_separate_linear_transfers() {
    for statement in [
        "borrow(&parent.child)",
        "borrow(value: &parent.child)",
        "parent.child.borrow()",
        "borrow(&envelope.payload.child)",
        "borrow(&parents[0].child)",
        "let _ = parent.children.pop()",
        "close(envelope.payload.child)",
    ] {
        let source = resource_ancestor_source(statement);
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 1, "{statement}: {errors:?}");
        assert_eq!(errors[0].code, "resource-field", "{statement}");
    }
}

#[test]
fn whole_resource_and_copy_field_places_keep_their_ownership_boundary() {
    for statement in [
        "borrow_parent(&parent)",
        "borrow_parent(&envelope.payload)",
        "borrow_parent(&parents[0])",
        "borrow(&pair.first)",
        "close(pair.first)",
        "update(&parent.count)",
        "update_text(&parent.text)",
        "parent.ints.push(2)",
        "update(&envelope.payload.count)",
        "update(&parents[0].count)",
        "close(parent)",
    ] {
        let source = resource_ancestor_source(statement);
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        assert!(errors.is_empty(), "{statement}: {errors:?}");
    }
}

#[test]
fn nominal_ancestor_projection_uses_substituted_generic_copy_bounds() {
    for (body, refused) in [
        (
            "fn visit<T>(value: inout Container<T>) { borrow(&value.payload) }",
            true,
        ),
        (
            "fn visit<T: Copy>(value: inout Container<T>) { borrow(&value.payload) }",
            false,
        ),
        (
            "fn take<T>(value: Container<T>) -> T { value.payload }",
            true,
        ),
        (
            "fn take<T: Copy>(value: Container<T>) -> T { value.payload }",
            false,
        ),
    ] {
        let source = format!(
            r#"
resource Container<T> {{ payload: T }}
fn close<T>(value: Container<T>) {{ match value {{ Container(payload: _) => {{}} }} }}
fn borrow<T>(value: inout T) {{}}
{body}
fn main() {{}}
"#
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let errors = checked.module_tables()[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        if refused {
            assert_eq!(errors.len(), 1, "{body}: {errors:?}");
            assert_eq!(errors[0].code, "resource-field", "{body}");
        } else {
            assert!(errors.is_empty(), "{body}: {errors:?}");
        }
    }
}

#[test]
fn closure_body_publication_is_total_and_rejects_partial_metadata() {
    let expr = ExprId(7);

    let structural = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        published_closure_body(&structural, &ModuleTables::default(), expr),
        Ok(false)
    );
    structural.try_publish().unwrap();

    let mut published = ModuleTables::default();
    published
        .bodies
        .insert(expr, crate::check::BodyInfo::default());
    published.closures.insert(
        expr,
        crate::check::ClosureInfo {
            escaping: false,
            captures: Vec::new(),
            capture_cells: HashSet::new(),
        },
    );
    let valid = CompilerControl::new(CompilerProfile::default());
    assert_eq!(published_closure_body(&valid, &published, expr), Ok(true));
    valid.try_publish().unwrap();

    for tables in [
        ModuleTables {
            bodies: HashMap::from([(expr, crate::check::BodyInfo::default())]),
            ..ModuleTables::default()
        },
        ModuleTables {
            closures: HashMap::from([(
                expr,
                crate::check::ClosureInfo {
                    escaping: false,
                    captures: Vec::new(),
                    capture_cells: HashSet::new(),
                },
            )]),
            ..ModuleTables::default()
        },
    ] {
        let invalid = CompilerControl::new(CompilerProfile::default());
        assert_eq!(
            published_closure_body(&invalid, &tables, expr),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(invalid.poll(), Err(CompilerError::Invalidated));
        assert_eq!(invalid.try_publish(), Err(CompilerError::Invalidated));
    }
}

#[test]
fn controlled_entry_has_exact_work_and_storage_boundaries() {
    fn run(
        budget: &dyn Budget,
        tables: &mut [ModuleTables],
        storage: &[TableStorage],
    ) -> Result<()> {
        let world = World::new();
        let ast = ast::Module::default();
        let modules = [(String::from("empty"), &ast)];
        check(budget, &world, &modules, tables, storage)
    }

    let measured = CompilerControl::new(CompilerProfile::default());
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    run(&measured, &mut tables, &storage).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.diagnostics, 0);

    let exact = limited(usage.work, usage.storage, 0);
    let mut tables = [ModuleTables::default()];
    let storage = [TableStorage::default()];
    run(&exact, &mut tables, &storage).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let mut tables = [ModuleTables::default()];
        let before = LinearSnapshot::of(&tables[0]);
        let storage = [TableStorage::default()];
        assert!(matches!(
            run(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(LinearSnapshot::of(&tables[0]), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn plan_maps_charge_each_hash_at_the_full_key_width() {
    fn usage<K: storage::PlanKey>(key: K) -> CompilerUsage {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut map = PlanMap::new(&budget).unwrap();
        map.set(&budget, key, empty_drop_list(&budget).unwrap())
            .unwrap();
        retire::finish(&budget, map, Ok(())).unwrap();
        budget.usage()
    }

    let expr = usage(ExprId(1));
    let span = usage(Span::new(1, 2));
    assert_eq!(span.work, expr.work + 8);
    assert_eq!(span.storage, expr.storage);
    assert_eq!(span.diagnostics, expr.diagnostics);
}

#[test]
fn staged_analysis_has_exact_and_one_under_resource_boundaries() {
    let measured = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    run_fixture(&measured, &mut tables, &storage).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.diagnostics, 2);
    assert_published(&tables);

    let exact = limited(usage.work, usage.storage, usage.diagnostics);
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    run_fixture(&exact, &mut tables, &storage).unwrap();
    assert_eq!(exact.usage(), usage);
    assert_published(&tables);

    let refusals = [
        limited(usage.work - 1, usage.storage, usage.diagnostics),
        limited(usage.work, usage.storage - 1, usage.diagnostics),
        limited(usage.work, usage.storage, usage.diagnostics - 1),
    ];
    for budget in refusals {
        let mut tables = fixture_tables(2);
        let before = snapshots(&tables);
        let storage = fixture_storage(2);
        assert!(matches!(
            run_fixture(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn nested_body_and_map_publication_has_exact_atomic_boundaries() {
    let measured = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(2);
    add_nested_body_targets(&mut tables);
    let storage = fixture_storage(2);
    run_nested_fixture(&measured, &mut tables, &storage).unwrap();
    let usage = measured.usage();
    assert_eq!(
        usage,
        CompilerUsage {
            work: NESTED_FIXTURE_WORK,
            storage: NESTED_FIXTURE_STORAGE,
            diagnostics: NESTED_FIXTURE_DIAGNOSTICS,
            ..CompilerUsage::default()
        }
    );
    assert_nested_published(&tables);

    let exact = limited(
        NESTED_FIXTURE_WORK,
        NESTED_FIXTURE_STORAGE,
        NESTED_FIXTURE_DIAGNOSTICS,
    );
    let mut tables = fixture_tables(2);
    add_nested_body_targets(&mut tables);
    let storage = fixture_storage(2);
    run_nested_fixture(&exact, &mut tables, &storage).unwrap();
    assert_eq!(exact.usage(), usage);
    assert_nested_published(&tables);

    for budget in [
        limited(
            NESTED_FIXTURE_WORK - 1,
            NESTED_FIXTURE_STORAGE,
            NESTED_FIXTURE_DIAGNOSTICS,
        ),
        limited(
            NESTED_FIXTURE_WORK,
            NESTED_FIXTURE_STORAGE - 1,
            NESTED_FIXTURE_DIAGNOSTICS,
        ),
        limited(
            NESTED_FIXTURE_WORK,
            NESTED_FIXTURE_STORAGE,
            NESTED_FIXTURE_DIAGNOSTICS - 1,
        ),
    ] {
        let mut tables = fixture_tables(2);
        add_nested_body_targets(&mut tables);
        let before = snapshots(&tables);
        let storage = fixture_storage(2);
        assert!(matches!(
            run_nested_fixture(&budget, &mut tables, &storage),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn initially_cancelled_analysis_does_not_publish_or_claim_storage() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    let mut tables = fixture_tables(2);
    let before = snapshots(&tables);
    let storage = fixture_storage(2);
    assert!(matches!(
        run_fixture(&budget, &mut tables, &storage),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(budget.usage(), CompilerUsage::default());
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn every_staged_owner_is_admitted_before_error_cancellation_or_panic() {
    let success = AdmissionBudget::new(None);
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    run_fixture(&success, &mut tables, &storage).unwrap();
    let admissions = success.admitted.borrow().clone();
    assert!(admissions.len() > 20);
    assert!(admissions.iter().all(|work| *work > 0));
    assert_published(&tables);

    for target in 1..=admissions.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut tables = fixture_tables(2);
            let before = snapshots(&tables);
            let storage = fixture_storage(2);
            assert_injected_stop(stop, || run_fixture(&budget, &mut tables, &storage));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(snapshots(&tables), before);
            assert_storage_settled(&storage, 0);
        }
    }
}

#[test]
fn every_walker_and_merge_owner_is_admitted_before_abnormal_exit() {
    let (ast, body) = mixed_shape(10);
    let success = AdmissionBudget::new(None);
    let mut tables = fixture_tables(1);
    let storage = fixture_storage(1);
    run_walker_and_merge_fixture(&success, &ast, body, &mut tables, &storage).unwrap();
    let admissions = success.admitted.borrow().clone();
    assert!(admissions.len() > 100);
    assert!(admissions.iter().all(|work| *work > 0));

    for target in 1..=admissions.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            let mut tables = fixture_tables(1);
            let before = snapshots(&tables);
            let storage = fixture_storage(1);
            assert_injected_stop(stop, || {
                run_walker_and_merge_fixture(&budget, &ast, body, &mut tables, &storage)
            });
            assert_eq!(budget.seen.get(), target);
            assert_eq!(snapshots(&tables), before);
            assert_storage_settled(&storage, 0);
        }
    }
}

#[test]
fn terminal_publication_stop_is_atomic_across_all_modules() {
    let measured = PollBudget::new();
    let mut tables = fixture_tables(2);
    let storage = fixture_storage(2);
    let output = staged_outputs(&measured, 2).unwrap();
    measured.reset();
    publish(&measured, &mut tables, &storage, output).unwrap();
    let terminal_poll = measured.polls.get();
    assert!(terminal_poll > 1);
    assert_published(&tables);

    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = PollBudget::new();
        let mut tables = fixture_tables(2);
        let before = snapshots(&tables);
        let storage = fixture_storage(2);
        let output = staged_outputs(&budget, 2).unwrap();
        budget.stop_at(terminal_poll, stop);
        assert_injected_stop(stop, || publish(&budget, &mut tables, &storage, output));
        assert_eq!(budget.polls.get(), terminal_poll);
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);

        let retry = CompilerControl::new(CompilerProfile::default());
        run_fixture(&retry, &mut tables, &storage).unwrap();
        assert_published(&tables);
        assert_storage_settled(&storage, 4);
    }
}

#[test]
fn malformed_publication_lengths_leave_every_table_unchanged() {
    for (table_count, storage_count, output_count) in [(2, 2, 1), (2, 1, 2)] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut tables = fixture_tables(table_count);
        let before = snapshots(&tables);
        let storage = fixture_storage(storage_count);
        let output = staged_outputs(&budget, output_count).unwrap();
        assert!(matches!(
            publish(&budget, &mut tables, &storage, output),
            Err(CompilerError::Invalidated)
        ));
        assert_eq!(snapshots(&tables), before);
        assert_storage_settled(&storage, 0);
    }
}

#[test]
fn duplicate_body_patch_is_rejected_before_any_publication() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(1);
    let before = snapshots(&tables);
    let storage = fixture_storage(1);
    let mut output = staged_outputs(&budget, 1).unwrap();
    output[0].temps.start_body(&budget, body_key(0)).unwrap();
    assert!(matches!(
        publish(&budget, &mut tables, &storage, output),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn late_module_conflict_keeps_prepared_earlier_modules_unpublished() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut tables = fixture_tables(2);
    tables[1].linear_temps.insert(temp_key(1), 999);
    let before = snapshots(&tables);
    let storage = fixture_storage(2);
    let output = staged_outputs(&budget, 2).unwrap();
    assert!(matches!(
        publish(&budget, &mut tables, &storage, output),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn late_merge_cancellation_keeps_all_module_tables_unpublished() {
    let ty = Ty::Int;
    let measured = PollBudget::new();
    let (left, right) = merge_states(&measured, &ty, 64).unwrap();
    measured.reset();
    let merged = merge(&measured, left, right).unwrap();
    let terminal_merge_poll = measured.polls.get();
    assert!(terminal_merge_poll > 1);
    merged.finish(&measured).unwrap();

    let budget = PollBudget::new();
    let mut tables = fixture_tables(2);
    let before = snapshots(&tables);
    let storage = fixture_storage(2);
    let output = staged_outputs(&budget, 2).unwrap();
    let (left, right) = merge_states(&budget, &ty, 64).unwrap();
    budget.stop_at(terminal_merge_poll, InjectedStop::Cancel);
    let result = (|| {
        let merged = merge(&budget, left, right)?;
        merged.finish(&budget)?;
        publish(&budget, &mut tables, &storage, output)
    })();
    assert!(matches!(result, Err(CompilerError::Cancelled)));
    assert_eq!(budget.polls.get(), terminal_merge_poll);
    assert_eq!(snapshots(&tables), before);
    assert_storage_settled(&storage, 0);
}

#[test]
fn large_state_merge_is_iterative_and_preserves_every_slot() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let budget = CompilerControl::new(CompilerProfile::default());
            let ty = Ty::Int;
            let (left, right) = merge_states(&budget, &ty, 4_096).unwrap();
            let merged = merge(&budget, left, right).unwrap();
            assert_eq!(merged.len(), 4_096);
            for index in 0..merged.len() {
                assert!(merged.status_at(index).is_some());
            }
            assert!(matches!(
                merged.status_at(4_095).map(|status| &status.ownership),
                Some(Ownership::Maybe { .. })
            ));
            merged.finish(&budget).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn large_partial_move_comparison_is_linear_and_iterative() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let budget = CompilerControl::new(CompilerProfile::default());
            let mut before = storage::MovedPaths::new(&budget).unwrap();
            let mut after = storage::MovedPaths::new(&budget).unwrap();
            for field in 0..4_096 {
                let at = Span::new(field, field + 1);
                let mut before_path = Path::new(&budget).unwrap();
                before_path.push(&budget, field).unwrap();
                before.insert(&budget, before_path, at).unwrap();
                let mut after_path = Path::new(&budget).unwrap();
                after_path.push(&budget, field).unwrap();
                after.insert(&budget, after_path, at).unwrap();
            }
            assert_eq!(
                after.change_from(&budget, &before, Span::new(0, 0)),
                Ok(None)
            );
            retire::finish(&budget, before, Ok(())).unwrap();
            retire::finish(&budget, after, Ok(())).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_value_contexts_preserve_live_sibling_cleanup_on_default_stack() {
    let ledger = include_str!("../../../tests/fixtures/embedded/programs/resources/module-01.wzi");
    let source = format!(
        "{ledger}\nfn main() uses io {{\nlet first = Ledger(name: \"first\")\n\
         let second = Ledger(name: \"second\")\nclose(first)\n}}"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source).unwrap(),
    ])
    .unwrap();
    let mut checked = crate::project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    );
    let world = checked.world;
    let tables = checked.module_tables.remove(0);
    let mut ast = modules[0].ast().clone();
    std::thread::spawn(move || {
        let before = function_plans(&world, &ast, &tables, function);
        let body = world.fn_info(function).body;
        let ExprKind::Block(block) = &ast.expr(body).kind else {
            panic!("function block");
        };
        let mut tail = block.tail.expect("the consuming call is the tail");
        let mut wrappers = Vec::new();
        for _ in 0..2_048 {
            tail = push(
                &mut ast,
                ExprKind::Block(ast::Block {
                    stmts: Vec::new(),
                    tail: Some(tail),
                }),
            );
            wrappers.push(ast.expr(tail).span);
        }
        let ExprKind::Block(block) = &mut ast.exprs[body.0 as usize].kind else {
            unreachable!();
        };
        block.tail = Some(tail);
        let after = function_plans(&world, &ast, &tables, function);
        assert_eq!(after.0, before.0);
        for (span, drops) in &before.1 {
            assert_eq!(after.1.get(span), Some(drops));
        }
        let sibling = &before.0[&ast.expr(body).span];
        assert_eq!(sibling.len(), 1);
        for span in &wrappers {
            assert_eq!(after.1.get(span), Some(sibling));
        }
        assert_eq!(after.1.len(), before.1.len() + wrappers.len());
    })
    .join()
    .unwrap();
}

#[test]
fn deep_branch_loop_and_closure_contexts_use_the_default_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let (ast, body) = mixed_shape(1_024);
        let tables = ModuleTables::default();
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut output = ModuleOutput::new(&budget).unwrap();
        let mut walk = Walk::new(
            &budget,
            &world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            &ast,
            &tables,
            &mut output,
        )
        .unwrap();
        walk.open_block().unwrap();
        let flow = walk.expr(body).unwrap();
        assert!(flow == Flow::Normal);
        walk.leave_block(flow, ast.expr(body).span, None).unwrap();
        assert!(walk.block_starts.is_empty());
        assert!(walk.loop_floors.is_empty());
        assert!(walk.loop_exits.is_empty());
        walk.finish().unwrap();
        assert!(output.diagnostics.as_slice().is_empty());
        assert!(output.drops.values.is_empty());
        assert!(output.unwind_drops.values.is_empty());
        let published = publish_single_output(&budget, output);
        assert!(published.diagnostics.is_empty());
        assert!(published.drops.is_empty());
        assert!(published.unwind_drops.is_empty());
    })
    .join()
    .unwrap();
}

#[test]
fn writeback_facts_count_scalar_parameters_and_restore_only_the_resolved_prefix() {
    for partial in [false, true] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let output = published_writeback_fixture(&budget, partial).unwrap();
        let plans = &output.writeback_drops;
        let call = plans.keys().next().unwrap().0;
        let slots = |ordinal| {
            plans[&(call, ordinal)]
                .iter()
                .map(|drop| drop.slot)
                .collect::<Vec<_>>()
        };
        if partial {
            assert_eq!(slots(0), [1, 0]);
            assert_eq!(plans[&(call, 0)][0].moved, [vec![0], vec![1], vec![2]]);
            assert_eq!(plans[&(call, 1)][0].moved, [vec![0], vec![1]]);
            assert_eq!(plans[&(call, 2)][0].moved, [vec![1]]);
        } else {
            assert_eq!(slots(0), [0]);
            assert_eq!(slots(1), [0]);
        }
        assert_eq!(slots(2), [1, 0]);
        assert_eq!(slots(3), [2, 1, 0]);
        assert_eq!(plans.len(), 4);
    }
}

#[test]
fn writeback_fact_ownership_stops_at_every_admission_and_poll() {
    let measured = CompilerControl::new(CompilerProfile::default());
    published_writeback_fixture(&measured, true).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = limited(work, storage, usage.diagnostics);
        assert_eq!(published_writeback_fixture(&budget, true).is_ok(), success);
    }
    let admissions = AdmissionBudget::new(None);
    published_writeback_fixture(&admissions, true).unwrap();
    for index in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((index, stop)));
            assert_injected_stop(stop, || {
                published_writeback_fixture(&budget, true).map(|_| ())
            });
        }
    }
    let polls = PollBudget::new();
    published_writeback_fixture(&polls, true).unwrap();
    for index in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(index, stop);
            assert_injected_stop(stop, || {
                published_writeback_fixture(&budget, true).map(|_| ())
            });
        }
    }
}

#[test]
fn writeback_map_conflict_keeps_every_prepared_module_unpublished() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let first = writeback_fixture(&budget, false).unwrap();
    let second = writeback_fixture(&budget, true).unwrap();
    let conflict = *second.writeback_drops.values.keys().next().unwrap();
    let mut output = owned_vec(&budget).unwrap();
    let mut capacity = 0;
    reserve_vec(&budget, &mut output, &mut capacity, 2).unwrap();
    output.push(first);
    output.push(second);
    let mut tables = [ModuleTables::default(), ModuleTables::default()];
    tables[1].writeback_drops.insert(conflict, Vec::new());
    let before = snapshots(&tables);
    let storage = [TableStorage::default(), TableStorage::default()];
    assert_eq!(
        publish(&budget, &mut tables, &storage, output),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(snapshots(&tables), before);
    assert!(storage.iter().all(TableStorage::settled));
}

#[test]
fn checked_writeback_facts_exclude_a_transferred_resource_temporary() {
    let source = r#"
resource Marker { value: Int }
fn close(value: Marker) {
    match value { Marker(value: _) => {} }
}
fn transfer(supplied: Marker, first: inout Marker, count: inout Int, second: inout Marker) {}
fn main() {
    var first = Marker(value: 1)
    var second = Marker(value: 2)
    var count = 0
    transfer(Marker(value: 3), second: &second, count: &count, first: &first)
}
"#;
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked
            .module_tables()
            .iter()
            .flat_map(|table| &table.diagnostics)
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{:?}",
        checked.module_tables()
    );
    let tables = &checked.module_tables()[0];
    let call = tables
        .call_res
        .iter()
        .find_map(|(expr, resolution)| match resolution.target {
            CallTarget::Fn(id) if checked.world.fn_info(id).name == "transfer" => Some(*expr),
            _ => None,
        })
        .unwrap();
    assert!(
        tables.writeback_drops[&(call, 0)].is_empty(),
        "plans={:?}, names={:?}, temps={:?}",
        tables.writeback_drops,
        tables.name_res,
        tables.linear_temps
    );
    assert_eq!(tables.writeback_drops[&(call, 1)].len(), 1);
    assert_eq!(
        tables.writeback_drops[&(call, 1)],
        tables.writeback_drops[&(call, 2)]
    );
}

#[test]
fn copy_resource_fields_retain_complete_original_owners_at_failed_delivery() {
    for destination in ["holder.n", "bag.values[0].n"] {
        let source = format!(
            r#"
resource Marker {{ value: Int }}
resource Holder {{ n: Int, marker: Marker }}
struct Bag {{ values: List<Holder>, keep: Marker }}
fn close(value: Marker) {{ match value {{ Marker(value: _) => {{}} }} }}
fn close(value: Holder) {{ match value {{ Holder(n: _, marker: marker) => close(marker) }} }}
fn update(value: inout Int) {{}}
fn main() {{
    var holder = Holder(n: 1, marker: Marker(value: 1))
    var bag = Bag(values: [Holder(n: 2, marker: Marker(value: 2))], keep: Marker(value: 3))
    update(&{destination})
}}
"#
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let tables = &checked.module_tables()[0];
        assert!(
            !tables
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error),
            "{:?}",
            tables.diagnostics
        );
        let call = tables
            .call_res
            .iter()
            .find_map(|(expr, resolution)| match resolution.target {
                CallTarget::Fn(id) if checked.world.fn_info(id).name == "update" => Some(*expr),
                _ => None,
            })
            .unwrap();
        let drops = &tables.writeback_drops[&(call, 0)];
        assert_eq!(drops.len(), 2);
        let name = if destination.starts_with("holder") {
            "Holder"
        } else {
            "Bag"
        };
        let destination_drop = drops.iter().find(|drop| matches!(&drop.ty, Ty::Struct(id, _) if checked.world.struct_info(*id).name == name)).unwrap();
        assert!(destination_drop.moved.is_empty());
        assert_eq!(
            tables.call_res[&call].inout_sources,
            [crate::check::InoutSource {
                param: 0,
                mode: crate::check::InoutMode::Copy,
                ty: Ty::Int,
            }]
        );
        assert!(
            drops
                .iter()
                .filter(|drop| !std::ptr::eq(*drop, destination_drop))
                .all(|drop| drop.moved.is_empty())
        );
    }
}

#[test]
fn forwarded_parameters_preserve_untouched_and_restored_frame_owners() {
    for partial in [false, true] {
        let parameter = if partial { "Pair" } else { "Marker" };
        let destination = if partial { "x.first" } else { "x" };
        let initializer = if partial {
            "Pair(first: Marker(value: 1), second: Marker(value: 2))"
        } else {
            "Marker(value: 1)"
        };
        let source = format!(
            r#"
resource Marker {{ value: Int }}
struct Pair {{ first: Marker, second: Marker }}
fn close(value: Marker) {{ match value {{ Marker(value: _) => {{}} }} }}
fn nested(first: inout Marker, count: inout Int) {{}}
fn outer(x: inout {parameter}, y: inout Marker) {{
    var count = 0
    nested(count: &count, first: &{destination})
    var values = [1]
    values.push(2)
}}
fn main() {{
    var x = {initializer}
    var y = Marker(value: 3)
    outer(&x, &y)
}}
"#
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let tables = &checked.module_tables()[0];
        assert!(
            !tables
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == Severity::Error),
            "{:?}",
            tables.diagnostics
        );
        let call = tables
            .call_res
            .iter()
            .find_map(|(expr, resolution)| match resolution.target {
                CallTarget::Fn(id) if checked.world.fn_info(id).name == "nested" => Some(*expr),
                _ => None,
            })
            .unwrap();
        let before = &tables.writeback_drops[&(call, 0)];
        let after = &tables.writeback_drops[&(call, 1)];
        let builtin = tables
            .call_res
            .iter()
            .find_map(|(expr, resolution)| {
                matches!(resolution.target, CallTarget::Builtin(id) if checked.world.builtin(id).kind == crate::check::world::Builtin::ListPush)
                .then_some(*expr)
            })
            .unwrap();
        let builtin_drops = &tables.writeback_drops[&(builtin, 0)];
        assert_eq!(
            builtin_drops
                .iter()
                .map(|drop| drop.slot)
                .collect::<Vec<_>>(),
            [1, 0]
        );
        assert!(builtin_drops.iter().all(|drop| drop.moved.is_empty()));
        assert_eq!(
            after.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
            [1, 0]
        );
        assert!(after.iter().all(|drop| drop.moved.is_empty()));
        if partial {
            assert_eq!(
                before.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
                [1, 0]
            );
            assert_eq!(before[1].moved, [vec![0]]);
        } else {
            assert_eq!(before.iter().map(|drop| drop.slot).collect::<Vec<_>>(), [1]);
        }
    }
}

#[test]
fn closures_reject_linear_capture_roots_and_allow_copy_roots() {
    let prefix =
        "resource Token { n: Int }\nfn close(token: Token) { match token { Token(n: _) => {} } }\n";
    for (source, refused) in [
        (format!("{prefix}fn main() {{\nlet token = Token(n: 1)\nlet _ = [0].map(fn(x: Int) -> Int {{ token.n + x }})\n}}\n"), true),
        (format!("{prefix}struct Pair {{ token: Token }}\nfn main() {{\nlet pair = Pair(token: Token(n: 1))\nlet _ = [0].map(fn(x: Int) -> Int {{ pair.token.n + x }})\n}}\n"), true),
        (format!("{prefix}fn outer(token: inout Token) {{\nlet _ = [0].map(fn(x: Int) -> Int {{ token.n + x }})\n}}\nfn main() {{}}\n"), true),
        (format!("{prefix}fn main() {{\nlet token = Token(n: 1)\nlet _ = [0].map(fn(x: Int) -> Int {{ [0].map(fn(y: Int) -> Int {{ token.n + x + y }})[0] }})\n}}\n"), true),
        (format!("{prefix}fn main() {{\nlet token = Token(n: 1)\nlet _ = [0].map(fn(x: Int) -> Int {{ token.n + token.n + x }})\n}}\n"), true),
        (format!("{prefix}fn main() {{\nlet token = Token(n: 1)\nlet _ = [0].map(fn(x: Int) -> Int {{ close(token)\nx }})\n}}\n"), true),
        ("fn sample<T: Eq>(value: T) {\nlet _ = [0].map(fn(x: Int) -> Bool { value == value })\n}\nfn main() { sample(7) }\n".into(), true),
        ("fn sample<T: Eq + Copy>(value: T) {\nlet _ = [0].map(fn(x: Int) -> Bool { value == value })\n}\nfn main() { sample(7) }\n".into(), false),
        ("fn main() {\nvar count = 0\nlet _ = [0].map(fn(x: Int) -> Int { count += x\ncount })\n}\n".into(), false),
    ] {
        let module = crate::project::analyze_source("main", "main.wzi", source.clone()).unwrap();
        assert!(module.syntax_diagnostics().is_empty(), "{source}");
        let modules = crate::project::with_prelude(vec![module]).unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let captured = checked.module_tables()[0].diagnostics.iter()
            .filter(|diagnostic| diagnostic.code == "resource-captured").count();
        assert_eq!(captured, usize::from(refused), "{source}: {:?}", checked.module_tables()[0].diagnostics);
        assert!(checked.module_tables()[0].diagnostics.iter().all(|diagnostic|
            diagnostic.severity != Severity::Error || diagnostic.code == "resource-captured"),
            "{source}: {:?}", checked.module_tables()[0].diagnostics);
        if !refused {
            assert!(!checked.has_errors(), "{:?}", checked.module_tables()[0].diagnostics);
        }
        let fresh_module = crate::project::analyze_source("main", "main.wzi", source).unwrap();
        let fresh_modules = crate::project::with_prelude(vec![fresh_module]).unwrap();
        let fresh = crate::project::check_modules(&fresh_modules, 0).unwrap();
        assert_eq!(LinearSnapshot::of(&checked.module_tables()[0]), LinearSnapshot::of(&fresh.module_tables()[0]));
    }
}

#[test]
fn capture_rejection_observes_exact_limits_and_every_stop() {
    let source = "resource Token { n: Int }\nfn close(token: Token) { match token { Token(n: _) => {} } }\nfn main() {\nlet token = Token(n: 1)\nlet _ = [0].map(fn(x: Int) -> Int { token.n + x })\n}\n";
    let module = crate::project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let function = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    );
    let body = checked.world.fn_info(function).body;
    let before = LinearSnapshot::of(&checked.module_tables[0]);
    let exercise = |budget: &dyn Budget| {
        let mut output = ModuleOutput::new(budget)?;
        let mut walk = Walk::new(
            budget,
            &checked.world,
            crate::check::types::ModuleId(crate::check::world::STD_MODULES as u32),
            modules[0].ast(),
            &checked.module_tables[0],
            &mut output,
        )?;
        walk.enter_fn(function)?;
        let flow = walk.expr(body)?;
        walk.leave_block(flow, modules[0].ast().expr(body).span, Some(body))?;
        walk.finish()?;
        assert_eq!(
            output
                .diagnostics
                .as_slice()
                .iter()
                .filter(|diagnostic| diagnostic.code == "resource-captured")
                .count(),
            1
        );
        retire::finish(budget, output, Ok(()))
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    let exact = limited(usage.work, usage.storage, usage.diagnostics);
    exercise(&exact).unwrap();
    assert_eq!(exact.usage(), usage);
    for budget in [
        limited(usage.work - 1, usage.storage, usage.diagnostics),
        limited(usage.work, usage.storage - 1, usage.diagnostics),
        limited(usage.work, usage.storage, usage.diagnostics - 1),
    ] {
        assert!(matches!(
            exercise(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
    }
    let admissions = AdmissionBudget::new(None);
    exercise(&admissions).unwrap();
    for at in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((at, stop)));
            assert_injected_stop(stop, || exercise(&budget));
            assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
        }
    }
    let polls = PollBudget::new();
    exercise(&polls).unwrap();
    for at in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(at, stop);
            assert_injected_stop(stop, || exercise(&budget));
            assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
        }
    }
}

#[test]
fn spawn_capture_moves_transfer_values_and_refuses_task_bound_ones() {
    let prefix = "resource Token { n: Int }
fn close(token: Token) { match token { Token(n: _) => {} } }
";
    for expression in ["close(token)", "token.n"] {
        let source = format!(
            "{prefix}fn main() {{
scope {{
let token = Token(n: 1)
let _ = spawn {expression}
}}
}}
"
        );
        assert_eq!(spawn_errors(&source), Vec::new(), "{source}");
    }
    let nested = format!(
        "{prefix}fn main() {{
scope {{
let token = Token(n: 1)
let _ = spawn [0].map(fn(x: Int) -> Int {{ token.n + x }})
}}
}}
"
    );
    assert_eq!(
        spawn_errors(&nested),
        [(
            "resource-captured".to_string(),
            "a closure cannot capture a linear value".to_string()
        )]
    );
    let bound = "resource Hook { run: fn() -> Int }
fn close(hook: Hook) { match hook { Hook(run: _) => {} } }
fn main() {
scope {
let hook = Hook(run: fn() -> Int { 1 })
let _ = spawn close(hook)
}
}
";
    assert_eq!(
        spawn_errors(bound),
        [(
            "resource-captured".to_string(),
            "a spawned task cannot take this linear value: `fn() -> Int` cannot cross between tasks"
                .to_string()
        )]
    );
}

#[test]
fn capture_admission_keeps_unrelated_diagnostics() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "fn main() {\nlet _: Bool = 1\n}\n".into(),
    )
    .unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    let errors: Vec<_> = checked.module_tables()[0]
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, "type-mismatch");
    let malformed =
        crate::project::analyze_source("main", "main.wzi", "fn main( {".into()).unwrap();
    assert!(!malformed.syntax_diagnostics().is_empty());
}
