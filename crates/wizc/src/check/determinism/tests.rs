use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::check::Checked;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project::ModuleData;

fn slice_place_check(source: &str) -> Checked {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    assert!(modules[0].syntax_diagnostics().is_empty());
    crate::project::check_modules(&modules, 0).unwrap()
}

#[test]
fn mutating_slice_places_are_checked_through_composed_windows() {
    for collection in [
        "row.xs[1..3]",
        "row.xs[0..3][1..3]",
        "row.xs[0..3][0..3][1..3]",
    ] {
        let source = format!(
            r#"
resource Row {{ xs: List<()> }}
fn close(row: Row) uses io {{
    match row {{ Row(xs: xs) => print("remaining {{xs}}") }}
}}
fn main() uses io {{
    var row = Row(xs: [(), (), ()])
    for inout item in &{collection} {{ panic("loop stopped") }}
}}
"#
        );
        let checked = slice_place_check(&source);
        assert!(
            !checked.has_errors(),
            "{collection}: {:?}",
            checked.module_tables()
        );
    }
}

#[test]
fn slice_place_updates_retain_channel_owners_at_the_same_collection_depth() {
    for update in [
        "channels[0..1] = [replacement]",
        "channels[0..2][0..1] = [replacement]",
        "channels[0..2][0] = replacement",
        "for inout item in &channels[0..1] { item = replacement }",
    ] {
        let source = format!(
            r#"
fn main() {{
    let original: Channel<Int> = channel(2)
    let replacement: Channel<Int> = channel(2)
    var channels = [original, original]
    {update}
    scope deterministic {{
        let first = spawn {{ channels[0].send(1) }}
        let second = spawn {{ replacement.send(2) }}
        first.join()
        second.join()
    }}
}}
"#
        );
        let checked = slice_place_check(&source);
        let diagnostics = &checked.module_tables()[0].diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "nondeterministic-channel"),
            "{update}: {diagnostics:?}"
        );
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code == "nondeterministic-channel"),
            "{update}: {diagnostics:?}"
        );
    }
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

fn update_slice_place(budget: &dyn Budget, fixture: &Fixture) -> Result<(), CompilerError> {
    let info = fixture
        .world
        .fns
        .iter()
        .find(|info| info.name == "main")
        .unwrap();
    let ast = fixture.modules[info.module.0 as usize - world::STD_MODULES].ast();
    let ExprKind::Block(body) = &ast.expr(info.body).kind else {
        unreachable!()
    };
    let StmtKind::Assign { target, .. } = body.stmts[1].kind else {
        unreachable!()
    };
    let StmtKind::Let {
        target: binding, ..
    } = body.stmts[0].kind
    else {
        unreachable!()
    };
    let PatRes::Binding(slot) =
        fixture.tables[info.module.0 as usize - world::STD_MODULES].pat_res[&binding]
    else {
        unreachable!()
    };
    let modules: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut outputs = Outputs::new(&setup, fixture.tables.len()).unwrap();
    let mut workspace = Workspace::new(&setup).unwrap();
    let original = workspace
        .value_created(&setup, Site::new(info.module, Span::new(0, 1)), None)
        .unwrap();
    let original = workspace
        .value_prefixed(
            &setup,
            original,
            Projection::Element(IndexKey::Int(crate::numeric::Exact::from_i64(3))),
        )
        .unwrap();
    let replacement = workspace
        .value_created(&setup, Site::new(info.module, Span::new(2, 3)), None)
        .unwrap();
    let replacement = workspace
        .value_prefixed(
            &setup,
            replacement,
            Projection::Element(IndexKey::Int(crate::numeric::Exact::from_i64(0))),
        )
        .unwrap();
    let original_env = workspace
        .env_bind_local(&setup, None, slot, original, 0)
        .unwrap();
    let mut env = original_env;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut checker = Checker {
            budget,
            world: &fixture.world,
            modules: &modules,
            tables: &fixture.tables,
            effects: &fixture.effects,
            workspace: &mut workspace,
            outputs: &mut outputs,
            reads: None,
            recorded: None,
            bindings: None,
        };
        checker.assign_place(info.module, target, replacement, &mut env)
    }));
    let inspect = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        workspace.env_local(&inspect, original_env, slot).unwrap(),
        Some(original)
    );
    if matches!(result, Ok(Ok(true))) {
        let updated = workspace.env_local(&inspect, env, slot).unwrap().flatten();
        let entries = workspace.value_known_entries(updated).collect::<Vec<_>>();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .all(|(path, _)| workspace.path_tail(*path).is_none())
        );
        assert!(entries.iter().any(|(path, _)| matches!(
            workspace.path_first(*path),
            Some(Projection::Element(IndexKey::Any))
        )));
        assert!(entries.iter().any(|(path, _)| matches!(
            workspace.path_first(*path),
            Some(Projection::Element(IndexKey::Int(value))) if value == crate::numeric::Exact::from_i64(3)
        )));
    } else {
        assert_eq!(env, original_env);
    }
    retire::finish(&inspect, workspace, Ok(())).unwrap();
    outputs.reject(&inspect, CompilerError::Invalidated);
    match result {
        Ok(result) => result.map(|updated| assert!(updated)),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[test]
fn slice_place_publication_handles_limits_and_every_abnormal_exit() {
    let fixture =
        Fixture::new("fn main() {\n var items = [1, 2, 3, 4]\n items[0..4][1..3] = [5, 6]\n}\n");
    let measured = CompilerControl::new(CompilerProfile::default());
    update_slice_place(&measured, &fixture).unwrap();
    let usage = measured.usage();
    let exact = limited(usage.work, usage.storage, 0);
    update_slice_place(&exact, &fixture).unwrap();
    assert_eq!(exact.usage(), usage);
    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        assert!(matches!(
            update_slice_place(&budget, &fixture),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let admissions = AdmissionBudget::new(None);
    update_slice_place(&admissions, &fixture).unwrap();
    for target in 1..=admissions.seen.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || update_slice_place(&budget, &fixture));
            assert_eq!(budget.seen.get(), target);
        }
    }
    let polls = PollBudget::new();
    update_slice_place(&polls, &fixture).unwrap();
    for target in 1..=polls.polls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || update_slice_place(&budget, &fixture));
            assert!(budget.triggered.get());
        }
    }
}

struct Fixture {
    modules: Vec<ModuleData>,
    world: std::sync::Arc<World>,
    tables: Vec<ModuleTables>,
    storage: Vec<TableStorage>,
    effects: EffectAnalysis,
}

impl Fixture {
    fn new(source: &str) -> Self {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        let Checked {
            world,
            module_tables: mut tables,
            effects,
            ..
        } = checked;
        for table in &mut tables {
            table.diagnostics.clear();
        }
        let storage = tables.iter().map(|_| TableStorage::default()).collect();
        Self {
            modules,
            world,
            tables,
            storage,
            effects,
        }
    }

    fn run(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let modules: Vec<_> = self
            .modules
            .iter()
            .map(|module| (module.name.clone(), module.ast()))
            .collect();
        check(
            budget,
            &self.world,
            &modules,
            &mut self.tables,
            &self.storage,
            &self.effects,
        )
    }

    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.tables
            .iter()
            .flat_map(|table| table.diagnostics.iter().cloned())
            .collect()
    }

    fn storage_is_unpublished(&self) -> bool {
        self.storage
            .iter()
            .all(|storage| storage.diagnostic_capacity() == 0)
    }
}

#[derive(Clone, Copy)]
enum InjectedStop {
    Error,
    Cancel,
    Panic,
}

fn assert_stop(stop: InjectedStop, run: impl FnOnce() -> Result<(), CompilerError>) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
}

struct PollBudget {
    control: CompilerControl,
    target: Cell<Option<(usize, InjectedStop)>>,
    polls: Cell<usize>,
    triggered: Cell<bool>,
}

impl PollBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            polls: Cell::new(0),
            triggered: Cell::new(false),
        }
    }

    fn reset(&self, target: Option<(usize, InjectedStop)>) {
        self.polls.set(0);
        self.triggered.set(false);
        self.target.set(target);
    }
}

impl Budget for PollBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if let Some((target, stop)) = self.target.get()
            && poll == target
        {
            self.triggered.set(true);
            return match stop {
                InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected determinism poll {target}"),
            };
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
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected determinism admission {target}"),
        }
    }
}

fn staged_outputs(budget: &dyn Budget, count: usize) -> Result<Outputs, CompilerError> {
    let mut outputs = Outputs::new(budget, count)?;
    let result = (|| {
        for index in 0..count {
            budget.work(1)?;
            let module = ModuleId(
                u32::try_from(world::STD_MODULES + index).map_err(|_| budget.overflow_error())?,
            );
            let diagnostic = retire::diagnostic(
                budget,
                Severity::Error,
                "determinism-test",
                Span::new(index as u32, index as u32 + 1),
                format_args!("module {index}"),
            )?;
            outputs.push(budget, module, diagnostic)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(outputs),
        Err(error) => Err(outputs.reject(budget, error)),
    }
}

fn empty_tables(count: usize) -> Vec<ModuleTables> {
    (0..count).map(|_| ModuleTables::default()).collect()
}

fn table_storage(count: usize) -> Vec<TableStorage> {
    (0..count).map(|_| TableStorage::default()).collect()
}

fn local_updates(
    budget: &dyn Budget,
    entries: &[(u32, ValueId, u64)],
) -> Result<LocalUpdates, CompilerError> {
    let mut updates = LocalUpdates::new(budget)?;
    let result = (|| {
        for &(slot, value, born) in entries {
            updates.push(budget, slot, value, born)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(updates),
        Err(error) => match updates.finish(budget, Err(error)) {
            Ok(()) => unreachable!("a failed local update cannot succeed"),
            Err(error) => Err(error),
        },
    }
}

struct PathConcatCase {
    workspace: Workspace<'static>,
    path: PathId,
    replacement: ValueId,
}

fn path_concat_case(budget: &dyn Budget, width: usize) -> Result<PathConcatCase, CompilerError> {
    let mut workspace = Workspace::new(budget)?;
    let result = (|| {
        let mut path = None;
        for index in (0..width).rev() {
            budget.work(1)?;
            let field = u32::try_from(index).map_err(|_| budget.overflow_error())?;
            path = workspace.path_prepend(budget, Projection::Field(field), path)?;
        }
        let site = Site::new(ModuleId(world::STD_MODULES as u32), Span::new(10, 11));
        let mut replacement = workspace.begin_value();
        workspace.value_push_external(budget, &mut replacement, site, None)?;
        let replacement = workspace.finish_value_build(budget, replacement)?;
        Ok((path, replacement))
    })();
    match result {
        Ok((path, replacement)) => Ok(PathConcatCase {
            workspace,
            path,
            replacement,
        }),
        Err(error) => match retire::finish(budget, workspace, Err(error)) {
            Ok(()) => unreachable!("a failed path fixture cannot succeed"),
            Err(error) => Err(error),
        },
    }
}

fn assert_replaced_path(
    budget: &dyn Budget,
    workspace: &Workspace<'_>,
    value: ValueId,
    expected: PathId,
) {
    let entries: Vec<_> = workspace.value_known_entries(value).collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        workspace.path_cmp(budget, entries[0].0, expected).unwrap(),
        Ordering::Equal
    );
}

#[test]
fn deep_path_replacement_is_linear_exact_and_atomic() {
    let run = |width| {
        let setup = CompilerControl::new(CompilerProfile::default());
        let PathConcatCase {
            mut workspace,
            path,
            replacement,
        } = path_concat_case(&setup, width).unwrap();
        let operation = CompilerControl::new(CompilerProfile::default());
        let value = workspace
            .value_replace(&operation, None, path, replacement)
            .unwrap();
        let usage = operation.usage();
        let inspect = CompilerControl::new(CompilerProfile::default());
        assert_replaced_path(&inspect, &workspace, value, path);
        retire::finish(&inspect, workspace, Ok(())).unwrap();
        usage
    };
    let small = run(64);
    let large = run(256);
    assert!(large.work < small.work * 6, "{small:?} {large:?}");
    assert!(large.storage < small.storage * 6, "{small:?} {large:?}");

    let setup = CompilerControl::new(CompilerProfile::default());
    let PathConcatCase {
        mut workspace,
        path,
        replacement,
    } = path_concat_case(&setup, 64).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    workspace
        .value_replace(&measured, None, path, replacement)
        .unwrap();
    let usage = measured.usage();
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    let setup = CompilerControl::new(CompilerProfile::default());
    let PathConcatCase {
        mut workspace,
        path,
        replacement,
    } = path_concat_case(&setup, 64).unwrap();
    let exact = limited(usage.work, usage.storage, 0);
    workspace
        .value_replace(&exact, None, path, replacement)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let setup = CompilerControl::new(CompilerProfile::default());
        let PathConcatCase {
            mut workspace,
            path,
            replacement,
        } = path_concat_case(&setup, 64).unwrap();
        let value_count = workspace.value_count();
        assert!(matches!(
            workspace.value_replace(&budget, None, path, replacement),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.value_count(), value_count);
        let cleanup = CompilerControl::new(CompilerProfile::default());
        retire::finish(&cleanup, workspace, Ok(())).unwrap();
    }

    let success = PollBudget::new();
    let setup = CompilerControl::new(CompilerProfile::default());
    let PathConcatCase {
        mut workspace,
        path,
        replacement,
    } = path_concat_case(&setup, 8).unwrap();
    workspace
        .value_replace(&success, None, path, replacement)
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 20);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let setup = CompilerControl::new(CompilerProfile::default());
            let PathConcatCase {
                mut workspace,
                path,
                replacement,
            } = path_concat_case(&setup, 8).unwrap();
            let value_count = workspace.value_count();
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .value_replace(&budget, None, path, replacement)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(workspace.value_count(), value_count);
            let cleanup = CompilerControl::new(CompilerProfile::default());
            retire::finish(&cleanup, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn outputs_admit_the_shell_and_every_module_slot_before_construction() {
    const ADMISSIONS: [u64; 7] = [2, 5, 1, 5, 1, 5, 1];

    let success = AdmissionBudget::new(None);
    let outputs = Outputs::new(&success, 3).unwrap();
    assert_eq!(success.admitted.borrow().as_slice(), ADMISSIONS);
    let error = outputs.reject(&success, CompilerError::Invalidated);
    assert!(matches!(error, CompilerError::Invalidated));

    for target in 1..=ADMISSIONS.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || Outputs::new(&budget, 3).map(|_| ()));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &ADMISSIONS[..target]);
        }
    }
}

#[test]
fn outputs_handle_every_fixed_construction_poll() {
    const CONSTRUCTION_POLLS: usize = 8;

    let success = PollBudget::new();
    let outputs = Outputs::new(&success, 3).unwrap();
    assert_eq!(success.polls.get(), CONSTRUCTION_POLLS);
    let error = outputs.reject(&success, CompilerError::Invalidated);
    assert!(matches!(error, CompilerError::Invalidated));

    for target in 1..=CONSTRUCTION_POLLS {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || Outputs::new(&budget, 3).map(|_| ()));
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
        }
    }
}

#[test]
fn every_two_module_publication_poll_is_atomic_on_abnormal_exit() {
    const PUBLICATION_POLLS: usize = 3;

    let success = PollBudget::new();
    let outputs = staged_outputs(&success, 2).unwrap();
    let mut tables = empty_tables(2);
    let storage = table_storage(2);
    success.reset(None);
    outputs.publish(&success, &mut tables, &storage).unwrap();
    assert_eq!(success.polls.get(), PUBLICATION_POLLS);
    assert!(tables.iter().all(|table| table.diagnostics.len() == 1));
    assert!(
        storage
            .iter()
            .all(|storage| storage.diagnostic_capacity() == 4)
    );

    for target in 1..=PUBLICATION_POLLS {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let outputs = staged_outputs(&budget, 2).unwrap();
            let mut tables = empty_tables(2);
            let storage = table_storage(2);
            budget.reset(Some((target, stop)));
            assert_stop(stop, || outputs.publish(&budget, &mut tables, &storage));
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert!(tables.iter().all(|table| table.diagnostics.is_empty()));
            assert!(
                storage
                    .iter()
                    .all(|storage| storage.diagnostic_capacity() == 0)
            );
        }
    }
}

fn storage_fixture(budget: &dyn Budget) -> Result<(), CompilerError> {
    let int = Ty::Int;
    let boolean = Ty::Bool;
    let mut workspace = Workspace::new(budget)?;
    let result = (|| {
        let module = ModuleId(world::STD_MODULES as u32);
        let scope = Site::new(module, Span::new(0, 100));
        let first_site = Site::new(module, Span::new(10, 11));
        let second_site = Site::new(module, Span::new(20, 21));
        let path =
            workspace.path_prepend(budget, Projection::Element(IndexKey::Str("alpha")), None)?;
        let first = workspace.value_created(budget, first_site, None)?;
        let mut second = workspace.begin_value();
        workspace.value_push_external(budget, &mut second, second_site, path)?;
        let second = workspace.finish_value_build(budget, second)?;
        let merged = workspace.value_merge(budget, first, second)?;
        let unknown = workspace.value_with_unknown_path(budget, path)?;

        let named = workspace.callable_single(budget, CallableTarget::Named(FnId(0)))?;
        let builtin = workspace.callable_single(budget, CallableTarget::Builtin(BuiltinId(0)))?;
        let callable = workspace.callable_merge(budget, named, builtin)?;
        let mut captures = workspace.begin_captures(budget)?;
        workspace.push_capture(budget, &mut captures, merged, callable)?;
        workspace.push_capture(budget, &mut captures, unknown, named)?;
        let env = workspace.env_from_capture_build(budget, captures)?;
        let left = workspace.env_bind_local(budget, env, 7, merged, 1)?;
        let right = workspace.env_bind_local(budget, env, 7, unknown, 2)?;
        let env = workspace.env_merge(budget, left, right)?;
        assert!(workspace.env_local(budget, env, 7)?.flatten().is_some());
        let updates = local_updates(budget, &[(8, merged, 3), (7, merged, 4), (8, unknown, 5)])?;
        let env = workspace.env_bind_local_updates(budget, env, updates)?;
        assert_eq!(workspace.env_local(budget, env, 7)?, Some(merged));
        assert_eq!(workspace.env_local(budget, env, 8)?, Some(unknown));

        let mut entries = None;
        entries = workspace.map_push(
            budget,
            entries,
            IndexKey::Str("alpha"),
            Some(TypeRef::Borrowed(&int)),
            merged,
        )?;
        let nested = workspace.map_push(
            budget,
            None,
            IndexKey::Str("nested"),
            Some(TypeRef::Borrowed(&boolean)),
            unknown,
        )?;
        entries = workspace.map_push(
            budget,
            entries,
            IndexKey::Str("beta"),
            Some(TypeRef::Borrowed(&boolean)),
            unknown,
        )?;
        let (nested_key, _, _, nested_parent) = workspace.map_entry(nested).unwrap();
        assert!(matches!(
            (nested_key, nested_parent),
            (IndexKey::Str("nested"), None)
        ));
        let (second_key, _, _, first) = workspace.map_entry(entries).unwrap();
        let (first_key, _, _, end) = workspace.map_entry(first).unwrap();
        assert!(matches!(second_key, IndexKey::Str("beta")));
        assert!(matches!((first_key, end), (IndexKey::Str("alpha"), None)));

        let mut facts = workspace.facts_start(module, scope, ast::ExprId(0));
        workspace.fact_driver(budget, &mut facts, Owner::Spawn(first_site), first_site)?;
        workspace.fact_driver(
            budget,
            &mut facts,
            Owner::SpawnMany {
                site: second_site,
                of: scope,
            },
            second_site,
        )?;
        workspace.fact_channel(
            budget,
            &mut facts,
            merged,
            Owner::Spawn(first_site),
            first_site,
            true,
        )?;
        workspace.fact_channel(
            budget,
            &mut facts,
            merged,
            Owner::Spawn(second_site),
            second_site,
            true,
        )?;
        workspace.fact_unknown(budget, &mut facts, UnknownKind::Cleanup, second_site)?;
        assert_eq!(facts.drivers.len, 2);
        assert_eq!(facts.channels.len, 2);
        assert_eq!(facts.unknown.len, 1);

        let formula = workspace.build_canonical_formula(budget, false, &[1, 2])?;
        assert_eq!(workspace.formula_params(workspace.formula(formula)), [1, 2]);
        Ok(())
    })();
    retire::finish(budget, workspace, result)
}

struct LocalUpdateCase {
    workspace: Workspace<'static>,
    env: EnvId,
    first: ValueId,
    second: ValueId,
    callable: CallableValueId,
    updates: LocalUpdates,
}

fn local_update_case(budget: &dyn Budget) -> Result<LocalUpdateCase, CompilerError> {
    let mut workspace = Workspace::new(budget)?;
    let result = (|| {
        let module = ModuleId(world::STD_MODULES as u32);
        let first = workspace.value_created(budget, Site::new(module, Span::new(1, 2)), None)?;
        let second = workspace.value_created(budget, Site::new(module, Span::new(2, 3)), None)?;
        let callable = workspace.callable_single(budget, CallableTarget::Named(FnId(0)))?;
        let mut captures = workspace.begin_captures(budget)?;
        workspace.push_capture(budget, &mut captures, first, callable)?;
        let env = workspace.env_from_capture_build(budget, captures)?;
        let env = workspace.env_bind_local(budget, env, 2, first, 1)?;
        let env = workspace.env_set_local_callable(budget, env, 2, callable)?;
        let updates = local_updates(
            budget,
            &[(3, first, 3), (1, first, 1), (3, second, 4), (2, second, 2)],
        )?;
        Ok((env, first, second, callable, updates))
    })();
    match result {
        Ok((env, first, second, callable, updates)) => Ok(LocalUpdateCase {
            workspace,
            env,
            first,
            second,
            callable,
            updates,
        }),
        Err(error) => match retire::finish(budget, workspace, Err(error)) {
            Ok(()) => unreachable!("a failed local update fixture cannot succeed"),
            Err(error) => Err(error),
        },
    }
}

#[test]
fn local_updates_merge_once_and_keep_the_last_value_and_existing_callable() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        first,
        second,
        callable,
        updates,
        ..
    } = local_update_case(&budget).unwrap();
    assert_eq!(workspace.local_binding_count(), 3);
    assert_eq!(workspace.env_count(), 3);
    assert_eq!(workspace.env_capture(&budget, env, 0).unwrap(), Some(first));
    assert_eq!(
        workspace.env_capture_callable(&budget, env, 0).unwrap(),
        Some(callable)
    );

    let env = workspace
        .env_bind_local_updates(&budget, env, updates)
        .unwrap();
    assert_eq!(workspace.local_binding_count(), 6);
    assert_eq!(workspace.env_count(), 4);
    assert_eq!(workspace.env_local(&budget, env, 1).unwrap(), Some(first));
    assert_eq!(workspace.env_local_born(&budget, env, 1).unwrap(), Some(1));
    assert_eq!(workspace.env_local(&budget, env, 2).unwrap(), Some(second));
    assert_eq!(
        workspace.env_local_callable(&budget, env, 2).unwrap(),
        Some(callable)
    );
    assert_eq!(workspace.env_local_born(&budget, env, 2).unwrap(), Some(2));
    assert_eq!(workspace.env_local(&budget, env, 3).unwrap(), Some(second));
    assert_eq!(workspace.env_local_born(&budget, env, 3).unwrap(), Some(4));
    assert_eq!(workspace.env_capture(&budget, env, 0).unwrap(), Some(first));
    assert_eq!(
        workspace.env_capture_callable(&budget, env, 0).unwrap(),
        Some(callable)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn every_local_update_poll_is_atomic_on_failure_cancellation_and_panic() {
    const POLLS: usize = 194;

    let success = PollBudget::new();
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&success).unwrap();
    success.reset(None);
    workspace
        .env_bind_local_updates(&success, env, updates)
        .unwrap();
    assert_eq!(success.polls.get(), POLLS);
    retire::finish(&success, workspace, Ok(())).unwrap();

    for target in 1..=POLLS {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let LocalUpdateCase {
                mut workspace,
                env,
                first,
                callable,
                updates,
                ..
            } = local_update_case(&budget).unwrap();
            let local_count = workspace.local_binding_count();
            let env_count = workspace.env_count();
            let capacities = workspace.env_capacities();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_bind_local_updates(&budget, env, updates)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(workspace.local_binding_count(), local_count);
            assert_eq!(workspace.env_count(), env_count);
            assert_eq!(workspace.env_capacities(), capacities);

            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(workspace.env_local(&inspect, env, 1).unwrap(), None);
            assert_eq!(workspace.env_local(&inspect, env, 2).unwrap(), Some(first));
            assert_eq!(
                workspace.env_local_callable(&inspect, env, 2).unwrap(),
                Some(callable)
            );
            assert_eq!(workspace.env_local_born(&inspect, env, 2).unwrap(), Some(1));
            assert_eq!(workspace.env_local(&inspect, env, 3).unwrap(), None);
            assert_eq!(
                workspace.env_capture(&inspect, env, 0).unwrap(),
                Some(first)
            );
            assert_eq!(
                workspace.env_capture_callable(&inspect, env, 0).unwrap(),
                Some(callable)
            );
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn local_update_batch_has_exact_resource_and_admission_boundaries() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&setup).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    workspace
        .env_bind_local_updates(&measured, env, updates)
        .unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    let setup = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&setup).unwrap();
    let exact = limited(usage.work, usage.storage, 0);
    workspace
        .env_bind_local_updates(&exact, env, updates)
        .unwrap();
    assert_eq!(exact.usage(), usage);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let setup = CompilerControl::new(CompilerProfile::default());
        let LocalUpdateCase {
            mut workspace,
            env,
            first,
            callable,
            updates,
            ..
        } = local_update_case(&setup).unwrap();
        let local_count = workspace.local_binding_count();
        let env_count = workspace.env_count();
        let capacities = workspace.env_capacities();
        assert!(matches!(
            workspace.env_bind_local_updates(&budget, env, updates),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspace.local_binding_count(), local_count);
        assert_eq!(workspace.env_count(), env_count);
        assert_eq!(workspace.env_capacities(), capacities);

        let inspect = CompilerControl::new(CompilerProfile::default());
        assert_eq!(workspace.env_local(&inspect, env, 1).unwrap(), None);
        assert_eq!(workspace.env_local(&inspect, env, 2).unwrap(), Some(first));
        assert_eq!(
            workspace.env_local_callable(&inspect, env, 2).unwrap(),
            Some(callable)
        );
        assert_eq!(
            workspace.env_capture(&inspect, env, 0).unwrap(),
            Some(first)
        );
        assert_eq!(
            workspace.env_capture_callable(&inspect, env, 0).unwrap(),
            Some(callable)
        );
        retire::finish(&inspect, workspace, Ok(())).unwrap();
    }

    let setup = CompilerControl::new(CompilerProfile::default());
    let LocalUpdateCase {
        mut workspace,
        env,
        updates,
        ..
    } = local_update_case(&setup).unwrap();
    let admissions = AdmissionBudget::new(None);
    workspace
        .env_bind_local_updates(&admissions, env, updates)
        .unwrap();
    let expected_admissions = admissions.admitted.borrow().clone();
    assert_eq!(expected_admissions.len(), 77);
    assert_eq!(expected_admissions[0], 2);
    assert!(expected_admissions[1..5].iter().all(|work| *work == 1));
    assert_eq!(expected_admissions[5], 4);
    assert_eq!(expected_admissions[6], 2);
    assert!(
        expected_admissions[7..expected_admissions.len() - 1]
            .iter()
            .all(|work| *work == 1)
    );
    assert_eq!(expected_admissions.last(), Some(&36));
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=expected_admissions.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let setup = CompilerControl::new(CompilerProfile::default());
            let LocalUpdateCase {
                mut workspace,
                env,
                first,
                callable,
                updates,
                ..
            } = local_update_case(&setup).unwrap();
            let local_count = workspace.local_binding_count();
            let env_count = workspace.env_count();
            let capacities = workspace.env_capacities();
            let admissions = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_bind_local_updates(&admissions, env, updates)
                    .map(|_| ())
            });
            assert_eq!(admissions.seen.get(), target);
            assert_eq!(
                admissions.admitted.borrow().as_slice(),
                &expected_admissions[..target]
            );
            assert_eq!(workspace.local_binding_count(), local_count);
            assert_eq!(workspace.env_count(), env_count);
            assert_eq!(workspace.env_capacities(), capacities);

            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(workspace.env_local(&inspect, env, 1).unwrap(), None);
            assert_eq!(workspace.env_local(&inspect, env, 2).unwrap(), Some(first));
            assert_eq!(
                workspace.env_capture(&inspect, env, 0).unwrap(),
                Some(first)
            );
            assert_eq!(
                workspace.env_capture_callable(&inspect, env, 0).unwrap(),
                Some(callable)
            );
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn persistent_environments_preserve_extreme_slots_nested_options_and_parent_snapshots() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let first = workspace
        .value_created(&budget, Site::new(module, Span::new(1, 2)), None)
        .unwrap();
    let second = workspace
        .value_created(&budget, Site::new(module, Span::new(2, 3)), None)
        .unwrap();

    let mut captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut captures, None, None)
        .unwrap();
    workspace
        .push_capture(&budget, &mut captures, first, None)
        .unwrap();
    let captured = workspace.env_from_capture_build(&budget, captures).unwrap();
    assert_eq!(
        workspace.env_capture(&budget, captured, 0).unwrap(),
        Some(None)
    );
    assert_eq!(
        workspace.env_capture(&budget, captured, 1).unwrap(),
        Some(first)
    );
    assert_eq!(workspace.env_capture(&budget, captured, 2).unwrap(), None);

    let parent = workspace
        .env_bind_local(&budget, captured, 0, first, 11)
        .unwrap();
    let parent = workspace
        .env_bind_local(&budget, parent, u32::MAX, second, 12)
        .unwrap();
    let child = workspace
        .env_set_local_value(&budget, parent, 0, second)
        .unwrap();
    let child = workspace
        .env_set_capture_value(&budget, child, 0, second)
        .unwrap();

    assert_eq!(
        workspace.env_local(&budget, parent, 0).unwrap(),
        Some(first)
    );
    assert_eq!(
        workspace.env_local(&budget, parent, u32::MAX).unwrap(),
        Some(second)
    );
    assert_eq!(
        workspace.env_local(&budget, child, 0).unwrap(),
        Some(second)
    );
    assert_eq!(
        workspace.env_local_born(&budget, child, 0).unwrap(),
        Some(11)
    );
    assert_eq!(
        workspace.env_capture(&budget, parent, 0).unwrap(),
        Some(None)
    );
    assert_eq!(
        workspace.env_capture(&budget, child, 0).unwrap(),
        Some(second)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

struct EnvMergeCase {
    workspace: Workspace<'static>,
    left: EnvId,
    right: EnvId,
    left_value: ValueId,
    right_value: ValueId,
}

fn env_merge_case() -> EnvMergeCase {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let left_value = workspace
        .value_created(&budget, Site::new(module, Span::new(1, 2)), None)
        .unwrap();
    let right_value = workspace
        .value_created(&budget, Site::new(module, Span::new(2, 3)), None)
        .unwrap();

    let mut left_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut left_captures, left_value, None)
        .unwrap();
    let left = workspace
        .env_from_capture_build(&budget, left_captures)
        .unwrap();
    let left = workspace
        .env_bind_local(&budget, left, 9, left_value, 41)
        .unwrap();

    let mut right_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut right_captures, right_value, None)
        .unwrap();
    let right = workspace
        .env_from_capture_build(&budget, right_captures)
        .unwrap();
    let right = workspace
        .env_bind_local(&budget, right, 9, right_value, 99)
        .unwrap();

    EnvMergeCase {
        workspace,
        left,
        right,
        left_value,
        right_value,
    }
}

fn assert_env_merge_parents(case: &EnvMergeCase) {
    let inspect = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        case.workspace.env_local(&inspect, case.left, 9).unwrap(),
        Some(case.left_value)
    );
    assert_eq!(
        case.workspace
            .env_local_born(&inspect, case.left, 9)
            .unwrap(),
        Some(41)
    );
    assert_eq!(
        case.workspace.env_capture(&inspect, case.left, 0).unwrap(),
        Some(case.left_value)
    );
    assert_eq!(
        case.workspace.env_local(&inspect, case.right, 9).unwrap(),
        Some(case.right_value)
    );
    assert_eq!(
        case.workspace.env_capture(&inspect, case.right, 0).unwrap(),
        Some(case.right_value)
    );
}

fn assert_merged_environment(case: &EnvMergeCase, merged: EnvId) {
    let inspect = CompilerControl::new(CompilerProfile::default());
    assert!(
        case.workspace
            .env_local(&inspect, merged, 9)
            .unwrap()
            .flatten()
            .is_some()
    );
    assert_eq!(
        case.workspace.env_local_born(&inspect, merged, 9).unwrap(),
        Some(41)
    );
    assert!(
        case.workspace
            .env_capture(&inspect, merged, 0)
            .unwrap()
            .flatten()
            .is_some()
    );
    assert_env_merge_parents(case);
}

#[test]
fn environment_merge_has_exact_and_one_under_resource_boundaries() {
    let mut measured_case = env_merge_case();
    let measured = CompilerControl::new(CompilerProfile::default());
    let merged = measured_case
        .workspace
        .env_merge(&measured, measured_case.left, measured_case.right)
        .unwrap();
    assert_merged_environment(&measured_case, merged);
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, measured_case.workspace, Ok(())).unwrap();

    let mut exact_case = env_merge_case();
    let exact = limited(usage.work, usage.storage, 0);
    let merged = exact_case
        .workspace
        .env_merge(&exact, exact_case.left, exact_case.right)
        .unwrap();
    assert_merged_environment(&exact_case, merged);
    assert_eq!(exact.usage(), usage);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, exact_case.workspace, Ok(())).unwrap();

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let mut case = env_merge_case();
        let envs = case.workspace.env_count();
        assert!(matches!(
            case.workspace.env_merge(&budget, case.left, case.right),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(case.workspace.env_count(), envs);
        assert_env_merge_parents(&case);
        let cleanup = CompilerControl::new(CompilerProfile::default());
        retire::finish(&cleanup, case.workspace, Ok(())).unwrap();
    }
}

#[test]
fn environment_merge_handles_every_abnormal_wrapper_boundary() {
    let mut success_case = env_merge_case();
    let success = PollBudget::new();
    success_case
        .workspace
        .env_merge(&success, success_case.left, success_case.right)
        .unwrap();
    let polls = success.polls.get();
    assert!(polls > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, success_case.workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let mut case = env_merge_case();
            let envs = case.workspace.env_count();
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                case.workspace
                    .env_merge(&budget, case.left, case.right)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert_eq!(case.workspace.env_count(), envs);
            assert_env_merge_parents(&case);
            let cleanup = CompilerControl::new(CompilerProfile::default());
            retire::finish(&cleanup, case.workspace, Ok(())).unwrap();
        }
    }

    let mut success_case = env_merge_case();
    let success = AdmissionBudget::new(None);
    success_case
        .workspace
        .env_merge(&success, success_case.left, success_case.right)
        .unwrap();
    let admissions = success.seen.get();
    assert!(admissions > 0);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, success_case.workspace, Ok(())).unwrap();

    for target in 1..=admissions {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let mut case = env_merge_case();
            let envs = case.workspace.env_count();
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || {
                case.workspace
                    .env_merge(&budget, case.left, case.right)
                    .map(|_| ())
            });
            assert_eq!(budget.seen.get(), target);
            assert_eq!(case.workspace.env_count(), envs);
            assert_env_merge_parents(&case);
            let cleanup = CompilerControl::new(CompilerProfile::default());
            retire::finish(&cleanup, case.workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn environment_merge_keeps_capture_alignment_left_birth_and_fast_paths() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let module = ModuleId(world::STD_MODULES as u32);
    let first = workspace
        .value_created(&budget, Site::new(module, Span::new(1, 2)), None)
        .unwrap();
    let second = workspace
        .value_created(&budget, Site::new(module, Span::new(2, 3)), None)
        .unwrap();

    let mut left_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut left_captures, first, None)
        .unwrap();
    workspace
        .push_capture(&budget, &mut left_captures, None, None)
        .unwrap();
    let left = workspace
        .env_from_capture_build(&budget, left_captures)
        .unwrap();
    let left = workspace
        .env_bind_local(&budget, left, 9, first, 41)
        .unwrap();

    let mut right_captures = workspace.begin_captures(&budget).unwrap();
    workspace
        .push_capture(&budget, &mut right_captures, second, None)
        .unwrap();
    let right = workspace
        .env_from_capture_build(&budget, right_captures)
        .unwrap();
    let right = workspace
        .env_bind_local(&budget, right, 9, second, 99)
        .unwrap();

    let before = (workspace.local_binding_count(), workspace.env_count());
    assert_eq!(workspace.env_merge(&budget, left, left).unwrap(), left);
    assert_eq!(
        (workspace.local_binding_count(), workspace.env_count()),
        before
    );
    assert_eq!(workspace.env_merge(&budget, None, right).unwrap(), right);

    let merged = workspace.env_merge(&budget, left, right).unwrap();
    assert_eq!(
        workspace.env_local_born(&budget, merged, 9).unwrap(),
        Some(41)
    );
    assert!(workspace.env_capture(&budget, merged, 0).unwrap().is_some());
    assert_eq!(
        workspace.env_capture(&budget, merged, 1).unwrap(),
        Some(None)
    );
    assert_eq!(workspace.env_capture(&budget, merged, 2).unwrap(), None);
    assert_eq!(
        workspace.env_capture(&budget, left, 0).unwrap(),
        Some(first)
    );
    assert_eq!(
        workspace.env_capture(&budget, right, 0).unwrap(),
        Some(second)
    );
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

#[test]
fn every_point_environment_update_poll_preserves_the_parent_root() {
    fn fixture(
        budget: &dyn Budget,
    ) -> Result<(Workspace<'static>, EnvId, ValueId, ValueId), CompilerError> {
        let mut workspace = Workspace::new(budget)?;
        let module = ModuleId(world::STD_MODULES as u32);
        let first = workspace.value_created(budget, Site::new(module, Span::new(1, 2)), None)?;
        let second = workspace.value_created(budget, Site::new(module, Span::new(2, 3)), None)?;
        let env = workspace.env_bind_local(budget, None, 7, first, 1)?;
        Ok((workspace, env, first, second))
    }

    let budget = PollBudget::new();
    let (mut workspace, env, _, second) = fixture(&budget).unwrap();
    budget.reset(None);
    workspace
        .env_set_local_value(&budget, env, 7, second)
        .unwrap();
    let polls = budget.polls.get();
    assert!(polls > 1);
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let (mut workspace, env, first, second) = fixture(&budget).unwrap();
            let state = (
                workspace.local_binding_count(),
                workspace.env_count(),
                workspace.env_capacities(),
            );
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_set_local_value(&budget, env, 7, second)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert_eq!(
                (
                    workspace.local_binding_count(),
                    workspace.env_count(),
                    workspace.env_capacities(),
                ),
                state
            );
            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(workspace.env_local(&inspect, env, 7).unwrap(), Some(first));
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}

#[test]
fn every_capture_callable_update_poll_preserves_the_parent_root() {
    fn fixture(
        budget: &dyn Budget,
    ) -> Result<(Workspace<'static>, EnvId, CallableValueId, CallableValueId), CompilerError> {
        let mut workspace = Workspace::new(budget)?;
        let original = workspace.callable_single(budget, CallableTarget::Named(FnId(0)))?;
        let replacement =
            workspace.callable_single(budget, CallableTarget::Builtin(BuiltinId(0)))?;
        let mut captures = workspace.begin_captures(budget)?;
        workspace.push_capture(budget, &mut captures, None, original)?;
        let env = workspace.env_from_capture_build(budget, captures)?;
        Ok((workspace, env, original, replacement))
    }

    let budget = PollBudget::new();
    let (mut workspace, env, original, replacement) = fixture(&budget).unwrap();
    budget.reset(None);
    let updated = workspace
        .env_set_capture_callable(&budget, env, 0, replacement)
        .unwrap();
    let polls = budget.polls.get();
    assert!(polls > 1);
    assert_eq!(
        workspace.env_capture_callable(&budget, env, 0).unwrap(),
        Some(original)
    );
    assert_eq!(
        workspace.env_capture_callable(&budget, updated, 0).unwrap(),
        Some(replacement)
    );
    let cleanup = CompilerControl::new(CompilerProfile::default());
    retire::finish(&cleanup, workspace, Ok(())).unwrap();

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let (mut workspace, env, original, replacement) = fixture(&budget).unwrap();
            let state = (
                workspace.local_binding_count(),
                workspace.env_count(),
                workspace.env_capacities(),
            );
            budget.reset(Some((target, stop)));
            assert_stop(stop, || {
                workspace
                    .env_set_capture_callable(&budget, env, 0, replacement)
                    .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert_eq!(
                (
                    workspace.local_binding_count(),
                    workspace.env_count(),
                    workspace.env_capacities(),
                ),
                state
            );
            let inspect = CompilerControl::new(CompilerProfile::default());
            assert_eq!(
                workspace.env_capture_callable(&inspect, env, 0).unwrap(),
                Some(original)
            );
            retire::finish(&inspect, workspace, Ok(())).unwrap();
        }
    }
}

#[derive(Clone, Copy)]
struct PatternBindObservation {
    locals: usize,
    envs: usize,
    bound: bool,
}

fn bind_tuple_pattern(
    budget: &dyn Budget,
    fixture: &mut Fixture,
) -> Result<PatternBindObservation, CompilerError> {
    let (module, pat) = {
        let info = fixture
            .world
            .fns
            .iter()
            .find(|info| info.name == "main")
            .unwrap();
        let module = info.module;
        let ast = fixture.modules[module.0 as usize - world::STD_MODULES].ast();
        let ExprKind::Block(body) = &ast.expr(info.body).kind else {
            panic!("main body");
        };
        let StmtKind::Let { target, .. } = &body.stmts[0].kind else {
            panic!("tuple binding");
        };
        (module, *target)
    };
    let modules: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut outputs = Outputs::new(&setup, fixture.tables.len()).unwrap();
    let mut workspace = Workspace::new(&setup).unwrap();
    let value = workspace.value_unknown(&setup).unwrap();
    let result = {
        let mut checker = Checker {
            budget,
            world: &fixture.world,
            modules: &modules,
            tables: &fixture.tables,
            effects: &fixture.effects,
            workspace: &mut workspace,
            outputs: &mut outputs,
            reads: None,
            recorded: None,
            bindings: None,
        };
        checker.bind_pattern(module, pat, value, None, 7)
    };
    if result.is_err() {
        assert_eq!(workspace.local_binding_count(), 0);
        assert_eq!(workspace.env_count(), 0);
    }
    let result = result.map(|env| PatternBindObservation {
        locals: workspace.local_binding_count(),
        envs: workspace.env_count(),
        bound: env.is_some(),
    });
    let cleanup = CompilerControl::new(CompilerProfile::default());
    let result = retire::finish(&cleanup, workspace, result);
    assert!(matches!(
        outputs.reject(&cleanup, CompilerError::Invalidated),
        CompilerError::Invalidated
    ));
    result
}

const TUPLE_BINDING: &str = r#"
fn main() {
    let (a, b, c, d, e, f, g, h) = (1, 2, 3, 4, 5, 6, 7, 8)
}
"#;

#[test]
fn tuple_pattern_batch_handles_every_poll_and_exact_resource_boundary() {
    let success = PollBudget::new();
    let mut fixture = Fixture::new(TUPLE_BINDING);
    let observation = bind_tuple_pattern(&success, &mut fixture).unwrap();
    assert_eq!(observation.locals, 8);
    assert_eq!(observation.envs, 1);
    assert!(observation.bound);
    let polls = success.polls.get();
    assert!(polls > 20);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            let mut fixture = Fixture::new(TUPLE_BINDING);
            let before = fixture.diagnostics();
            assert_stop(stop, || {
                bind_tuple_pattern(&budget, &mut fixture).map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(fixture.diagnostics(), before);
            assert!(fixture.storage_is_unpublished());
        }
    }

    let measured = CompilerControl::new(CompilerProfile::default());
    let mut fixture = Fixture::new(TUPLE_BINDING);
    bind_tuple_pattern(&measured, &mut fixture).unwrap();
    let usage = measured.usage();
    let exact = limited(usage.work, usage.storage, 0);
    let mut fixture = Fixture::new(TUPLE_BINDING);
    bind_tuple_pattern(&exact, &mut fixture).unwrap();
    assert_eq!(exact.usage(), usage);

    for budget in [
        limited(usage.work - 1, usage.storage, 0),
        limited(usage.work, usage.storage - 1, 0),
    ] {
        let mut fixture = Fixture::new(TUPLE_BINDING);
        let before = fixture.diagnostics();
        assert!(matches!(
            bind_tuple_pattern(&budget, &mut fixture),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(fixture.diagnostics(), before);
        assert!(fixture.storage_is_unpublished());
    }
}

#[test]
fn every_representative_flat_owner_is_admitted_before_abnormal_exit() {
    let success = AdmissionBudget::new(None);
    storage_fixture(&success).unwrap();
    let admissions = success.admitted.borrow().clone();
    assert!(admissions.len() > 40);
    assert!(admissions.iter().all(|work| *work > 0));
    assert_eq!(admissions[0], EMPTY_WORKSPACE_RETIREMENT);

    for target in 1..=admissions.len() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new(Some((target, stop)));
            assert_stop(stop, || storage_fixture(&budget));
            assert_eq!(budget.seen.get(), target);
            assert_eq!(budget.admitted.borrow().as_slice(), &admissions[..target]);
        }
    }
}

#[test]
fn every_representative_workspace_poll_handles_abnormal_exit() {
    let success = PollBudget::new();
    storage_fixture(&success).unwrap();
    let polls = success.polls.get();
    assert!(polls > 40);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            budget.reset(Some((target, stop)));
            assert_stop(stop, || storage_fixture(&budget));
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
        }
    }
}

const ALIASED: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi"
);

#[derive(Debug, PartialEq, Eq)]
struct FullPassPhaseUsage {
    outputs_construction: CompilerUsage,
    workspace_construction: CompilerUsage,
    channel_shapes: CompilerUsage,
    deterministic_reach: CompilerUsage,
    checker_scan: CompilerUsage,
    workspace_retirement: CompilerUsage,
    output_publication: CompilerUsage,
}

impl FullPassPhaseUsage {
    fn total(&self) -> CompilerUsage {
        [
            self.outputs_construction,
            self.workspace_construction,
            self.channel_shapes,
            self.deterministic_reach,
            self.checker_scan,
            self.workspace_retirement,
            self.output_publication,
        ]
        .into_iter()
        .try_fold(CompilerUsage::default(), CompilerUsage::checked_add)
        .expect("full-pass phase usage overflow")
    }
}

fn full_pass_phase_usage(fixture: &mut Fixture) -> (FullPassPhaseUsage, usize) {
    let Fixture {
        modules: module_data,
        world,
        tables,
        storage,
        effects,
    } = fixture;
    let modules: Vec<_> = module_data
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let outputs_control = CompilerControl::new(CompilerProfile::default());
    let workspace_control = CompilerControl::new(CompilerProfile::default());
    let shapes_control = CompilerControl::new(CompilerProfile::default());
    let reach_control = CompilerControl::new(CompilerProfile::default());
    let scan_control = CompilerControl::new(CompilerProfile::default());
    let retirement_control = CompilerControl::new(CompilerProfile::default());
    let publication_control = CompilerControl::new(CompilerProfile::default());

    let mut outputs = Outputs::new(&outputs_control, tables.len()).unwrap();
    let mut workspace = Workspace::new(&workspace_control).unwrap();
    ChannelShapes::solve(&shapes_control, world, &mut workspace, None).unwrap();
    deterministic_reach(
        &reach_control,
        world,
        &modules,
        tables,
        &mut workspace,
        None,
    )
    .unwrap();
    {
        let mut checker = Checker {
            budget: &scan_control,
            world,
            modules: &modules,
            tables,
            effects,
            workspace: &mut workspace,
            outputs: &mut outputs,
            reads: None,
            recorded: None,
            bindings: None,
        };
        checker.scan().unwrap();
    }
    let scalar_roots = workspace
        .types
        .values
        .iter()
        .filter(|ty| {
            matches!(
                ty,
                Ty::Int
                    | Ty::Float
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Never
                    | Ty::Error
                    | Ty::Param(_)
                    | Ty::Var(_)
            )
        })
        .count();
    retire::finish(&retirement_control, workspace, Ok(())).unwrap();
    outputs
        .publish(&publication_control, tables, storage)
        .unwrap();

    (
        FullPassPhaseUsage {
            outputs_construction: outputs_control.usage(),
            workspace_construction: workspace_control.usage(),
            channel_shapes: shapes_control.usage(),
            deterministic_reach: reach_control.usage(),
            checker_scan: scan_control.usage(),
            workspace_retirement: retirement_control.usage(),
            output_publication: publication_control.usage(),
        },
        scalar_roots,
    )
}

fn determinism_usage(work: u64, storage: u64, diagnostics: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        diagnostics,
        ..CompilerUsage::default()
    }
}

#[test]
fn full_pass_phase_bills_compose_to_the_integrated_total() {
    let mut fixture = Fixture::new(ALIASED);
    let mut slices = 0;
    for (module, tables) in fixture.modules.iter().zip(&fixture.tables) {
        for (index, expr) in module.ast().exprs.iter().enumerate() {
            let id = ExprId(index.try_into().unwrap());
            if tables.index_kind.get(&id) != Some(&super::super::IndexKind::ListSlice)
                || !tables.linear_temps.contains_key(&id)
            {
                continue;
            }
            let ExprKind::Index { base, .. } = expr.kind else {
                unreachable!("a checked slice belongs to an index expression")
            };
            let slot = tables.linear_temps[&base];
            for plans in [&tables.drops, &tables.unwind_drops] {
                let drop = plans[&expr.span]
                    .iter()
                    .find(|drop| drop.slot == slot)
                    .unwrap();
                assert_eq!(drop.ty, Ty::List(Box::new(Ty::Param(0))));
                assert!(drop.moved.is_empty());
            }
            slices += 1;
        }
    }
    assert_eq!(slices, 1);
    let mut cursor = None;
    for (module_index, (module, tables)) in fixture.modules.iter().zip(&fixture.tables).enumerate()
    {
        for expr in &module.ast().exprs {
            let ExprKind::Block(block) = &expr.kind else {
                continue;
            };
            for statement in &block.stmts {
                let ast::StmtKind::Loop(ast::LoopKind::Iter {
                    inout: false,
                    iterable,
                    ..
                }) = statement.kind
                else {
                    continue;
                };
                if !tables.linear_exprs.contains_key(&iterable) {
                    continue;
                }
                let slot = tables.iter_slots[&iterable];
                let drops = &tables.drops[&statement.span];
                assert_eq!(drops.len(), 1);
                assert_eq!(drops[0].slot, slot);
                assert_eq!(drops[0].ty, Ty::List(Box::new(Ty::Param(0))));
                assert!(drops[0].moved.is_empty());
                assert!(
                    tables
                        .unwind_drops
                        .get(&statement.span)
                        .is_none_or(|drops| drops.iter().all(|drop| drop.slot != slot))
                );
                assert!(cursor.replace((module_index, statement.span)).is_none());
            }
        }
    }
    let (cursor_module, cursor_span) = cursor.expect("the prelude map cursor");
    let (usage, scalar_roots) = full_pass_phase_usage(&mut fixture);
    assert_eq!(scalar_roots, 70);
    let expected = FullPassPhaseUsage {
        outputs_construction: determinism_usage(15, 224, 0),
        workspace_construction: determinism_usage(74, 2_368, 0),
        channel_shapes: determinism_usage(1_072, 16_424, 0),
        deterministic_reach: determinism_usage(1_514, 19_040, 0),
        checker_scan: determinism_usage(117_451, 1_342_644, 1),
        workspace_retirement: determinism_usage(19_987, 6_528, 0),
        output_publication: determinism_usage(19, 32, 0),
    };
    assert_eq!(usage, expected);
    assert_eq!(expected.total(), determinism_usage(140_132, 1_387_260, 1));
    assert_eq!(
        fixture.diagnostics()[0].code,
        "deterministic-channel-aliased"
    );
    let mut without_cursor = Fixture::new(ALIASED);
    assert_eq!(
        without_cursor.tables[cursor_module]
            .drops
            .remove(&cursor_span)
            .unwrap()
            .len(),
        1
    );
    let (prior, scalar_roots) = full_pass_phase_usage(&mut without_cursor);
    assert_eq!(scalar_roots, 69);
    let expected_prior = FullPassPhaseUsage {
        checker_scan: determinism_usage(117_314, 1_340_972, 1),
        workspace_retirement: determinism_usage(19_973, 6_304, 0),
        ..expected
    };
    assert_eq!(prior, expected_prior);
    assert_eq!(prior.total(), determinism_usage(139_981, 1_385_364, 1));
}

#[test]
fn full_pass_has_fixed_exact_and_one_under_resource_boundaries() {
    const WORK: u64 = 140_132;
    const STORAGE: u64 = 1_387_260;
    const DIAGNOSTICS: u64 = 1;

    let measured = CompilerControl::new(CompilerProfile::default());
    let mut fixture = Fixture::new(ALIASED);
    fixture.run(&measured).unwrap();
    assert_eq!(
        measured.usage(),
        CompilerUsage {
            work: WORK,
            storage: STORAGE,
            diagnostics: DIAGNOSTICS,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        fixture.diagnostics()[0].code,
        "deterministic-channel-aliased"
    );

    let exact = limited(WORK, STORAGE, DIAGNOSTICS);
    let mut fixture = Fixture::new(ALIASED);
    fixture.run(&exact).unwrap();
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: WORK,
            storage: STORAGE,
            diagnostics: DIAGNOSTICS,
            ..CompilerUsage::default()
        }
    );

    for budget in [
        limited(WORK - 1, STORAGE, DIAGNOSTICS),
        limited(WORK, STORAGE - 1, DIAGNOSTICS),
        limited(WORK, STORAGE, DIAGNOSTICS - 1),
    ] {
        let mut fixture = Fixture::new(ALIASED);
        let before = fixture.diagnostics();
        assert!(matches!(
            fixture.run(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(fixture.diagnostics(), before);
        assert!(fixture.storage_is_unpublished());
    }
}

fn source_diagnostics(source: &str) -> Vec<Diagnostic> {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    crate::project::check_modules(&modules, 0)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|table| table.diagnostics.iter().cloned())
        .collect()
}

fn codes(source: &str) -> Vec<&'static str> {
    source_diagnostics(source)
        .into_iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

#[test]
fn focused_language_rules_survive_the_flat_resource_control_port() {
    let loop_shared = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/a_loop_spawn_is_one_owner_per_turn-01.wzi"
    );
    let loop_fresh = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/a_loop_spawn_is_one_owner_per_turn-02.wzi"
    );
    let alias_distinct = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-02.wzi"
    );
    let callback = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/concrete_callbacks_keep_their_exact_owner_facts-01.wzi"
    );
    let map = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/duplicate_map_key_cleanup_has_the_task_owner_that_runs_it-01.wzi"
    );
    let cleanup = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/cleanup_projects_only_live_resource_leaves-01.wzi"
    );
    let panic_only = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-01.wzi"
    );
    let cancellation_cleanup = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/panic_only_cleanup_stays_outside_scope_facts-02.wzi"
    );

    assert!(codes(loop_shared).contains(&"nondeterministic-channel"));
    assert!(codes(loop_fresh).is_empty());
    assert!(codes(ALIASED).contains(&"deterministic-channel-aliased"));
    assert!(codes(alias_distinct).is_empty());
    assert!(codes(callback).is_empty());
    assert!(codes(map).contains(&"nondeterministic-channel"));
    assert!(codes(cleanup).is_empty());
    assert!(codes(panic_only).is_empty());
    assert!(codes(cancellation_cleanup).contains(&"nondeterministic-driver"));
}

#[test]
fn nested_map_entries_do_not_join_outer_duplicate_key_cleanup() {
    let source = r#"
resource Marker {
    channel: Channel<Int>
}

fn close(Marker(channel: channel): Marker) {
    channel.send(1)
}

fn consume(Marker(channel: _channel): Marker) {}

fn consume_map(input: Map<Int, Marker?>) {
    var map = input
    match map.remove(1) {
        Some(Some(marker)) => consume(marker)
        Some(None) => {}
        None => {}
    }
}

fn main() {
    let displaced: Channel<Int> = channel(2)
    let retained: Channel<Int> = channel(2)
    scope deterministic {
        let builder = spawn {
            var map: Map<Int, Map<Int, Marker?>> = [
                1: [1: Some(Marker(channel: displaced))],
                1: [1: Some(Marker(channel: retained))],
            ]
            match map.remove(1) {
                Some(inner) => consume_map(inner)
                None => {}
            }
        }
        let displaced_worker = spawn displaced.send(2)
        let retained_worker = spawn retained.send(2)
        builder.join()
        displaced_worker.join()
        retained_worker.join()
    }
}
"#;

    let diagnostics = source_diagnostics(source);
    let conflicts: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "nondeterministic-channel")
        .collect();
    assert_eq!(conflicts.len(), 1, "{diagnostics:#?}");
    assert!(
        conflicts[0]
            .labels
            .iter()
            .any(|label| label.span.text(source).contains("displaced.send(2)")),
        "{diagnostics:#?}"
    );
    assert!(
        conflicts[0]
            .labels
            .iter()
            .all(|label| !label.span.text(source).contains("retained.send(2)")),
        "{diagnostics:#?}"
    );
}

#[test]
fn repeated_analysis_publishes_identical_diagnostics() {
    let mut first = Fixture::new(ALIASED);
    let first_budget = CompilerControl::new(CompilerProfile::default());
    first.run(&first_budget).unwrap();

    let mut second = Fixture::new(ALIASED);
    let second_budget = CompilerControl::new(CompilerProfile::default());
    second.run(&second_budget).unwrap();

    assert_eq!(first.diagnostics(), second.diagnostics());
    assert_eq!(first_budget.usage(), second_budget.usage());
}

#[derive(Clone, Copy)]
struct ExternalObservation {
    value: bool,
    known: usize,
    field: Option<u32>,
    terminal: bool,
    external_path_matches: bool,
    paths_ordered: bool,
    sequential_fields: bool,
    all_terminal: bool,
    routes: [(u32, u8); 4],
    usage: CompilerUsage,
}

fn observe_external_value(
    budget: &dyn Budget,
    control: &CompilerControl,
    fixture: &mut Fixture,
    ty: &Ty,
    ready: impl FnOnce(),
) -> Result<ExternalObservation, CompilerError> {
    let modules: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast()))
        .collect();
    let outputs = Outputs::new(budget, fixture.tables.len())?;
    let mut workspace = match Workspace::new(budget) {
        Ok(workspace) => workspace,
        Err(error) => return Err(outputs.reject(budget, error)),
    };
    let mut outputs = outputs;
    let result = (|| {
        ChannelShapes::solve(budget, &fixture.world, &mut workspace, None)?;
        ready();
        let before = control.usage();
        let value = {
            let mut checker = Checker {
                budget,
                world: &fixture.world,
                modules: &modules,
                tables: &fixture.tables,
                effects: &fixture.effects,
                workspace: &mut workspace,
                outputs: &mut outputs,
                reads: None,
                recorded: None,
                bindings: None,
            };
            checker.external_value(
                ty,
                Site::new(ModuleId(world::STD_MODULES as u32), Span::new(0, 1)),
            )?
        };
        let usage = control
            .usage()
            .checked_sub(before)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let mut known = 0;
        let mut field = None;
        let mut terminal = false;
        let mut external_path_matches = true;
        let mut paths_ordered = true;
        let mut sequential_fields = true;
        let mut all_terminal = true;
        let mut previous = None;
        let mut routes = [(u32::MAX, u8::MAX); 4];
        for (path, channel) in workspace.value_known_entries(value) {
            known += 1;
            if let Some(previous) = previous {
                paths_ordered &= workspace.path_cmp(budget, previous, path)? == Ordering::Less;
            }
            previous = Some(path);
            let root = workspace.path_first(path);
            let tail = workspace.path_tail(path);
            sequential_fields &=
                matches!(root, Some(Projection::Field(field)) if field as usize == known - 1);
            all_terminal &= tail.is_none();
            if let Some(Projection::Field(field)) = root {
                let child = match workspace.path_first(tail) {
                    None => 0,
                    Some(Projection::Element(_)) => 1,
                    Some(Projection::MapKey(_)) => 2,
                    Some(Projection::TaskResult) => 3,
                    Some(Projection::Field(_) | Projection::Variant(_)) => 4,
                };
                if known <= routes.len() {
                    routes[known - 1] = (field, child);
                }
            }
            external_path_matches &= match channel {
                ChannelId::External {
                    path: channel_path, ..
                } => workspace.path_cmp(budget, path, channel_path)? == Ordering::Equal,
                ChannelId::Created { .. } => false,
            };
            if known == 1 {
                field = match workspace.path_first(path) {
                    Some(Projection::Field(field)) => Some(field),
                    _ => None,
                };
                terminal = workspace.path_tail(path).is_none();
            }
        }
        Ok(ExternalObservation {
            value: value.is_some(),
            known,
            field,
            terminal,
            external_path_matches,
            paths_ordered,
            sequential_fields,
            all_terminal,
            routes,
            usage,
        })
    })();
    match retire::finish(budget, workspace, result) {
        Ok(observation) => {
            outputs.publish(budget, &mut fixture.tables, &fixture.storage)?;
            Ok(observation)
        }
        Err(error) => Err(outputs.reject(budget, error)),
    }
}

#[test]
fn external_projection_prunes_channel_free_and_mixed_tuple_fields() {
    const SMALL: usize = 256;
    const LARGE: usize = 1_024;

    let plain = Ty::Tuple(vec![Ty::Bool; LARGE]);
    let plain_budget = CompilerControl::new(CompilerProfile::default());
    let mut plain_fixture = Fixture::new("fn main() {}");
    let plain = observe_external_value(
        &plain_budget,
        &plain_budget,
        &mut plain_fixture,
        &plain,
        || {},
    )
    .unwrap();
    assert!(!plain.value);
    assert_eq!(plain.known, 0);

    let mixed = |width: usize| {
        let mut parts = vec![Ty::Bool; width];
        parts[width / 2] = Ty::Chan(Box::new(Ty::Int));
        Ty::Tuple(parts)
    };
    let small_ty = mixed(SMALL);
    let small_budget = CompilerControl::new(CompilerProfile::default());
    let mut small_fixture = Fixture::new("fn main() {}");
    let small = observe_external_value(
        &small_budget,
        &small_budget,
        &mut small_fixture,
        &small_ty,
        || {},
    )
    .unwrap();
    let large_ty = mixed(LARGE);
    let large_budget = CompilerControl::new(CompilerProfile::default());
    let mut large_fixture = Fixture::new("fn main() {}");
    let large = observe_external_value(
        &large_budget,
        &large_budget,
        &mut large_fixture,
        &large_ty,
        || {},
    )
    .unwrap();

    for (width, observation) in [(SMALL, &small), (LARGE, &large)] {
        assert!(observation.value);
        assert_eq!(observation.known, 1);
        assert_eq!(observation.field, Some((width / 2) as u32));
        assert!(observation.terminal);
        assert!(observation.external_path_matches);
        assert!(observation.paths_ordered);
    }
    assert!(large.usage.work < small.usage.work * 6);
    assert!(large.usage.storage < small.usage.storage * 6);
}

#[test]
fn wide_external_channel_tuples_have_linear_cost_and_canonical_routes() {
    const SMALL: usize = 32;
    const LARGE: usize = 128;

    let run = |width: usize| {
        let ty = Ty::Tuple((0..width).map(|_| Ty::Chan(Box::new(Ty::Int))).collect());
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut fixture = Fixture::new("fn main() {}");
        observe_external_value(&budget, &budget, &mut fixture, &ty, || {}).unwrap()
    };

    let small = run(SMALL);
    let large = run(LARGE);
    for (width, observation) in [(SMALL, &small), (LARGE, &large)] {
        assert!(observation.value);
        assert_eq!(observation.known, width);
        assert!(observation.sequential_fields);
        assert!(observation.all_terminal);
        assert!(observation.paths_ordered);
        assert!(observation.external_path_matches);
    }
    assert!(large.usage.work < small.usage.work * 6);
    assert!(large.usage.storage < small.usage.storage * 6);
}

#[test]
fn external_projection_emits_map_and_task_routes_in_structural_order() {
    let channel = || Ty::Chan(Box::new(Ty::Int));
    let ty = Ty::Tuple(vec![
        channel(),
        Ty::Map(Box::new(channel()), Box::new(channel())),
        Ty::Task(Box::new(channel())),
    ]);
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut fixture = Fixture::new("fn main() {}");
    let observation = observe_external_value(&budget, &budget, &mut fixture, &ty, || {}).unwrap();

    assert_eq!(observation.known, 4);
    assert_eq!(observation.routes, [(0, 0), (1, 1), (1, 2), (2, 3)]);
    assert!(observation.paths_ordered);
    assert!(observation.external_path_matches);
}

#[test]
fn structurally_equal_paths_deduplicate_without_identity() {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    let result = (|| {
        let left_tail = workspace.path_prepend(&budget, Projection::Field(7), None)?;
        let left =
            workspace.path_prepend(&budget, Projection::Element(IndexKey::Any), left_tail)?;
        let right_tail = workspace.path_prepend(&budget, Projection::Field(7), None)?;
        let right =
            workspace.path_prepend(&budget, Projection::Element(IndexKey::Any), right_tail)?;
        assert_eq!(workspace.path_cmp(&budget, left, right)?, Ordering::Equal);

        let site = Site::new(ModuleId(world::STD_MODULES as u32), Span::new(0, 1));
        let mut value = workspace.begin_value();
        workspace.value_push_external(&budget, &mut value, site, left)?;
        workspace.value_push_external(&budget, &mut value, site, right)?;
        let value = workspace.finish_value_build(&budget, value)?;
        assert_eq!(workspace.value_known_entries(value).count(), 1);
        Ok(())
    })();
    retire::finish(&budget, workspace, result).unwrap();
}

#[test]
fn external_projection_handles_every_poll_on_abnormal_exit() {
    let ty = Ty::Tuple(vec![
        Ty::Chan(Box::new(Ty::Int)),
        Ty::Chan(Box::new(Ty::Int)),
    ]);
    let success = PollBudget::new();
    let mut fixture = Fixture::new("fn main() {}");
    observe_external_value(&success, &success.control, &mut fixture, &ty, || {
        success.reset(None);
    })
    .unwrap();
    let polls = success.polls.get();
    assert!(polls > 10);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let mut fixture = Fixture::new("fn main() {}");
            let before = fixture.diagnostics();
            assert_stop(stop, || {
                observe_external_value(&budget, &budget.control, &mut fixture, &ty, || {
                    budget.reset(Some((target, stop)));
                })
                .map(|_| ())
            });
            assert!(budget.triggered.get());
            assert!(budget.polls.get() >= target);
            assert_eq!(fixture.diagnostics(), before);
            assert!(fixture.storage_is_unpublished());
        }
    }
}

#[test]
fn external_shape_pruning_observes_cancellation() {
    let ty = Ty::Tuple(vec![Ty::Bool; 64]);
    let budget = PollBudget::new();
    let mut fixture = Fixture::new("fn main() {}");
    let result = observe_external_value(&budget, &budget.control, &mut fixture, &ty, || {
        budget.reset(Some((2, InjectedStop::Cancel)));
    });
    assert!(matches!(result, Err(CompilerError::Cancelled)));
    assert!(budget.triggered.get());
}

#[test]
fn deep_types_and_callable_captures_use_the_ordinary_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let budget = CompilerControl::new(CompilerProfile::default());
            let mut workspace = Workspace::new(&budget).unwrap();
            let mut ty = Ty::Chan(Box::new(Ty::Int));
            for _ in 0..4_096 {
                ty = Ty::List(Box::new(ty));
            }
            assert!(ChannelShapes::may_hold(&budget, &workspace, &ty).unwrap());

            let module = ModuleId(world::STD_MODULES as u32);
            let mut callable = workspace
                .callable_single(&budget, CallableTarget::Named(FnId(0)))
                .unwrap();
            for depth in 0..4_096 {
                let mut captures = workspace.begin_captures(&budget).unwrap();
                workspace
                    .push_capture(&budget, &mut captures, None, callable)
                    .unwrap();
                callable = workspace
                    .callable_closure(&budget, module, ExprId(depth), captures)
                    .unwrap();
            }
            let (targets, unknown) = workspace.callable_info(callable);
            assert_eq!(targets.len, 1);
            assert!(!unknown);
            assert!(matches!(
                workspace.callable_target(targets, 0),
                CallableTarget::Closure {
                    expr: ExprId(4095),
                    ..
                }
            ));
            retire::finish(&budget, workspace, Ok(())).unwrap();
            drop(ty);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deeply_nested_borrowed_ast_keeps_helper_owner_semantics() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/determinism/channel_roles_flow_through_helpers_and_name_both_task_owners-01.wzi"
    );
    let fixture = Fixture::new(source);
    let mut asts: Vec<_> = fixture
        .modules
        .iter()
        .map(|module| (module.name.clone(), module.ast().clone()))
        .collect();
    let body_info = fixture
        .world
        .fns
        .iter()
        .find(|info| info.name == "produce")
        .unwrap();
    let module_index = body_info.module.0 as usize - world::STD_MODULES;
    let body = body_info.body;
    let mut inside = ExprId(asts[module_index].1.exprs.len() as u32);
    let original = asts[module_index].1.expr(body).clone();
    asts[module_index].1.exprs.push(original);
    for depth in 0..4_096 {
        let wrapper = ExprId(asts[module_index].1.exprs.len() as u32);
        asts[module_index].1.exprs.push(ast::Expr {
            kind: ExprKind::Block(ast::Block {
                stmts: Vec::new(),
                tail: Some(inside),
            }),
            span: Span::new(100_000 + depth * 2, 100_001 + depth * 2),
        });
        inside = wrapper;
    }
    asts[module_index].1.exprs[body.0 as usize].kind = ExprKind::Block(ast::Block {
        stmts: Vec::new(),
        tail: Some(inside),
    });
    let Fixture {
        world,
        tables,
        effects,
        ..
    } = fixture;

    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            let modules: Vec<_> = asts
                .iter()
                .map(|(name, module)| (name.clone(), module))
                .collect();
            let mut tables = tables;
            let storage = table_storage(tables.len());
            let budget = CompilerControl::new(CompilerProfile::default());
            check(&budget, &world, &modules, &mut tables, &storage, &effects).unwrap();
            let found: Vec<_> = tables
                .iter()
                .flat_map(|table| table.diagnostics.iter().map(|diagnostic| diagnostic.code))
                .collect();
            assert!(found.contains(&"nondeterministic-channel"), "{found:?}");
        })
        .unwrap()
        .join()
        .unwrap();
}
