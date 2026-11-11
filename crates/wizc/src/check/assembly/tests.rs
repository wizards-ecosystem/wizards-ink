use super::*;

use crate::check::definitions::{SourceModule, components::Projection, outline::Catalog};
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::project;

struct Stops {
    control: CompilerControl,
    target: Option<(bool, usize, InjectedStop)>,
    admissions: std::cell::Cell<usize>,
    polls: std::cell::Cell<usize>,
    stopped: std::cell::Cell<Option<CompilerUsage>>,
}

impl Stops {
    fn new(target: Option<(bool, usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            admissions: std::cell::Cell::new(0),
            polls: std::cell::Cell::new(0),
            stopped: std::cell::Cell::new(None),
        }
    }

    fn stop(&self, admission: bool, index: usize) -> Result<(), CompilerError> {
        let Some((wanted_admission, wanted_index, kind)) = self.target else {
            return Ok(());
        };
        if admission != wanted_admission || index != wanted_index {
            return Ok(());
        }
        self.stopped.set(Some(self.control.usage()));
        match kind {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected body-result stop"),
        }
    }
}

impl Budget for Stops {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        let index = self.polls.get() + 1;
        self.polls.set(index);
        self.stop(false, index)?;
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
        let index = self.admissions.get() + 1;
        self.admissions.set(index);
        self.stop(true, index)
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

#[test]
fn retained_assembly_inputs_have_exact_and_abnormal_boundaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../tests/fixtures/embedded/programs/incremental/module-01.wzi")
                .into(),
        )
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
    let catalog = Catalog::new_in(&initial, checked.world(), &sources, &checked.const_tys).unwrap();
    let coordinates =
        Coordinates::new_in(&initial, checked.world(), &catalog.keys, &sources).unwrap();
    let bindings = Projection::identity_bindings(&initial, checked.world(), &coordinates).unwrap();
    let bindings = AssemblyInputs::freeze_bindings(&initial, bindings).unwrap();
    let exercise = |budget: &dyn Budget| {
        let stored =
            AssemblyInputs::new(budget, &checked.world, &coordinates, &bindings, &catalog)?;
        let (reused_coordinates, reused_bindings) = stored.reuse(budget, &checked.world)?.unwrap();
        assert!(Arc::ptr_eq(&reused_bindings, &bindings));
        assert_eq!(reused_coordinates.modules.len(), coordinates.modules.len());
        retire::finish(budget, reused_coordinates, Ok(()))?;
        retire::finish(budget, reused_bindings, Ok(()))?;
        retire::finish(budget, stored, Ok(()))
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
        let result = exercise(&budget);
        if success {
            assert_eq!(result, Ok(()));
            assert_eq!(budget.usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in sampled_stops(trace.admissions.get())
        .map(|index| (true, index))
        .chain(sampled_stops(trace.polls.get()).map(|index| (false, index)))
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
                _ => panic!("unexpected assembly outcome {admission}/{index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
    let stored =
        AssemblyInputs::new(&initial, &checked.world, &coordinates, &bindings, &catalog).unwrap();
    let fresh = project::check_modules(&modules, 0).unwrap();
    assert!(stored.reuse(&initial, &fresh.world).unwrap().is_none());
    assert!(stored.reuse(&initial, &checked.world).unwrap().is_some());
}

#[test]
fn conformance_body_edit_retains_fresh_coordinate_and_binding_identities() {
    fn record(
        modules: &[project::ModuleData],
        previous: Option<(
            &crate::check::Checked,
            &[project::ModuleData],
            &crate::check::InferenceArchive,
        )>,
    ) -> (crate::check::Checked, crate::check::InferenceArchive) {
        let budget = CompilerControl::new(CompilerProfile::default());
        let counters = crate::check::InferenceCounters::default();
        let (archive, world) = previous.map_or((None, None), |(checked, modules, archive)| {
            (Some(archive), Some((checked, modules)))
        });
        let mut next = None;
        let checked = project::check_loaded_recording(
            &budget,
            modules,
            0,
            None,
            project::PreviousCheck { archive, world },
            &counters,
            &mut next,
        )
        .unwrap()
        .prepare_publish(&budget, Ok(()))
        .unwrap()
        .publish();
        (checked, next.unwrap())
    }
    let first = include_str!(
        "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
    );
    let second = include_str!(
        "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-02.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", first.into()).unwrap(),
    ])
    .unwrap();
    let (old, old_archive) = record(&modules, None);
    assert!(
        old.module_tables()
            .iter()
            .all(|table| table.diagnostics.is_empty()),
        "{:?}",
        old.module_tables()
    );
    let mut next = modules.clone();
    next[0] = project::analyze_source("main", "main.wzi", second.into()).unwrap();
    let (reused, reused_archive) = record(&next, Some((&old, &modules, &old_archive)));
    let (fresh, fresh_archive) = record(&next, None);
    assert!(Arc::ptr_eq(&old.world, &reused.world));
    assert_eq!(reused.module_tables(), fresh.module_tables());
    let world = &reused.world;
    let initial_types = &reused.const_tys;
    let fresh_world = &fresh.world;
    let fresh_initial_types = &fresh.const_tys;
    let old = old_archive.assembly.as_ref().unwrap();
    let reused = reused_archive.assembly.as_ref().unwrap();
    let fresh = fresh_archive.assembly.as_ref().unwrap();
    assert!(Arc::ptr_eq(&old.coordinates, &reused.coordinates));
    assert!(Arc::ptr_eq(&old.bindings, &reused.bindings));
    let budget = CompilerControl::new(CompilerProfile::default());
    let previous_catalog = old
        .initial_catalog(&budget, world, initial_types)
        .unwrap()
        .unwrap();
    let current_catalog = reused
        .initial_catalog(&budget, world, initial_types)
        .unwrap()
        .unwrap();
    let fresh_catalog = fresh
        .initial_catalog(&budget, fresh_world, fresh_initial_types)
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(
        &raw const previous_catalog.keys,
        &raw const current_catalog.keys
    ));
    for keys in [
        &current_catalog.keys.functions,
        &current_catalog.keys.constants,
        &current_catalog.keys.structs,
        &current_catalog.keys.enums,
        &current_catalog.keys.interfaces,
        &current_catalog.keys.conformances,
        &current_catalog.keys.effects,
    ] {
        for key in keys {
            let retained = current_catalog.find_shared(&budget, key).unwrap().unwrap();
            let original = previous_catalog.find_shared(&budget, key).unwrap().unwrap();
            let fresh = fresh_catalog.find_shared(&budget, key).unwrap().unwrap();
            assert!(Arc::ptr_eq(original, retained));
            assert!(retained.key.same(&budget, &fresh.key).unwrap());
            assert!(retained.outline.same(&budget, &fresh.outline).unwrap());
        }
    }
    for catalog in [previous_catalog, current_catalog, fresh_catalog] {
        retire::finish(&budget, catalog, Ok(())).unwrap();
    }
    assert_eq!(
        reused.coordinates.modules.len(),
        fresh.coordinates.modules.len()
    );
    for (reused, fresh) in reused
        .coordinates
        .modules
        .iter()
        .zip(&fresh.coordinates.modules)
    {
        assert_eq!(reused.owners.len(), fresh.owners.len());
        for (reused, fresh) in reused.owners.iter().zip(&fresh.owners) {
            assert_eq!(reused.span, fresh.span);
            assert!(reused.key.same(&budget, &fresh.key).unwrap());
        }
        for (reused, fresh) in [
            (&reused.expressions, &fresh.expressions),
            (&reused.patterns, &fresh.patterns),
        ] {
            assert_eq!(reused.len(), fresh.len());
            for (reused, fresh) in reused.iter().zip(fresh) {
                assert_eq!(
                    (reused.owner, reused.span, reused.ordinal),
                    (fresh.owner, fresh.span, fresh.ordinal)
                );
            }
        }
    }
    assert_eq!(
        reused.bindings.functions.len(),
        fresh.bindings.functions.len()
    );
    for (id, reused) in &reused.bindings.functions {
        let fresh = &fresh.bindings.functions[id];
        assert_eq!(
            (reused.id, reused.source_module),
            (fresh.id, fresh.source_module)
        );
    }
    assert_eq!(reused.bindings.constants, fresh.bindings.constants);
    assert_eq!(reused.bindings.structs, fresh.bindings.structs);
    assert_eq!(reused.bindings.enums, fresh.bindings.enums);
    assert_eq!(reused.bindings.interfaces, fresh.bindings.interfaces);
    assert_eq!(reused.bindings.conformances, fresh.bindings.conformances);
    assert_eq!(reused.bindings.effects, fresh.bindings.effects);
    assert_eq!(reused.bindings.modules.len(), fresh.bindings.modules.len());
    for (id, reused) in &reused.bindings.modules {
        let fresh = &fresh.bindings.modules[id];
        assert_eq!(reused.target, fresh.target);
        assert_eq!(reused.identity, fresh.identity);
        assert_eq!(reused.exprs, fresh.exprs);
        assert_eq!(reused.pats, fresh.pats);
        assert_eq!(reused.spans.len(), fresh.spans.len());
        for (reused, fresh) in reused.spans.iter().zip(&fresh.spans) {
            assert_eq!((reused.source, reused.target), (fresh.source, fresh.target));
        }
    }
}
