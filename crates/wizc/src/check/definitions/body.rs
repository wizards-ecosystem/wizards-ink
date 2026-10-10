use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use crate::check::infer::TableStorage;
use crate::check::transaction::MapStorage;
use crate::check::transaction::retire::{self, Transferred};
use crate::check::{ModuleTables, output};
use crate::compiler_control::CompilerError;
use crate::compiler_control::LOGICAL_SLOT_BYTES;
use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_set, reserve_vec};

pub(super) struct FrozenBodyResult {
    tables: ModuleTables,
}

impl FrozenBodyResult {
    #[cfg(test)]
    pub(super) fn rebound(
        &self,
        rebinding: &super::rebind::Rebinding<'_>,
    ) -> Result<BodyResult, CompilerError> {
        BodyResult::check(rebinding.budget, |mut tables, storage| {
            rebinding.tables(&self.tables, &mut tables, storage)?;
            Ok(((), tables))
        })
        .map(|(_, result)| result)
    }
}

pub(in crate::check) struct BodyResult {
    tables: Transferred<ModuleTables>,
    storage: Transferred<TableStorage>,
}

impl BodyResult {
    pub(super) fn freeze(
        self,
        budget: &dyn Budget,
    ) -> Result<Arc<FrozenBodyResult>, CompilerError> {
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.work(1)?;
        budget.poll()?;
        let Self { tables, storage } = self;
        if let Err(error) = storage.retire_in(budget) {
            return Err(tables.reject_in(budget, error));
        }
        let result = record
            .create(|| FrozenBodyResult {
                tables: tables.into_inner(),
            })
            .into_inner();
        Ok(handle.create(|| Arc::new(result)).into_inner())
    }

    pub(in crate::check) fn check<R>(
        budget: &dyn Budget,
        check: impl FnOnce(ModuleTables, &mut TableStorage) -> Result<(R, ModuleTables), CompilerError>,
    ) -> Result<(R, Self), CompilerError> {
        let mut tables = output::module_table(budget)?;
        let mut storage = output::table_storage(budget)?;
        let result = output::with_module_table(budget, tables.as_mut(), |previous| {
            check(previous, storage.as_mut())
        });
        match result {
            Ok(value) => {
                budget.nodes(1)?;
                let result = retire::admit(budget, 1, || Self { tables, storage })?;
                Ok((value, result))
            }
            Err(error) => {
                let error = tables.reject_in(budget, error);
                Err(storage.reject_in(budget, error))
            }
        }
    }

    pub(in crate::check) fn assemble(
        self,
        budget: &dyn Budget,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        budget.poll()?;
        let Self {
            mut tables,
            storage: source_storage,
        } = self;
        let result = assemble(budget, tables.as_mut(), target, storage);
        let result = tables.finish_in(budget, result);
        source_storage.finish_in(budget, result)
    }
}

fn merge_map<K: Copy + Eq + Hash, V>(
    budget: &dyn Budget,
    source: &mut HashMap<K, V>,
    target: &mut HashMap<K, V>,
    storage: &MapStorage,
) -> Result<(), CompilerError> {
    for key in source.keys() {
        budget.lookup(std::mem::size_of::<K>() as u64)?;
        if target.contains_key(key) {
            return Err(budget.stop_error(CompilerError::Invalidated));
        }
    }
    let capacity = storage.prepare_reserve_insertions(budget, target, source.len())?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    capacity.commit();
    target.extend(source.drain());
    Ok(())
}

pub(super) fn merge_vec<T>(
    budget: &dyn Budget,
    source: &mut Vec<T>,
    target: &mut Vec<T>,
    capacity: &Cell<u64>,
) -> Result<(), CompilerError> {
    let required = target
        .len()
        .checked_add(source.len())
        .ok_or_else(|| budget.overflow_error())?;
    let mut next = capacity.get();
    reserve_vec(budget, target, &mut next, required)?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    capacity.set(next);
    target.append(source);
    Ok(())
}

fn merge_set<K: Copy + Eq + Hash>(
    budget: &dyn Budget,
    source: &mut HashSet<K>,
    target: &mut HashSet<K>,
    capacity: &Cell<u64>,
) -> Result<(), CompilerError> {
    let required = target
        .len()
        .checked_add(source.len())
        .ok_or_else(|| budget.overflow_error())?;
    let mut next = capacity.get();
    reserve_set(budget, target, &mut next, required)?;
    budget.work(source.len() as u64)?;
    budget.poll()?;
    capacity.set(next);
    target.extend(source.drain());
    Ok(())
}

fn assemble(
    budget: &dyn Budget,
    source: &mut ModuleTables,
    target: &mut ModuleTables,
    storage: &TableStorage,
) -> Result<(), CompilerError> {
    macro_rules! fields {
        (maps($($map:ident),*), sets($($set:ident),*), vectors($($vector:ident),*)) => {
            let ModuleTables { $($map,)* $($set,)* $($vector,)* } = source;
            $(merge_map(budget, $map, &mut target.$map, &storage.$map)?;)*
            $(merge_set(budget, $set, &mut target.$set, &storage.$set)?;)*
            $(merge_vec(budget, $vector, &mut target.$vector, &storage.$vector)?;)*
        };
    }
    fields!(
        maps(
            name_res,
            storage_roots,
            call_res,
            call_type_args,
            dictionaries,
            field_res,
            index_kind,
            pat_res,
            iter_slots,
            bodies,
            closures,
            opt_flatten,
            linear_exprs,
            linear_temps,
            linear_pats,
            drops,
            unwind_drops,
            pre_call_drops,
            writeback_drops,
            expr_tys,
            pat_tys
        ),
        sets(float_exprs),
        vectors(diagnostics, bindings, holes)
    );
    budget.poll()
}

pub(super) struct StoredBody {
    key: Arc<super::identity::Identity>,
    source: String,
    module: usize,
    result: Arc<FrozenBodyResult>,
    projection: super::components::Projection,
    dependencies: Option<super::dependencies::Dependencies>,
    constant_ty: Option<crate::check::types::Ty>,
    retirement_work: u64,
}

impl StoredBody {
    pub(super) fn key(&self) -> &Arc<super::identity::Identity> {
        &self.key
    }

    pub(super) fn retained_owners(
        &self,
        budget: &dyn Budget,
        counts: &mut super::RetainedSemanticOwners,
    ) -> Result<(), CompilerError> {
        super::count_owner(budget, &mut counts.inference_bodies)?;
        super::count_owner(budget, &mut counts.inference_retirement_bills)?;
        super::count_owner(budget, &mut counts.frozen_bodies)?;
        self.projection.retained_owners(budget, counts)?;
        budget.work(1)?;
        budget.poll()?;
        if let Some(dependencies) = &self.dependencies {
            dependencies.retained_owners(budget, counts)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        coordinates: &super::components::Coordinates,
        identity: &super::rebind::Bindings,
        module: usize,
        key: &Arc<super::identity::Identity>,
        span: crate::span::Span,
        source: &str,
        body: BodyResult,
        events: Vec<super::dependencies::Lookup>,
        constant_ty: Option<&crate::check::types::Ty>,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<Arc<Self>, CompilerError> {
        use super::components::BindingCollector;
        use super::identity::{Identity, owned_text, source_slice};
        let result = body.freeze(budget)?;
        let collector = BindingCollector::new(budget)?;
        let observer = |value| collector.observe(budget, value);
        let rebinding = super::rebind::Rebinding {
            budget,
            bindings: identity,
            module,
            observer: Some(&observer),
        };
        rebinding.tables(&result.tables, target, storage)?;
        let type_owner = RetirementPermit::new(budget, 1)?;
        let constant_ty = constant_ty.map(|ty| rebinding.ty(ty)).transpose()?;
        let constant_ty = type_owner.create(|| constant_ty).into_inner();
        let projection = collector.finish(budget, world, catalog, coordinates, key, span)?;
        budget.nodes(1)?;
        let mut keys = retire::admit(budget, 1, Vec::new)?;
        let needed = projection
            .key_count()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(budget, &mut keys, &mut 0, needed)?;
        for dependency in projection.keys().chain(std::iter::once(key)) {
            budget.work(1)?;
            if key.kind == super::identity::Kind::Constant && Arc::ptr_eq(dependency, key) {
                continue;
            }
            budget.nodes(1)?;
            keys.push(retire::admit(budget, 1, || dependency)?);
        }
        let dependency_owner = RetirementPermit::new(budget, 1)?;
        let dependencies =
            super::dependencies::Dependencies::capture(budget, world, catalog, events, &keys);
        let dependencies = match dependencies {
            Ok(dependencies) => {
                retire::finish(budget, keys, Ok(()))?;
                dependencies
            }
            Err(error) => return Err(retire::reject_owner(budget, keys, error)),
        };
        let dependencies = dependency_owner.create(|| dependencies).into_inner();
        budget.nodes(2)?;
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let record = RetirementPermit::new(budget, 1)?;
        let handle = RetirementPermit::new(budget, 2)?;
        let key = Identity::share(budget, key)?;
        let source = owned_text(budget, source_slice(budget, source, span)?)?;
        let retirement_work = prepare_retirement_work(
            budget,
            [
                &key,
                &source,
                &result,
                &projection,
                &dependencies,
                &constant_ty,
            ],
        )?;
        budget.poll()?;
        let body = record
            .create(|| Self {
                key,
                source,
                module,
                result,
                projection,
                dependencies,
                constant_ty,
                retirement_work,
            })
            .into_inner();
        Ok(handle.create(|| Arc::new(body)).into_inner())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn reuse(
        &self,
        budget: &dyn Budget,
        world: &crate::check::world::World,
        catalog: &super::outline::Catalog,
        coordinates: &super::components::Coordinates,
        current_identity: &super::rebind::Bindings,
        source: &str,
        span: crate::span::Span,
        target: &mut ModuleTables,
        storage: &TableStorage,
    ) -> Result<Option<Option<crate::check::types::PrepaidTy>>, CompilerError> {
        use super::identity::source_slice;
        let Some(dependencies) = &self.dependencies else {
            return Ok(None);
        };
        if !crate::compiler_control::materialize::text_eq(
            budget,
            &self.source,
            source_slice(budget, source, span)?,
        )? || !dependencies.valid(budget, world, catalog)?
        {
            return Ok(None);
        }
        let Some(bindings) = self.projection.resolve_bindings(
            budget,
            world,
            catalog,
            coordinates,
            current_identity,
        )?
        else {
            return Ok(None);
        };
        let rebinding = super::rebind::Rebinding {
            budget,
            bindings: &bindings,
            module: self.module,
            observer: None,
        };
        let assembly = rebinding
            .tables(&self.result.tables, target, storage)
            .and_then(|()| {
                self.constant_ty
                    .as_ref()
                    .map(|ty| rebinding.ty_prepaid(ty))
                    .transpose()
            });
        match assembly {
            Ok(assembly) => {
                retire::finish(budget, bindings, Ok(()))?;
                Ok(Some(assembly))
            }
            Err(error) => Err(retire::reject_owner(budget, bindings, error)),
        }
    }

    pub(super) fn share(budget: &dyn Budget, body: &Arc<Self>) -> Result<Arc<Self>, CompilerError> {
        budget.storage(LOGICAL_SLOT_BYTES)?;
        let handle = RetirementPermit::new(budget, 2)?;
        budget.poll()?;
        Ok(handle.create(|| Arc::clone(body)).into_inner())
    }
}

fn prepare_retirement_work(
    budget: &dyn Budget,
    fields: [&dyn retire::Retirement; 6],
) -> Result<u64, CompilerError> {
    budget.storage(LOGICAL_SLOT_BYTES)?;
    let owner = RetirementPermit::new(budget, 1)?;
    let work = retire::add(budget, retire::record(budget, fields)?, 1)?;
    budget.work(1)?;
    budget.poll()?;
    Ok(owner.create(|| work).into_inner())
}

impl retire::Retirement for Arc<FrozenBodyResult> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, retire::record(budget, [&self.tables])?)
    }
}
impl retire::Retirement for StoredBody {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::Retirement::retirement_work_in(&self.retirement_work, budget)?;
        budget.poll()?;
        Ok(self.retirement_work)
    }
}
impl retire::Retirement for Arc<StoredBody> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        retire::add(budget, 2, self.as_ref().retirement_work_in(budget)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::definitions::{InferenceArchive, InferenceCounters};
    use crate::check::transaction::retire::Retirement;
    use crate::compiler_control::{
        CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage,
    };
    use std::cell::Cell;

    fn archive(source: &str) -> (crate::check::Checked, InferenceArchive) {
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let budget = CompilerControl::new(CompilerProfile::default());
        let mut archive = None;
        let checked = crate::project::check_modules_recording_inner(
            &budget,
            &modules,
            0,
            None,
            None,
            &InferenceCounters::default(),
            &mut archive,
        )
        .unwrap()
        .prepare_publish(&budget, Ok(()))
        .unwrap()
        .publish();
        assert!(!checked.has_errors());
        (checked, archive.unwrap())
    }

    fn fields(body: &StoredBody) -> [&dyn Retirement; 6] {
        [
            &body.key,
            &body.source,
            &body.result,
            &body.projection,
            &body.dependencies,
            &body.constant_ty,
        ]
    }

    fn limits(work: u64, storage: u64) -> CompilerControl {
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

    #[derive(Clone, Copy)]
    enum Stop {
        Error,
        Cancel,
        Panic,
    }

    struct Stops {
        control: CompilerControl,
        counts: [Cell<usize>; 3],
        target: Option<(usize, usize, Stop)>,
        stopped: Cell<Option<CompilerUsage>>,
    }

    impl Stops {
        fn new(target: Option<(usize, usize, Stop)>) -> Self {
            Self {
                control: CompilerControl::new(CompilerProfile::default()),
                counts: [const { Cell::new(0) }; 3],
                target,
                stopped: Cell::new(None),
            }
        }

        fn visit(&self, kind: usize) -> Result<(), CompilerError> {
            let index = self.counts[kind].get() + 1;
            self.counts[kind].set(index);
            let Some((wanted_kind, wanted_index, stop)) = self.target else {
                return Ok(());
            };
            if kind != wanted_kind || index != wanted_index {
                return Ok(());
            }
            self.stopped.set(Some(self.control.usage()));
            match stop {
                Stop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
                Stop::Cancel => {
                    self.control.cancel_handle().cancel();
                    self.control.poll()
                }
                Stop::Panic => panic!("injected frozen-body retirement stop"),
            }
        }
    }

    impl Budget for Stops {
        fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
            self.visit(0)?;
            self.control.charge(usage)
        }
        fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
            self.control.admit_retirement(work)?;
            self.visit(1)
        }
        fn poll(&self) -> Result<(), CompilerError> {
            self.visit(2)?;
            self.control.poll()
        }
        fn stop_error(&self, error: CompilerError) -> CompilerError {
            self.control.stop_error(error)
        }
        fn overflow_error(&self) -> CompilerError {
            self.control.overflow_error()
        }
    }

    fn abnormal(exercise: impl Fn(&dyn Budget) -> Result<(), CompilerError>) {
        let trace = Stops::new(None);
        exercise(&trace).unwrap();
        for kind in 0..3 {
            for index in 1..=trace.counts[kind].get() {
                for stop in [Stop::Error, Stop::Cancel, Stop::Panic] {
                    let budget = Stops::new(Some((kind, index, stop)));
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        exercise(&budget)
                    }));
                    match (stop, result) {
                        (Stop::Error, Ok(Err(CompilerError::Invalidated)))
                        | (Stop::Cancel, Ok(Err(CompilerError::Cancelled)))
                        | (Stop::Panic, Err(_)) => {}
                        _ => panic!("unexpected body retirement boundary {kind}/{index}"),
                    }
                    assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
                }
            }
        }
        let cancelled = CompilerControl::new(CompilerProfile::default());
        cancelled.cancel_handle().cancel();
        assert_eq!(exercise(&cancelled), Err(CompilerError::Cancelled));
        assert_eq!(cancelled.usage(), CompilerUsage::default());
    }

    #[test]
    fn frozen_body_bills_cover_full_fields_constants_and_expired_anchors() {
        for source in [
            include_str!("../../../tests/fixtures/embedded/programs/vm/constants_agree-01.wzi"),
            include_str!(
                "../../../tests/fixtures/embedded/programs/vm/defaults_labels_and_writebacks_agree-01.wzi"
            ),
            include_str!(
                "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
            ),
        ] {
            let (checked, archive) = archive(source);
            let budget = CompilerControl::new(CompilerProfile::default());
            let before: Vec<_> = archive
                .bodies
                .iter()
                .map(|entry| {
                    let payload = retire::record(&budget, fields(&entry.result)).unwrap();
                    assert_eq!(entry.result.retirement_work, payload + 1);
                    assert_eq!(
                        entry.result.retirement_work_in(&budget).unwrap(),
                        payload + 3
                    );
                    payload
                })
                .collect();
            assert!(
                archive
                    .bodies
                    .iter()
                    .any(|entry| !entry.result.result.tables.expr_tys.is_empty())
            );
            if source.contains("let base") {
                assert!(
                    archive
                        .bodies
                        .iter()
                        .any(|entry| entry.result.constant_ty.is_some())
                );
            }
            let world = Arc::downgrade(&checked.world);
            drop(checked);
            assert_eq!(world.strong_count(), 0);
            for (entry, payload) in archive.bodies.iter().zip(before) {
                assert_eq!(
                    retire::record(&budget, fields(&entry.result)).unwrap(),
                    payload
                );
                assert_eq!(
                    entry.result.retirement_work_in(&budget).unwrap(),
                    payload + 3
                );
            }
        }
    }

    #[test]
    fn frozen_body_bill_capture_has_exact_limits_and_all_abnormal_boundaries() {
        let (_checked, archive) = archive(include_str!(
            "../../../tests/fixtures/embedded/programs/vm/constants_agree-01.wzi"
        ));
        let body = &archive
            .bodies
            .iter()
            .find(|entry| entry.result.key().name == "origin")
            .unwrap()
            .result;
        let measured = CompilerControl::new(CompilerProfile::default());
        assert_eq!(
            prepare_retirement_work(&measured, fields(body)).unwrap(),
            body.retirement_work
        );
        let usage = measured.usage();
        let walk = CompilerControl::new(CompilerProfile::default());
        retire::record(&walk, fields(body)).unwrap();
        assert_eq!(usage.work, walk.usage().work + 2);
        assert_eq!(usage.storage, walk.usage().storage + LOGICAL_SLOT_BYTES);
        for (work, storage, success) in [
            (usage.work, usage.storage, true),
            (usage.work - 1, usage.storage, false),
            (usage.work, usage.storage - 1, false),
        ] {
            let budget = limits(work, storage);
            let result = prepare_retirement_work(&budget, fields(body));
            if success {
                assert_eq!(result, Ok(body.retirement_work));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        abnormal(|budget| prepare_retirement_work(budget, fields(body)).map(|_| ()));
        assert_eq!(
            prepare_retirement_work(&measured, fields(body)).unwrap(),
            body.retirement_work
        );
    }

    #[test]
    fn frozen_body_inspection_and_actual_retirement_bill_each_shared_occurrence() {
        let (_checked, archive) = archive(include_str!(
            "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
        ));
        let body = &archive.bodies[0].result;
        let payload = body.retirement_work + 2;
        for (arc, inspection) in [(false, 2), (true, 3)] {
            let inspect = |budget: &dyn Budget| {
                if arc {
                    body.retirement_work_in(budget)
                } else {
                    body.as_ref().retirement_work_in(budget)
                }
            };
            for (work, success) in [(inspection, true), (inspection - 1, false)] {
                let budget = limits(work, 0);
                let result = inspect(&budget);
                if success {
                    assert_eq!(result, Ok(if arc { payload } else { body.retirement_work }));
                    assert_eq!(budget.usage().work, inspection);
                    assert_eq!(budget.usage().storage, 0);
                } else {
                    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
                }
            }
            abnormal(|budget| inspect(budget).map(|_| ()));
        }
        let setup = CompilerControl::new(CompilerProfile::default());
        for work in [payload + 3, payload + 2, payload + 3] {
            let shared = StoredBody::share(&setup, body).unwrap();
            let budget = limits(work, 0);
            let result = retire::finish(&budget, shared, Ok(()));
            if work == payload + 3 {
                assert_eq!(result, Ok(()));
                assert_eq!(budget.usage().work, payload + 3);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
            assert_eq!(body.retirement_work_in(&setup).unwrap(), payload);
        }
        abnormal(|budget| retire::finish(budget, StoredBody::share(&setup, body)?, Ok(())));
        let mut references = retire::admit(&setup, 1, Vec::new).unwrap();
        reserve_vec(&setup, &mut references, &mut 0, 2).unwrap();
        for index in 0..2 {
            let pair = RetirementPermit::new(&setup, 2).unwrap();
            let shared = StoredBody::share(&setup, body).unwrap();
            references.push(
                pair.create(|| (crate::check::types::FnId(index), shared))
                    .into_inner(),
            );
        }
        assert_eq!(
            references.retirement_work_in(&setup).unwrap(),
            1 + 2 * (payload + 2)
        );
        retire::finish(&setup, references, Ok(())).unwrap();
    }

    #[test]
    fn frozen_body_bills_remain_complete_across_reuse_and_coordinate_fallback() {
        use crate::api::Session;
        use crate::compiler_control::CompilerRequest;
        let first = include_str!(
            "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
        );
        let second = include_str!(
            "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-02.wzi"
        );
        let open = |source: &str| {
            Session::from_modules(
                vec![
                    crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
                ],
                0,
            )
            .unwrap()
        };
        let mut session = open(first);
        let old_world = Arc::clone(&session.checked.world);
        let request = CompilerRequest::new(CompilerProfile::default());
        let retained = session.inference_results_with_request(&request).unwrap();
        request.try_publish().unwrap();
        let keep = &retained
            .iter()
            .find(|result| result.module == "main" && result.name == "independent")
            .unwrap()
            .identity;
        for (index, replacement) in [second.to_owned(), format!("\n{second}"), first.to_owned()]
            .into_iter()
            .enumerate()
        {
            let before = session.semantic_query_counts();
            session.edit("main.wzi", replacement.clone()).unwrap();
            if index == 0 {
                assert!(Arc::ptr_eq(&old_world, &session.checked.world));
                assert!(session.semantic_query_counts().inference_reuses > before.inference_reuses);
            } else if index == 1 {
                assert!(!Arc::ptr_eq(&old_world, &session.checked.world));
            }
            let fresh = open(&replacement);
            assert_eq!(
                session.checked.module_tables(),
                fresh.checked.module_tables()
            );
            assert_eq!(session.diagnostics().unwrap(), fresh.diagnostics().unwrap());
            assert_eq!(session.checked.effects().fns, fresh.checked.effects().fns);
            let request = CompilerRequest::new(CompilerProfile::default());
            let current = session.inference_results_with_request(&request).unwrap();
            request.try_publish().unwrap();
            assert_eq!(
                &current
                    .iter()
                    .find(|result| result.module == "main" && result.name == "independent")
                    .unwrap()
                    .identity,
                keep
            );
            let budget = CompilerControl::new(CompilerProfile::default());
            for result in current.iter().chain(&retained) {
                let body = &result.identity.result;
                let payload = retire::record(&budget, fields(body)).unwrap();
                assert_eq!(body.retirement_work, payload + 1);
                assert_eq!(body.retirement_work_in(&budget).unwrap(), payload + 3);
            }
        }
    }

    #[test]
    fn frozen_body_metadata_observation_has_exact_abnormal_and_overflow_boundaries() {
        use crate::check::definitions::RetainedSemanticOwners;
        let (_checked, archive) = archive(include_str!(
            "../../../tests/fixtures/embedded/programs/incremental/unchanged_module_assembly-01.wzi"
        ));
        let body = &archive.bodies[0].result;
        let observe = |budget: &dyn Budget| {
            let mut counts = RetainedSemanticOwners::default();
            body.retained_owners(budget, &mut counts)?;
            assert_eq!(counts.inference_retirement_bills, 1);
            assert_eq!(counts.inference_retirement_bills, counts.inference_bodies);
            assert_eq!(counts.inference_retirement_bills, counts.frozen_bodies);
            Ok(())
        };
        let measured = CompilerControl::new(CompilerProfile::default());
        observe(&measured).unwrap();
        let usage = measured.usage();
        assert_eq!(usage.storage, 0);
        for (work, success) in [(usage.work, true), (usage.work - 1, false)] {
            let budget = limits(work, 0);
            let result = observe(&budget);
            if success {
                assert_eq!(result, Ok(()));
                assert_eq!(budget.usage(), usage);
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
        abnormal(observe);
        let mut counts = RetainedSemanticOwners {
            inference_retirement_bills: u64::MAX,
            ..RetainedSemanticOwners::default()
        };
        assert!(matches!(
            body.retained_owners(&measured, &mut counts),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(counts.inference_retirement_bills, u64::MAX);
    }

    #[test]
    fn frozen_body_bill_capture_rejects_record_and_metadata_overflow() {
        struct Weight(u64);
        impl Retirement for Weight {
            fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
                budget.work(1)?;
                budget.poll()?;
                Ok(self.0)
            }
        }
        for weight in [u64::MAX, u64::MAX - 1] {
            let value = Weight(weight);
            let zero = Weight(0);
            let budget = CompilerControl::new(CompilerProfile::default());
            assert!(matches!(
                prepare_retirement_work(&budget, [&value, &zero, &zero, &zero, &zero, &zero]),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(value.0, weight);
        }
    }
}
