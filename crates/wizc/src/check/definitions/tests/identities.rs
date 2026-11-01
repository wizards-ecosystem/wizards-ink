use super::*;

use crate::check::definitions::components;

#[test]
fn stable_definition_identity_checks_bucket_collisions_and_owner_disambiguation() {
    use identity::{Identity, Kind};
    let budget = CompilerControl::new(CompilerProfile::default());
    for kind in [
        Kind::Function,
        Kind::Constant,
        Kind::Test,
        Kind::Struct,
        Kind::Enum,
        Kind::Interface,
        Kind::Conformance,
    ] {
        let original = Identity::create(&budget, kind, "module", "name", "owner", "Int").unwrap();
        let same = Identity::create(&budget, kind, "module", "name", "owner", "Int").unwrap();
        assert!(original.same(&budget, &same).unwrap());
        let shared = Identity::share(&budget, &original).unwrap();
        assert!(std::sync::Arc::ptr_eq(&original, &shared));
        for (owner, dispatch) in [("other", "Int"), ("owner", "Str")] {
            let mut other =
                Identity::create(&budget, kind, "module", "name", owner, dispatch).unwrap();
            std::sync::Arc::get_mut(&mut other).unwrap().fingerprint = original.fingerprint;
            assert!(!original.same(&budget, &other).unwrap());
        }
    }
}

#[test]
fn stable_identity_admits_each_owner_before_every_abnormal_exit() {
    use identity::{Identity, Kind};
    let trace = Stops::new(None);
    let original = Identity::create(&trace, Kind::Function, "main", "f", "", "Int").unwrap();
    assert!(original.same(&trace, &original).unwrap());
    let boundaries = (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)));
    for (admission, index) in boundaries {
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let candidate = Identity::create(&budget, Kind::Function, "main", "f", "", "Int")?;
                candidate.same(&budget, &candidate)
            }));
            match (kind, result) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("identity boundary admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}

#[test]
fn identity_coordinates_have_exact_and_abnormal_boundaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", "fn main() { let value = 1 }\n".into())
            .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let initial = CompilerControl::new(CompilerProfile::default());
    let sources = modules
        .iter()
        .map(|module| SourceModule {
            ast: module.ast(),
            text: &module.source,
        })
        .collect::<Vec<_>>();
    let catalog =
        outline::Catalog::create(&initial, checked.world(), &sources, &checked.const_tys).unwrap();
    let coordinates =
        components::Coordinates::create(&initial, checked.world(), &catalog.keys, &sources)
            .unwrap();
    let exercise = |budget: &dyn Budget| {
        let bindings =
            components::Projection::identity_bindings(budget, checked.world(), &coordinates)?;
        let result = (|| {
            let rebinding = rebind::Rebinding {
                budget,
                bindings: &bindings,
                module: STD_MODULES,
                observer: None,
            };
            assert_eq!(
                rebinding.expr(crate::ast::ExprId(0))?,
                crate::ast::ExprId(0)
            );
            assert_eq!(rebinding.pat(crate::ast::PatId(0))?, crate::ast::PatId(0));
            assert_eq!(
                rebinding.span(crate::span::Span::new(0, 1))?,
                crate::span::Span::new(0, 1)
            );
            assert!(
                bindings
                    .modules
                    .values()
                    .all(|module| module.exprs.is_empty()
                        && module.pats.is_empty()
                        && module.spans.is_empty())
            );
            Ok(())
        })();
        retire::finish(budget, bindings, result)
    };
    let measured = CompilerControl::new(CompilerProfile::default());
    exercise(&measured).unwrap();
    let usage = measured.usage();
    for (work, storage, success) in [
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
        let outcome = exercise(&budget);
        if success {
            assert_eq!(outcome, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(outcome, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in (1..=trace.admissions.get())
        .map(|index| (true, index))
        .chain((1..=trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, outcome) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("identity coordinate boundary {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    let bindings =
        components::Projection::identity_bindings(&initial, checked.world(), &coordinates).unwrap();
    for invalid in 0..4 {
        let budget = CompilerControl::new(CompilerProfile::default());
        let rebinding = rebind::Rebinding {
            budget: &budget,
            bindings: &bindings,
            module: STD_MODULES,
            observer: None,
        };
        let result = match invalid {
            0 => rebinding
                .expr(crate::ast::ExprId(modules[0].ast().exprs.len() as u32))
                .map(|_| ()),
            1 => rebinding
                .pat(crate::ast::PatId(modules[0].ast().pats.len() as u32))
                .map(|_| ()),
            2 => rebinding
                .span(crate::span::Span::new(
                    0,
                    modules[0].source.len() as u32 + 1,
                ))
                .map(|_| ()),
            _ => rebinding
                .expr_in(STD_MODULES + modules.len(), crate::ast::ExprId(0))
                .map(|_| ()),
        };
        assert_eq!(result, Err(CompilerError::Invalidated));
    }
}

#[test]
fn stable_identity_same_owner_preserves_exact_and_distinct_owner_bills() {
    use identity::{Identity, Kind};
    let create = CompilerControl::new(CompilerProfile::default());
    let fields = ["m\u{f3}dulo", "name", "owner", "Int"];
    assert!(fields[0].len() > fields[0].chars().count());
    let left = Identity::create(
        &create,
        Kind::Function,
        fields[0],
        fields[1],
        fields[2],
        fields[3],
    )
    .unwrap();
    let right = Identity::create(
        &create,
        Kind::Function,
        fields[0],
        fields[1],
        fields[2],
        fields[3],
    )
    .unwrap();
    assert!(!std::sync::Arc::ptr_eq(&left, &right));
    let distinct_work = 1 + 4 + 2 * fields.iter().map(|field| field.len() as u64).sum::<u64>();
    for (other, work) in [(&left, 1), (&right, distinct_work)] {
        for (limit, succeeds) in [(work, true), (work - 1, false)] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work: limit,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = left.same(&budget, other);
            if succeeds {
                assert_eq!(result, Ok(true));
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                let stopped = budget.usage();
                assert!(left.same(&budget, other).is_err());
                assert_eq!(budget.usage(), stopped);
            }
        }
    }
}

#[test]
fn stable_identity_comparison_preserves_every_charge_failure_boundary() {
    use identity::{Identity, Kind};
    struct ComparisonStops {
        control: CompilerControl,
        calls: std::cell::Cell<usize>,
        target: Option<(usize, InjectedStop)>,
        stopped: std::cell::Cell<Option<CompilerUsage>>,
    }
    impl Budget for ComparisonStops {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            let index = self.calls.get() + 1;
            self.calls.set(index);
            if let Some((wanted, kind)) = self.target
                && index == wanted
            {
                self.stopped.set(Some(self.control.usage()));
                match kind {
                    InjectedStop::Error => {
                        return Err(self.control.stop_error(CompilerError::Invalidated));
                    }
                    InjectedStop::Cancel => {
                        self.control.cancel_handle().cancel();
                        return self.control.poll();
                    }
                    InjectedStop::Panic => panic!("injected identity comparison stop"),
                }
            }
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
    }
    let create = CompilerControl::new(CompilerProfile::default());
    let left = Identity::create(
        &create,
        Kind::Function,
        "m\u{f3}dulo",
        "name",
        "owner",
        "Int",
    )
    .unwrap();
    let right = Identity::create(
        &create,
        Kind::Function,
        "m\u{f3}dulo",
        "name",
        "owner",
        "Int",
    )
    .unwrap();
    for other in [&left, &right] {
        let trace = ComparisonStops {
            control: CompilerControl::new(CompilerProfile::default()),
            calls: std::cell::Cell::new(0),
            target: None,
            stopped: std::cell::Cell::new(None),
        };
        assert_eq!(left.same(&trace, other), Ok(true));
        if std::sync::Arc::ptr_eq(&left, other) {
            assert_eq!(trace.calls.get(), 1);
        } else {
            assert!(trace.calls.get() > 1);
        }
        for index in 1..=trace.calls.get() {
            for kind in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = ComparisonStops {
                    control: CompilerControl::new(CompilerProfile::default()),
                    calls: std::cell::Cell::new(0),
                    target: Some((index, kind)),
                    stopped: std::cell::Cell::new(None),
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    left.same(&budget, other)
                }));
                match (kind, result) {
                    (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                    | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                    | (InjectedStop::Panic, Err(_)) => {}
                    _ => panic!("unexpected identity comparison outcome at charge {index}"),
                }
                assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
            }
        }
    }
}
