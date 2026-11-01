use super::*;

fn writeback_fixture(budget: &dyn Budget, partial: bool) -> Result<ModuleOutput> {
    let world = World::new();
    let mut ast = ast::Module::default();
    let mut tables = ModuleTables::default();
    let mut names = Vec::new();
    for slot in 0..5 {
        let expr = push(&mut ast, ExprKind::Name(format!("owner{slot}")));
        tables.name_resolutions.insert(expr, NameRes::Local(slot));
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
        tables.field_resolutions.insert(field, 0);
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
        tables.field_resolutions.insert(expr, 2);
        expr
    } else {
        let expr = push(&mut ast, ExprKind::Name("scalar".into()));
        tables.name_resolutions.insert(expr, NameRes::Local(10));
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
                    by_ref: true,
                    base: false,
                })
                .collect(),
        },
    );
    tables.call_resolutions.insert(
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
        .call_resolutions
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
        tables.name_resolutions,
        tables.linear_temps
    );
    assert_eq!(tables.writeback_drops[&(call, 1)].len(), 1);
    assert_eq!(
        tables.writeback_drops[&(call, 1)],
        tables.writeback_drops[&(call, 2)]
    );
}
