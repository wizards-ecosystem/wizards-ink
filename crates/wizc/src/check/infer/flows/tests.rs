use crate::check::interfaces::{StopBudget, check_named_body};
use crate::check::types::Row;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerProfile};
use crate::project;

const FLOWS: &str = "struct Saved {
    run: fn(Int) -> Int uses io
    later: fn() -> fn(Int) -> Int
}

fn widen(f: fn(Int) -> Int uses io) -> fn(Int) -> Int uses io {
    f
}

fn same(n: Int) -> Int {
    n
}

fn run(f: fn(Int) -> Int uses io) -> Int uses io {
    let g = f
    let saved = Saved(run: g, later: fn() { fn(n) { n } })
    let chosen = match saved.run(0) {
        0 => same
        _ => saved.run
    }
    widen(chosen)(1)
}
";

#[test]
fn a_flowing_function_value_records_the_row_it_flows_into() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", FLOWS.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    for table in checked.module_tables() {
        assert!(table.diagnostics.is_empty(), "{:?}", table.diagnostics);
    }
    let flows = &checked.module_tables()[0].fn_flows;
    assert!(flows.values().any(|row| matches!(row, Row::Var(_))));
    assert!(
        flows
            .values()
            .any(|row| matches!(row, Row::Uses(row) if row.effects().len() == 1))
    );
    assert!(
        flows
            .values()
            .any(|row| matches!(row, Row::Uses(row) if row.is_free()))
    );
}

#[test]
fn a_flowing_body_check_stops_cleanly_at_every_admission_and_poll() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", FLOWS.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let measured = CompilerControl::new(CompilerProfile::default());
    let tables = check_named_body(&measured, &checked, &modules[0], "run").unwrap();
    assert_eq!(tables.diagnostics, []);
    let usage = measured.usage();
    for (work, storage, succeeds) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = check_named_body(&budget, &checked, &modules[0], "run");
        if succeeds {
            assert_eq!(result.unwrap().fn_flows, tables.fn_flows);
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = StopBudget::new(None);
    check_named_body(&trace, &checked, &modules[0], "run").unwrap();
    let targets = sampled_stops(trace.admissions.get())
        .map(|index| (true, index))
        .chain(sampled_stops(trace.polls.get()).map(|index| (false, index)));
    for (admission, index) in targets {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = StopBudget::new(Some((admission, index, stop)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                check_named_body(&budget, &checked, &modules[0], "run")
            }));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Invalidated);
                }
                (InjectedStop::Cancel, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Cancelled);
                }
                (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("an unexpected outcome at {admission} {index}"),
            }
            assert_eq!(
                budget.control.usage(),
                budget.usage_at_stop.get().expect("the stop was reached"),
                "charged after a stop at {admission} {index}"
            );
        }
    }
}
