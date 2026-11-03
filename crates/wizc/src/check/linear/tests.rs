mod comparisons;
mod consuming;
mod delivery;
mod depth;
mod publication;
mod resources;
mod writebacks;

use super::*;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::StmtKind;
use crate::check::transaction::retire::Retirement;
use crate::check::{CallTarget, NameRes};
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerUsage,
};

use super::moves::merge;
use super::storage::{Ownership, Path, Status, empty_drop_list, empty_path_list, push_drop};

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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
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

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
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
                    condition,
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
                    statements: vec![ast::Stmt {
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
                        return_type: None,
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
            _ => push(&mut ast, ExprKind::Scope { body }),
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

fn assert_every_stop(exercise: &impl Fn(&dyn Budget) -> Result<()>, after_stop: impl Fn()) {
    let admissions = AdmissionBudget::new(None);
    exercise(&admissions).unwrap();
    for admission in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((admission, stop)));
            assert_injected_stop(stop, || exercise(&budget));
            after_stop();
        }
    }
    let polls = PollBudget::new();
    exercise(&polls).unwrap();
    for poll in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.stop_at(poll, stop);
            assert_injected_stop(stop, || exercise(&budget));
            after_stop();
        }
    }
}

fn retire_output(budget: &dyn Budget, output: ModuleOutput) -> Result<()> {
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

fn main_function(checked: &crate::check::Checked) -> FnId {
    FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "main")
            .unwrap() as u32,
    )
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
    let function = main_function(&checked);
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
    assert_every_stop(&exercise, || {
        assert_eq!(LinearSnapshot::of(&checked.module_tables[0]), before);
    });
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
