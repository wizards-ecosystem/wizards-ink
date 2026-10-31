use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::traits::TraitSet;
use crate::check::transaction::retire::{self, Retirement};
use crate::check::types::{EnumId, ModuleId, StructId};
use crate::check::world::{EnumInfo, StructInfo};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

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

    fn arm(&self, target: Option<(usize, InjectedStop)>) {
        self.target.set(target);
        self.polls.set(0);
        self.triggered.set(false);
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
                    assert!(self.control.cancel_handle().cancel());
                    self.control.poll()
                }
                InjectedStop::Panic => panic!("injected shape-solver poll {target}"),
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
    limit: Cell<Option<u64>>,
    admitted: Cell<u64>,
}

impl AdmissionBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            limit: Cell::new(None),
            admitted: Cell::new(0),
        }
    }

    fn arm(&self, limit: Option<u64>) {
        self.limit.set(limit);
        self.admitted.set(0);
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
        let admitted = self
            .admitted
            .get()
            .checked_add(work)
            .ok_or_else(|| self.control.overflow_error())?;
        if self.limit.get().is_some_and(|limit| admitted > limit) {
            return Err(self.control.stop_error(CompilerError::Invalidated));
        }
        Budget::admit_retirement(&self.control, work)?;
        self.admitted.set(admitted);
        Ok(())
    }
}

fn empty_world() -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    world
}

fn structure(name: &str, generics: u32, fields: Vec<Ty>) -> StructInfo {
    StructInfo {
        module: ModuleId(0),
        name: name.into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics,
        generic_names: (0..generics).map(|index| format!("T{index}")).collect(),
        bounds: vec![TraitSet::new(); generics as usize],
        fields: fields
            .into_iter()
            .enumerate()
            .map(|(index, ty)| (format!("field{index}"), ty))
            .collect(),
        is_pub: false,
        is_opaque: false,
        is_resource: false,
        close: None,
        span: Span::new(0, 0),
    }
}

fn enumeration(name: &str, variants: Vec<Vec<Ty>>) -> EnumInfo {
    EnumInfo {
        module: ModuleId(0),
        name: name.into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 0,
        generic_names: Vec::new(),
        bounds: Vec::new(),
        variants: variants
            .into_iter()
            .enumerate()
            .map(|(index, fields)| (format!("Variant{index}"), fields))
            .collect(),
        labels: Vec::new(),
        is_pub: false,
        is_opaque: false,
        span: Span::new(0, 0),
    }
}

fn assert_struct_formula(workspace: &Workspace<'_>, index: usize, always: bool, params: &[u32]) {
    let formula = workspace.formula(workspace.struct_shapes.values[index]);
    assert_eq!(formula.always, always);
    assert_eq!(workspace.formula_params(formula), params);
}

fn solved(world: &World, check: impl FnOnce(&Workspace<'_>)) {
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut workspace = Workspace::new(&budget).unwrap();
    solve(&budget, world, &mut workspace, None).unwrap();
    check(&workspace);
    retire::finish(&budget, workspace, Ok(())).unwrap();
}

fn failure_world() -> World {
    let mut world = empty_world();
    world
        .structs
        .push(structure("Cycle", 0, vec![Ty::Enum(EnumId(0), Vec::new())]));
    world.structs.push(structure(
        "Dependent",
        0,
        vec![Ty::Struct(StructId(0), Vec::new())],
    ));
    world.enums.push(enumeration(
        "SeededCycle",
        vec![
            vec![Ty::Struct(StructId(0), Vec::new())],
            vec![Ty::Chan(Box::new(Ty::Int))],
        ],
    ));
    world
}

fn workspace_retirement(workspace: &Workspace<'_>) -> u64 {
    let probe = CompilerControl::new(CompilerProfile::default());
    workspace.retirement_work_in(&probe).unwrap()
}

fn assert_unpublished(workspace: &Workspace<'_>, baseline: u64) {
    assert!(workspace.struct_shapes.values.is_empty());
    assert!(workspace.enum_shapes.values.is_empty());
    assert_eq!(workspace_retirement(workspace), baseline);
}

fn assert_injected_result(
    stop: InjectedStop,
    result: std::thread::Result<Result<(), CompilerError>>,
) {
    match stop {
        InjectedStop::Error => assert_eq!(result.unwrap(), Err(CompilerError::Invalidated)),
        InjectedStop::Cancel => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        InjectedStop::Panic => assert!(result.is_err()),
    }
}

fn profile(work: u64, storage: u64) -> CompilerProfile {
    CompilerLimits {
        work,
        storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

fn metered_run(
    world: &World,
    profile: CompilerProfile,
) -> (Result<(), CompilerError>, CompilerUsage) {
    let budget = CompilerControl::new(profile);
    let result = match Workspace::new(&budget) {
        Ok(mut workspace) => {
            let result = solve(&budget, world, &mut workspace, None);
            retire::finish(&budget, workspace, result)
        }
        Err(error) => Err(error),
    };
    (result, budget.usage())
}

#[test]
fn reverse_declaration_chain_wakes_only_transitive_dependents() {
    let mut world = empty_world();
    world
        .structs
        .push(structure("Source", 0, vec![Ty::Chan(Box::new(Ty::Int))]));
    for index in 1..8 {
        world.structs.push(structure(
            "Link",
            0,
            vec![Ty::Struct(StructId(index - 1), Vec::new())],
        ));
    }

    solved(&world, |workspace| {
        assert_eq!(workspace.struct_shapes.values.len(), 8);
        for index in 0..8 {
            assert_struct_formula(workspace, index, true, &[]);
        }
    });
}

#[test]
fn cross_kind_cycle_reaches_the_seeded_least_fixed_point() {
    let mut world = empty_world();
    world.structs.push(structure(
        "StructCycle",
        0,
        vec![Ty::Enum(EnumId(0), Vec::new())],
    ));
    world.enums.push(enumeration(
        "EnumCycle",
        vec![
            vec![Ty::Struct(StructId(0), Vec::new())],
            vec![Ty::Chan(Box::new(Ty::Int))],
        ],
    ));

    solved(&world, |workspace| {
        assert_struct_formula(workspace, 0, true, &[]);
        let formula = workspace.formula(workspace.enum_shapes.values[0]);
        assert!(formula.always);
        assert!(workspace.formula_params(formula).is_empty());
    });
}

#[test]
fn wide_generic_formulas_are_mapped_deduplicated_and_ordered() {
    let mut world = empty_world();
    world.structs.push(structure(
        "Select",
        130,
        vec![Ty::Tuple(vec![
            Ty::Param(129),
            Ty::Param(0),
            Ty::Param(64),
            Ty::Param(64),
        ])],
    ));
    let mut args: Vec<_> = (0..130).map(|_| Ty::Int).collect();
    args[0] = Ty::Param(100);
    args[64] = Ty::Param(3);
    args[129] = Ty::Param(12);
    world
        .structs
        .push(structure("Apply", 130, vec![Ty::Struct(StructId(0), args)]));

    solved(&world, |workspace| {
        assert_struct_formula(workspace, 0, false, &[0, 64, 129]);
        assert_struct_formula(workspace, 1, false, &[3, 12, 100]);
    });
}

#[test]
fn nested_nominal_arguments_register_direct_wake_dependencies() {
    let mut world = empty_world();
    world
        .structs
        .push(structure("Source", 0, vec![Ty::Chan(Box::new(Ty::Int))]));
    world
        .structs
        .push(structure("Identity", 1, vec![Ty::Param(0)]));
    world.structs.push(structure(
        "Consumer",
        0,
        vec![Ty::Struct(
            StructId(1),
            vec![Ty::Struct(StructId(0), Vec::new())],
        )],
    ));

    solved(&world, |workspace| {
        assert_struct_formula(workspace, 0, true, &[]);
        assert_struct_formula(workspace, 1, false, &[0]);
        assert_struct_formula(workspace, 2, true, &[]);
    });
}

#[test]
fn every_solver_poll_is_atomic_on_error_cancellation_and_panic() {
    let world = failure_world();
    let polls = {
        let budget = PollBudget::new();
        let mut workspace = Workspace::new(&budget).unwrap();
        budget.arm(None);
        solve(&budget, &world, &mut workspace, None).unwrap();
        let polls = budget.polls.get();
        retire::finish(&budget, workspace, Ok(())).unwrap();
        polls
    };
    assert!(polls > 20);

    for target in 1..=polls {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollBudget::new();
            let mut workspace = Workspace::new(&budget).unwrap();
            let baseline = workspace_retirement(&workspace);
            budget.arm(Some((target, stop)));
            let result = catch_unwind(AssertUnwindSafe(|| {
                solve(&budget, &world, &mut workspace, None)
            }));

            assert!(budget.triggered.get(), "missed poll {target} for {stop:?}");
            assert_injected_result(stop, result);
            assert_unpublished(&workspace, baseline);
            match stop {
                InjectedStop::Error => {
                    assert_eq!(budget.poll(), Err(CompilerError::Invalidated));
                    assert_eq!(
                        retire::finish(
                            &budget,
                            workspace,
                            Err::<(), _>(CompilerError::Invalidated),
                        ),
                        Err(CompilerError::Invalidated)
                    );
                }
                InjectedStop::Cancel => {
                    assert_eq!(budget.poll(), Err(CompilerError::Cancelled));
                    assert_eq!(
                        retire::finish(&budget, workspace, Err::<(), _>(CompilerError::Cancelled),),
                        Err(CompilerError::Cancelled)
                    );
                }
                InjectedStop::Panic => {
                    assert_eq!(budget.poll(), Ok(()));
                    retire::finish(&budget, workspace, Ok(())).unwrap();
                }
            }
        }
    }
}

#[test]
fn solver_work_and_storage_limits_accept_exactly_and_refuse_one_under() {
    let world = failure_world();
    let (baseline, usage) = metered_run(&world, CompilerProfile::default());
    assert_eq!(baseline, Ok(()));
    assert!(usage.work > 0);
    assert!(usage.storage > 0);

    let (exact, exact_usage) = metered_run(&world, profile(usage.work, usage.storage));
    assert_eq!(exact, Ok(()));
    assert_eq!(exact_usage, usage);

    let (short_work, _) = metered_run(&world, profile(usage.work - 1, usage.storage));
    assert!(matches!(
        short_work,
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let (short_storage, _) = metered_run(&world, profile(usage.work, usage.storage - 1));
    assert!(matches!(
        short_storage,
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn solver_retirement_admission_accepts_exactly_and_refuses_one_under() {
    let world = failure_world();
    let admitted = {
        let budget = AdmissionBudget::new();
        let mut workspace = Workspace::new(&budget).unwrap();
        budget.arm(None);
        solve(&budget, &world, &mut workspace, None).unwrap();
        let admitted = budget.admitted.get();
        budget.arm(None);
        retire::finish(&budget, workspace, Ok(())).unwrap();
        admitted
    };
    assert!(admitted > 0);

    let exact = AdmissionBudget::new();
    let mut workspace = Workspace::new(&exact).unwrap();
    exact.arm(Some(admitted));
    solve(&exact, &world, &mut workspace, None).unwrap();
    assert_eq!(exact.admitted.get(), admitted);
    exact.arm(None);
    retire::finish(&exact, workspace, Ok(())).unwrap();

    let short = AdmissionBudget::new();
    let mut workspace = Workspace::new(&short).unwrap();
    let baseline = workspace_retirement(&workspace);
    short.arm(Some(admitted - 1));
    assert_eq!(
        solve(&short, &world, &mut workspace, None),
        Err(CompilerError::Invalidated)
    );
    assert_unpublished(&workspace, baseline);
    assert_eq!(short.poll(), Err(CompilerError::Invalidated));
    assert_eq!(
        retire::finish(&short, workspace, Err::<(), _>(CompilerError::Invalidated),),
        Err(CompilerError::Invalidated)
    );
}
