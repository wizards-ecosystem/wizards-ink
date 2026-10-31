use super::*;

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
