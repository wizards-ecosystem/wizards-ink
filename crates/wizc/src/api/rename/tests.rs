use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::api::RetireWithRequest;
use crate::api::retirement::charge_collection_retirement_walk;
use crate::ast;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};

use super::edits::{
    apply_edits, ensure_bucket, insert_change, insert_replacement, take_replacement,
};
use super::equivalence::renamed_path;
use super::occurrences::{checked_module_id, push};
use super::retirement::{
    push_owned_node, push_slot, retire_change_map, retire_edit_bucket_map, retire_file_renames,
    retire_occurrences, retire_selected_bucket,
};

const REQUIREMENT: &str = "interface Describe {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n\nstruct Label {\n    text: String\n}\n\nconform Point to Describe {\n    fn describe(point: Point) -> String {\n        \"point\"\n    }\n}\n\nconform Label to Describe {\n    fn describe(label: Label) -> String {\n        label.text\n    }\n}\n\nfn twice<T: Describe>(value: T) -> String {\n    value.describe()\n}\n\nfn show() -> String {\n    let label = Label(text: \"a\")\n    \"{Point(x: 1).describe()} {describe(label)}\"\n}\n";

struct InsertionBudget {
    control: CompilerControl,
    stop: InjectedStop,
    target: usize,
    polls: Cell<usize>,
}

impl Budget for InsertionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll == self.target {
            match self.stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    assert!(self.control.cancel_handle().cancel());
                }
                InjectedStop::Panic => panic!("injected rename insertion panic"),
            }
        }
        self.control.poll()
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

struct DeclarationBoundary {
    control: CompilerControl,
    calls: Cell<usize>,
    stop: Option<(usize, InjectedStop)>,
}

impl DeclarationBoundary {
    fn step(&self) -> Result<(), CompilerError> {
        let call = self.calls.get() + 1;
        self.calls.set(call);
        if let Some((target, stop)) = self.stop
            && call == target
        {
            match stop {
                InjectedStop::Error => {
                    return Err(self.control.stop_error(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                InjectedStop::Panic => panic!("declaration index boundary"),
            }
        }
        self.control.poll()
    }
}

impl Budget for DeclarationBoundary {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.step()?;
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.step()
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

impl Session {
    fn collect_virtual_modules(
        &self,
        request: &CompilerRequest,
        edits: &HashMap<usize, Bucket<TextEdit>>,
        renames: &[FileRename],
        changes: &HashMap<Identity, String>,
        mut analyze: impl FnMut(
            &project::ModuleData,
            &str,
            &str,
            String,
        ) -> Result<project::ModuleData, CompilerError>,
    ) -> Result<Vec<project::ModuleData>, RenameError> {
        project::admit_module_data_collection_owner(request)?;
        let meter = request.control();
        let mut modules = Vec::new();
        let mut modules_capacity = 0;
        let collected = (|| -> Result<(), RenameError> {
            crate::compiler_control::materialize::reserve_vec(
                meter,
                &mut modules,
                &mut modules_capacity,
                self.modules.len(),
            )?;
            for (index, module) in self.modules.iter().enumerate() {
                meter.work(1)?;
                meter.lookup(MODULE_KEY_BYTES)?;
                let source = match edits.get(&index) {
                    Some(edits) => {
                        apply_edits(meter, &module.source, &edits.values)?.ok_or_else(|| {
                            failure(meter, "overlapping-renames", "the workspace edits overlap")
                        })?
                    }
                    None => copy_prepaid_text(meter, &module.source)?,
                };
                meter.lookup(IDENTITY_KEY_BYTES)?;
                let name = copy_prepaid_text(
                    meter,
                    changes
                        .get(&Identity::Module(index))
                        .map_or(module.name.as_str(), String::as_str),
                )?;
                let path = renamed_path(request, &module.path, renames)?;
                project::admit_module_data_owner(request)?;
                let analyzed = analyze(module, &name, path, source);
                let analyzed = finish_owned(meter, name, analyzed, |meter, name| {
                    retire_text(meter, name)
                })?;
                crate::compiler_control::materialize::push_after_shell_admitted(
                    meter,
                    &mut modules,
                    &mut modules_capacity,
                    analyzed,
                )?;
            }
            Ok(())
        })();
        if let Err(error) = collected {
            return finish_owned(meter, modules, Err(error), |_, modules| {
                project::charge_module_data_collection_retirement_walk(request, modules)
            });
        }
        Ok(modules)
    }
}

fn charge_bucket_map_retirement_walk<K, V>(
    budget: &dyn Budget,
    values: &HashMap<K, Bucket<V>>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(budget, values.values(), capacity != 0, |budget, bucket| {
        charge_collection_retirement_walk(budget, bucket.capacity, bucket.values.len())
    })
}

fn virtual_session() -> Session {
    let modules = vec![
        project::analyze_source("a", "a.wzi", "fn a() {}\n".into()).unwrap(),
        project::analyze_source("b", "b.wzi", "fn b() {}\n".into()).unwrap(),
        project::analyze_source("c", "c.wzi", "fn c() {}\n".into()).unwrap(),
    ];
    Session::from_modules(modules, 0).unwrap()
}

fn complete_virtual_session() -> Session {
    let mut session = virtual_session();
    session.complete_project = true;
    session
}

fn exact_limits(
    usage: crate::compiler_control::CompilerUsage,
) -> crate::compiler_control::CompilerLimits {
    crate::compiler_control::CompilerLimits {
        source_bytes: usage.operation_source_bytes,
        operation_source_bytes: usage.operation_source_bytes,
        modules: CompilerLimits::V1.modules,
        import_edges: CompilerLimits::V1.import_edges,
        program_targets: usage.program_targets,
        work: usage.work,
        storage: usage.storage,
        diagnostics: usage.diagnostics,
        answer_bytes: usage.answer_bytes,
    }
}

fn cancel_second_virtual_analysis(
    request: &CompilerRequest,
    session: &Session,
    calls: &std::cell::Cell<usize>,
    second_entry_work: &std::cell::Cell<u64>,
) -> Result<Vec<project::ModuleData>, RenameError> {
    let db = crate::RootDatabase::default();
    session.collect_virtual_modules(
        request,
        &HashMap::new(),
        &[],
        &HashMap::new(),
        |module, name, path, source| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                second_entry_work.set(request.usage().work);
                assert!(request.cancel_handle().cancel());
                return Err(request.poll().unwrap_err());
            }
            project::reanalyze_source(request, &db, &session.role, module, name, path, &source)
        },
    )
}

fn construct_and_discard_nested_rename_owners(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    let mut by_module = HashMap::new();
    let mut by_module_capacity = 0;
    ensure_bucket(
        request.control(),
        &mut by_module,
        &mut by_module_capacity,
        0,
        MODULE_KEY_BYTES,
    )?;
    let replacement = copy_prepaid_text(request.control(), "replacement")?;
    let edit = TextEdit {
        span: Span::new(0, 1),
        replacement,
    };
    let bucket = by_module
        .get_mut(&0)
        .ok_or_else(|| request.control().stop_error(CompilerError::Invalidated))?;
    push_owned_node(
        request.control(),
        &mut bucket.values,
        &mut bucket.capacity,
        edit,
    )?;
    finish_owned(
        request.control(),
        by_module,
        Ok::<(), CompilerError>(()),
        |meter, by_module| retire_edit_bucket_map(meter, by_module, by_module_capacity),
    )?;

    let mut renames = Vec::new();
    let mut renames_capacity = 0;
    let rename = FileRename {
        old_file: copy_prepaid_text(request.control(), "old.wzi")?,
        new_file: copy_prepaid_text(request.control(), "new.wzi")?,
        revision: 0,
    };
    push_owned_node(
        request.control(),
        &mut renames,
        &mut renames_capacity,
        rename,
    )?;
    finish_owned(
        request.control(),
        renames,
        Ok::<(), CompilerError>(()),
        |meter, renames| retire_file_renames(meter, renames, renames_capacity),
    )
}

fn session_of(modules: &[(&str, &str)]) -> Session {
    let modules = modules
        .iter()
        .map(|(name, source)| {
            project::analyze_source(name, &format!("{name}.wzi"), (*source).into()).unwrap()
        })
        .collect();
    let mut session = Session::from_modules(modules, 0).unwrap();
    session.complete_project = true;
    session
}

/// Every file after the rename, in session order.
fn renamed(session: &Session, file: &str, needle: &str, new_name: &str) -> Vec<String> {
    let index = session
        .modules
        .iter()
        .position(|module| module.path == file)
        .unwrap();
    let offset = session.modules[index].source.find(needle).unwrap() as u32;
    let change = session.rename(file, offset, new_name).unwrap();
    session
        .modules
        .iter()
        .filter(|module| !module.is_standard())
        .map(|module| {
            let mut source = module.source.clone();
            let mut edits: Vec<_> = change
                .edits
                .iter()
                .filter(|edits| edits.file == module.path)
                .flat_map(|edits| edits.edits.iter())
                .collect();
            edits.sort_by_key(|edit| std::cmp::Reverse(edit.span.start));
            for edit in edits {
                source.replace_range(
                    edit.span.start as usize..edit.span.end as usize,
                    &edit.replacement,
                );
            }
            source
        })
        .collect()
}

#[test]
fn api_rename_rejection_has_exact_construction_and_retirement_boundaries() {
    let session = complete_virtual_session();
    let reject = |request: &CompilerRequest| {
        session
            .rename_with_request(request, "a.wzi", 3, "fn")
            .expect_err("a keyword is not a valid replacement name")
    };
    let rejected = |error| match error {
        RenameError::Rejected(failure) => failure,
        RenameError::Compiler(error) => panic!("unexpected compiler refusal: {error}"),
    };

    let measured = CompilerRequest::new(CompilerProfile::default());
    let failure = rejected(reject(&measured));
    assert_eq!(failure.code, "invalid-rename");
    let construction = measured.usage();
    failure.retire_with_request(&measured).unwrap();
    let complete = measured.usage();
    assert_eq!(complete.work, construction.work + 2);
    assert_eq!(complete.storage, construction.storage);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(complete).validate().unwrap());
    let failure = rejected(reject(&exact));
    assert_eq!(exact.usage(), construction);
    failure.retire_with_request(&exact).unwrap();
    assert_eq!(exact.usage(), complete);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        exact_limits(CompilerUsage {
            work: complete.work - 1,
            ..complete
        })
        .validate()
        .unwrap(),
    );
    let failure = rejected(reject(&one_under));
    assert_eq!(one_under.usage(), construction);
    let error = failure.retire_with_request(&one_under).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let no_owner_storage = CompilerRequest::new(
        exact_limits(CompilerUsage {
            storage: construction.storage - 1,
            ..complete
        })
        .validate()
        .unwrap(),
    );
    let RenameError::Compiler(error) = reject(&no_owner_storage) else {
        panic!("rename rejection was published without its complete ownership budget")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(no_owner_storage.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let failure = rejected(reject(&cancelled));
    let before = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        failure.retire_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn module_identity_overflow_is_a_sticky_refusal() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let index = usize::try_from(u32::MAX).expect("u32 fits usize");
    let error = checked_module_id(request.control(), index).unwrap_err();

    assert!(matches!(error, CompilerError::MeterOverflow { .. }));
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn nonempty_change_map_has_a_hard_pinned_owner_bill() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 33,
            storage: 100,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut changes = HashMap::new();
    let mut capacity = 0;
    let name = copy_prepaid_text(request.control(), "x").unwrap();
    insert_change(
        request.control(),
        &mut changes,
        &mut capacity,
        Identity::Module(0),
        name,
    )
    .unwrap();
    finish_owned(
        request.control(),
        changes,
        Ok::<(), CompilerError>(()),
        |meter, changes| retire_change_map(meter, changes, capacity),
    )
    .unwrap();

    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 33,
            storage: 100,
            ..CompilerUsage::default()
        }
    );
    request.try_publish().unwrap();
}

#[test]
fn duplicate_change_retires_the_rejected_text_owner() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 61,
            storage: 104,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut changes = HashMap::new();
    let mut capacity = 0;
    for _ in 0..2 {
        let name = copy_prepaid_text(request.control(), "x").unwrap();
        insert_change(
            request.control(),
            &mut changes,
            &mut capacity,
            Identity::Module(0),
            name,
        )
        .unwrap();
    }
    assert_eq!(changes.len(), 1);
    finish_owned(
        request.control(),
        changes,
        Ok::<(), CompilerError>(()),
        |meter, changes| retire_change_map(meter, changes, capacity),
    )
    .unwrap();

    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 61,
            storage: 104,
            ..CompilerUsage::default()
        }
    );
    request.try_publish().unwrap();
}

#[test]
fn nonempty_replacement_set_has_a_hard_pinned_owner_bill() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 10,
            storage: 100,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut values = HashSet::new();
    let mut capacity = 0;
    let value = copy_prepaid_text(request.control(), "x").unwrap();
    insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
    finish_owned(
        request.control(),
        values,
        Ok::<(), CompilerError>(()),
        |meter, values| {
            retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
                retire_text(meter, value)
            })
        },
    )
    .unwrap();

    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 10,
            storage: 100,
            ..CompilerUsage::default()
        }
    );
    request.try_publish().unwrap();
}

#[test]
fn occurrence_collection_retires_its_nonempty_role_owner() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 12,
            storage: 101,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut occurrences = Occurrences::default();
    let field = copy_prepaid_text(request.control(), "field").unwrap();
    push(
        request.control(),
        &mut occurrences,
        Identity::Module(0),
        0,
        Span::new(0, 1),
        Role::ShorthandExplicit { field },
        false,
    )
    .unwrap();
    finish_owned(
        request.control(),
        occurrences,
        Ok::<(), CompilerError>(()),
        retire_occurrences,
    )
    .unwrap();

    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 12,
            storage: 101,
            ..CompilerUsage::default()
        }
    );
    request.try_publish().unwrap();
}

#[test]
fn nested_edit_and_file_rename_owners_replay_exactly_when_discarded() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    construct_and_discard_nested_rename_owners(&measured).unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    construct_and_discard_nested_rename_owners(&exact).unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
}

#[test]
fn text_owner_admission_refuses_before_materialization() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 0,
            storage: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = copy_prepaid_text(request.control(), "x").unwrap_err();

    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(request.usage(), CompilerUsage::default());
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn duplicate_replacement_retires_the_rejected_text_owner() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 15,
            storage: 104,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut values = HashSet::new();
    let mut capacity = 0;
    for _ in 0..2 {
        let value = copy_prepaid_text(request.control(), "x").unwrap();
        insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
    }
    assert_eq!(values.len(), 1);
    finish_owned(
        request.control(),
        values,
        Ok::<(), CompilerError>(()),
        |meter, values| {
            retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
                retire_text(meter, value)
            })
        },
    )
    .unwrap();

    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 15,
            storage: 104,
            ..CompilerUsage::default()
        }
    );
    request.try_publish().unwrap();
}

#[test]
fn sole_replacement_transfers_its_text_owner() {
    let request = CompilerRequest::new(
        CompilerLimits {
            work: 9,
            storage: 100,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut values = HashSet::new();
    let mut capacity = 0;
    let value = copy_prepaid_text(request.control(), "x").unwrap();
    insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
    let value = take_replacement(request.control(), values, capacity).unwrap();

    assert_eq!(value, "x");
    assert_eq!(
        request.usage(),
        CompilerUsage {
            work: 9,
            storage: 100,
            ..CompilerUsage::default()
        }
    );
    request.try_publish().unwrap();
}

#[test]
fn rejected_replacement_set_retires_every_text_owner() {
    const MESSAGE: &str = "two semantic renames require different text at the same token";

    let request = CompilerRequest::new(CompilerProfile::default());
    let mut values = HashSet::new();
    let mut capacity = 0;
    for value in ["x", "y"] {
        let value = copy_prepaid_text(request.control(), value).unwrap();
        insert_replacement(request.control(), &mut values, &mut capacity, value).unwrap();
    }
    let before = request.usage();
    let error = take_replacement(request.control(), values, capacity).unwrap_err();
    let after = request.usage();

    assert!(matches!(
        error,
        RenameError::Rejected(RenameFailure {
            code: "overlapping-renames",
            ..
        })
    ));
    let expected_work = MESSAGE.len() as u64
        + crate::compiler_control::materialize::AGGREGATE_RETIREMENT_WORK
        + crate::compiler_control::materialize::TEXT_RETIREMENT_WORK
        + crate::compiler_control::materialize::COLLECTION_SHELL_RETIREMENT_WORK
        + 2 * (COLLECTION_ELEMENT_RETIREMENT_WORK
            + crate::compiler_control::materialize::TEXT_RETIREMENT_WORK);
    assert_eq!(after.work - before.work, expected_work);
    request.try_publish().unwrap();
}

#[test]
fn early_replacement_rejection_retires_current_and_unvisited_buckets() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let occurrences = [
        Occurrence {
            identity: Identity::Module(0),
            module: 0,
            span: Span::new(0, 1),
            role: Role::Token,
            declaration: false,
        },
        Occurrence {
            identity: Identity::Module(1),
            module: 1,
            span: Span::new(0, 1),
            role: Role::Token,
            declaration: false,
        },
        Occurrence {
            identity: Identity::Module(2),
            module: 2,
            span: Span::new(0, 1),
            role: Role::Token,
            declaration: false,
        },
    ];
    let mut selected = Vec::new();
    let mut selected_capacity = 0;
    for (index, occurrence) in occurrences.iter().enumerate() {
        let mut bucket = Bucket::default();
        push_slot(
            request.control(),
            &mut bucket.values,
            &mut bucket.capacity,
            occurrence,
        )
        .unwrap();
        push_slot(
            request.control(),
            &mut selected,
            &mut selected_capacity,
            ((index, 0, 1), bucket),
        )
        .unwrap();
    }
    let mut selected = SelectedBuckets::new(selected, selected_capacity);
    let (_, current) = selected.next(request.control()).unwrap().unwrap();
    assert_eq!(selected.values.len(), 2);

    let mut replacements = HashSet::new();
    let mut replacements_capacity = 0;
    for replacement in ["x", "y"] {
        let replacement = copy_prepaid_text(request.control(), replacement).unwrap();
        insert_replacement(
            request.control(),
            &mut replacements,
            &mut replacements_capacity,
            replacement,
        )
        .unwrap();
    }
    let rejection =
        take_replacement(request.control(), replacements, replacements_capacity).unwrap_err();
    let before_cleanup = request.usage();
    let rejection = finish_owned(
        request.control(),
        current,
        Err::<(), _>(rejection),
        retire_selected_bucket,
    );
    let rejection = selected.finish(request.control(), rejection).unwrap_err();
    let after_cleanup = request.usage();

    assert!(matches!(
        rejection,
        RenameError::Rejected(RenameFailure {
            code: "overlapping-renames",
            ..
        })
    ));
    assert_eq!(after_cleanup.work - before_cleanup.work, 9);
    assert_eq!(after_cleanup.storage, before_cleanup.storage);
    request.try_publish().unwrap();
}

#[test]
fn text_owners_cover_every_insertion_exit_after_construction() {
    for (target, before_insert, expected) in
        [(2, true, (2, 4)), (2, false, (6, 36)), (3, false, (7, 100))]
    {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = InsertionBudget {
                control: CompilerControl::new(CompilerLimits::V1.validate().unwrap()),
                stop,
                target,
                polls: Cell::new(0),
            };
            let run = || -> Result<(), CompilerError> {
                let mut values = HashSet::new();
                let mut capacity = 0;
                let value = copy_prepaid_text(&budget, "x")?;
                if before_insert {
                    budget.poll()?;
                }
                insert_replacement(&budget, &mut values, &mut capacity, value)
            };
            match stop {
                InjectedStop::Error => {
                    assert_eq!(run(), Err(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    assert_eq!(run(), Err(CompilerError::Cancelled));
                }
                InjectedStop::Panic => {
                    assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
                }
            }
            assert_eq!(
                budget.control.usage(),
                CompilerUsage {
                    work: expected.0,
                    storage: expected.1,
                    ..CompilerUsage::default()
                }
            );
        }
    }
}

#[test]
fn scalar_vec_shell_and_elements_have_exact_and_abnormal_boundaries() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut values = Vec::new();
    let mut capacity = 0;
    push_slot(measured.control(), &mut values, &mut capacity, 7u32).unwrap();
    let construction = measured.usage();
    charge_collection_retirement_walk(measured.control(), capacity, values.len()).unwrap();
    let usage = measured.usage();
    drop(values);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    let mut values = Vec::new();
    let mut capacity = 0;
    push_slot(exact.control(), &mut values, &mut capacity, 7u32).unwrap();
    charge_collection_retirement_walk(exact.control(), capacity, values.len()).unwrap();
    assert_eq!(exact.usage(), usage);
    drop(values);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: construction.work - 1,
            ..exact_limits(construction)
        }
        .validate()
        .unwrap(),
    );
    let mut values = Vec::new();
    let mut capacity = 0;
    let error = push_slot(one_under.control(), &mut values, &mut capacity, 7u32).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(values.is_empty());
    assert_eq!(capacity, 0);
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let mut values = Vec::new();
    let mut capacity = 0;
    push_slot(cancelled.control(), &mut values, &mut capacity, 7u32).unwrap();
    assert!(cancelled.cancel_handle().cancel());
    drop(values);
    assert_eq!(cancelled.usage(), construction);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn bucket_map_owns_both_collection_layers_before_nested_allocation() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
    let mut capacity = 0;
    ensure_bucket(measured.control(), &mut values, &mut capacity, 7, 4).unwrap();
    let bucket = values.get_mut(&7).unwrap();
    push_slot(
        measured.control(),
        &mut bucket.values,
        &mut bucket.capacity,
        11,
    )
    .unwrap();
    let construction = measured.usage();
    charge_bucket_map_retirement_walk(measured.control(), &values, capacity).unwrap();
    let usage = measured.usage();
    drop(values);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
    let mut capacity = 0;
    ensure_bucket(exact.control(), &mut values, &mut capacity, 7, 4).unwrap();
    let bucket = values.get_mut(&7).unwrap();
    push_slot(
        exact.control(),
        &mut bucket.values,
        &mut bucket.capacity,
        11,
    )
    .unwrap();
    charge_bucket_map_retirement_walk(exact.control(), &values, capacity).unwrap();
    assert_eq!(exact.usage(), usage);
    drop(values);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: construction.work - 1,
            ..exact_limits(construction)
        }
        .validate()
        .unwrap(),
    );
    let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
    let mut capacity = 0;
    ensure_bucket(one_under.control(), &mut values, &mut capacity, 7, 4).unwrap();
    let bucket = values.get_mut(&7).unwrap();
    let error = push_slot(
        one_under.control(),
        &mut bucket.values,
        &mut bucket.capacity,
        11,
    )
    .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(values.len(), 1);
    assert!(values[&7].values.is_empty());
    assert_eq!(values[&7].capacity, 0);
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let mut values: HashMap<u32, Bucket<u32>> = HashMap::new();
    let mut capacity = 0;
    ensure_bucket(cancelled.control(), &mut values, &mut capacity, 7, 4).unwrap();
    let bucket = values.get_mut(&7).unwrap();
    push_slot(
        cancelled.control(),
        &mut bucket.values,
        &mut bucket.capacity,
        11,
    )
    .unwrap();
    assert!(cancelled.cancel_handle().cancel());
    drop(values);
    assert_eq!(cancelled.usage(), construction);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn scalar_set_shell_and_members_have_exact_and_abnormal_boundaries() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let mut values = HashSet::new();
    let mut capacity = 0;
    insert_replacement(
        measured.control(),
        &mut values,
        &mut capacity,
        String::new(),
    )
    .unwrap();
    let construction = measured.usage();
    charge_collection_retirement_walk(measured.control(), capacity, values.len()).unwrap();
    let usage = measured.usage();
    drop(values);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    let mut values = HashSet::new();
    let mut capacity = 0;
    insert_replacement(exact.control(), &mut values, &mut capacity, String::new()).unwrap();
    charge_collection_retirement_walk(exact.control(), capacity, values.len()).unwrap();
    assert_eq!(exact.usage(), usage);
    drop(values);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: construction.work - 1,
            ..exact_limits(construction)
        }
        .validate()
        .unwrap(),
    );
    let mut values = HashSet::new();
    let mut capacity = 0;
    let error = insert_replacement(
        one_under.control(),
        &mut values,
        &mut capacity,
        String::new(),
    )
    .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(values.is_empty());
    assert!(capacity > 0);
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let mut values = HashSet::new();
    let mut capacity = 0;
    insert_replacement(
        cancelled.control(),
        &mut values,
        &mut capacity,
        String::new(),
    )
    .unwrap();
    assert!(cancelled.cancel_handle().cancel());
    drop(values);
    assert_eq!(cancelled.usage(), construction);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn nonempty_rename_replays_at_its_exact_measured_limits() {
    let session = complete_virtual_session();
    let measured = CompilerRequest::new(CompilerProfile::default());
    let change = session
        .rename_with_request(&measured, "a.wzi", 3, "renamed")
        .unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    assert_eq!(change.edits.len(), 1);
    assert_eq!(change.edits[0].file, "a.wzi");
    assert_eq!(change.edits[0].edits.len(), 1);
    assert_eq!(change.edits[0].edits[0].replacement, "renamed");
    assert!(change.renames.is_empty());

    let session = complete_virtual_session();
    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    let replayed = session
        .rename_with_request(&exact, "a.wzi", 3, "renamed")
        .unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    assert_eq!(replayed.edits.len(), change.edits.len());
    assert_eq!(replayed.edits[0].file, change.edits[0].file);
    assert_eq!(replayed.edits[0].edits, change.edits[0].edits);
    assert_eq!(replayed.renames.len(), change.renames.len());
}

#[test]
fn virtual_validation_has_an_exact_success_bill() {
    let session = virtual_session();
    let measured = CompilerRequest::new(CompilerProfile::default());
    session
        .validate_virtual(
            &measured,
            &session.role,
            &HashMap::new(),
            &[],
            &HashMap::new(),
        )
        .unwrap();
    let usage = measured.usage();
    measured.try_publish().unwrap();

    let session = virtual_session();
    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    session
        .validate_virtual(&exact, &session.role, &HashMap::new(), &[], &HashMap::new())
        .unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
}

#[test]
fn virtual_module_owners_precede_partial_reanalysis_cancellation() {
    let session = virtual_session();
    let measured = CompilerRequest::new(CompilerProfile::default());
    let calls = std::cell::Cell::new(0);
    let boundary = std::cell::Cell::new(0);
    assert!(matches!(
        cancel_second_virtual_analysis(&measured, &session, &calls, &boundary),
        Err(RenameError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(calls.get(), 2);
    let usage = measured.usage();
    let boundary = boundary.get();
    assert_eq!(usage.work, boundary);
    assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    let calls = std::cell::Cell::new(0);
    let exact_boundary = std::cell::Cell::new(0);
    assert!(matches!(
        cancel_second_virtual_analysis(&exact, &session, &calls, &exact_boundary),
        Err(RenameError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(calls.get(), 2);
    assert_eq!(exact_boundary.get(), boundary);
    assert_eq!(exact.usage(), usage);
    assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

    let one_under = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: boundary - 1,
            ..exact_limits(usage)
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let refused_boundary = std::cell::Cell::new(0);
    let error =
        match cancel_second_virtual_analysis(&one_under, &session, &calls, &refused_boundary) {
            Ok(_) => panic!("second virtual module did not require its retirement permit"),
            Err(RenameError::Compiler(error)) => error,
            Err(RenameError::Rejected(error)) => panic!("unexpected rename rejection: {error}"),
        };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(calls.get(), 1);
    assert_eq!(refused_boundary.get(), 0);
    assert_eq!(
        one_under.usage().work,
        boundary - project::MODULE_DATA_RETIREMENT_WORK
    );
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn declaration_index_preserves_recovery_and_duplicate_identities() {
    let source = "struct Token { value: Int }\nstruct Token { other: Int }\nenum Choice { First }\nenum Choice { Second }\nlet token = 1\nlet token = 2\nstruct { value: Int }\nenum { Missing }\nlet = 3\n";
    let session = session_of(&[("left", source), ("right", source)]);
    let request = CompilerRequest::new(CompilerProfile::default());
    let meter = request.control();
    let world = &session.checked.world;
    let declarations = DeclarationIndex::new(meter, world).unwrap();
    let mut recovered = 0;
    let mut rejected = 0;
    for (index, module) in session.modules.iter().enumerate() {
        if module.is_standard() {
            continue;
        }
        let module_id = checked_module_id(meter, index).unwrap();
        for item in module.ast().written_items() {
            let (kind, name, expected) = match item {
                ast::Item::Struct(def) => (
                    DeclarationKind::Struct,
                    &def.name,
                    world.structs.iter().position(|info| {
                        info.module == module_id && info.name_span == def.name.span
                    }),
                ),
                ast::Item::Enum(def) => (
                    DeclarationKind::Enum,
                    &def.name,
                    world.enums.iter().position(|info| {
                        info.module == module_id && info.name_span == def.name.span
                    }),
                ),
                ast::Item::Const(def) => (
                    DeclarationKind::Constant,
                    &def.name,
                    world.consts.iter().position(|info| {
                        info.module == module_id && info.name_span == def.name.span
                    }),
                ),
                _ => continue,
            };
            let actual = declarations.get(meter, kind, module_id, name.span).unwrap();
            assert_eq!(actual, expected.map(|id| u32::try_from(id).unwrap()));
            recovered += usize::from(name.text.is_empty() && actual.is_some());
            rejected += usize::from(!name.text.is_empty() && actual.is_none());
            assert_eq!(
                declarations
                    .get(meter, kind, ModuleId(u32::MAX), name.span)
                    .unwrap(),
                None
            );
        }
    }
    assert!(recovered >= 6, "recovered declarations: {recovered}");
    assert!(rejected >= 6, "rejected duplicates: {rejected}");
    declarations.retire(meter).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn declaration_index_uses_full_keys_and_constant_lookup_work() {
    let session = session_of(&[("main", "struct Token { value: Int }\n")]);
    let request = CompilerRequest::new(CompilerProfile::default());
    let meter = request.control();
    let mut declarations = DeclarationIndex::new(meter, &session.checked.world).unwrap();
    let key = (DeclarationKind::Struct, ModuleId(10_000), Span::new(5, 10));
    declarations.insert(meter, key, 7).unwrap();
    declarations.insert(meter, key, 8).unwrap();
    let before = meter.usage();
    assert_eq!(
        declarations.get(meter, key.0, key.1, key.2).unwrap(),
        Some(7)
    );
    let lookup_work = meter.usage().work - before.work;
    for offset in 0..1000 {
        declarations
            .insert(
                meter,
                (
                    DeclarationKind::Enum,
                    ModuleId(10_000),
                    Span::new(5, 10 + offset),
                ),
                offset,
            )
            .unwrap();
    }
    let before = meter.usage();
    assert_eq!(
        declarations.get(meter, key.0, key.1, key.2).unwrap(),
        Some(7)
    );
    assert_eq!(meter.usage().work - before.work, lookup_work);
    assert_eq!(
        declarations
            .get(meter, DeclarationKind::Enum, key.1, key.2)
            .unwrap(),
        Some(0)
    );
    assert_eq!(
        declarations
            .get(meter, key.0, key.1, Span::new(5, 11))
            .unwrap(),
        None
    );
    declarations.retire(meter).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn declaration_index_owns_partial_construction_and_retirement_on_every_exit() {
    let session = session_of(&[(
        "main",
        "struct Token { value: Int }\nenum Choice { First }\nlet token = 1\n",
    )]);
    let world = &session.checked.world;
    let run = |budget: &dyn Budget| {
        let declarations = DeclarationIndex::new(budget, world)?;
        let queried = declarations.get(
            budget,
            DeclarationKind::Struct,
            ModuleId(u32::MAX),
            Span::new(0, 0),
        );
        finish_owned(budget, declarations, queried, |budget, declarations| {
            declarations.retire(budget)
        })
    };
    let measured = DeclarationBoundary {
        control: CompilerControl::new(CompilerProfile::default()),
        calls: Cell::new(0),
        stop: None,
    };
    assert_eq!(run(&measured).unwrap(), None);
    let usage = measured.control.usage();
    for (work, storage, succeeds) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let meter = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(run(&meter).is_ok(), succeeds);
    }
    for target in 1..=measured.calls.get() {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let meter = DeclarationBoundary {
                control: CompilerControl::new(CompilerProfile::default()),
                calls: Cell::new(0),
                stop: Some((target, stop)),
            };
            let result = catch_unwind(AssertUnwindSafe(|| run(&meter)));
            if matches!(stop, InjectedStop::Panic) {
                assert!(result.is_err(), "target {target}");
            } else {
                assert!(result.unwrap().is_err(), "target {target}");
                let usage = meter.control.usage();
                assert!(meter.control.charge_work(1).is_err());
                assert_eq!(meter.control.usage(), usage);
            }
        }
    }
    assert_eq!(
        session.modules[0].source,
        "struct Token { value: Int }\nenum Choice { First }\nlet token = 1\n"
    );
}

#[test]
fn an_interface_renames_with_its_bounds_and_conformances() {
    let session = session_of(&[(
        "main",
        "interface Describe {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n\nconform Point to Describe {\n    fn describe(point: Point) -> String {\n        \"point\"\n    }\n}\n\nfn show<T: Describe + Show>(value: T) -> String {\n    \"{value}\"\n}\n",
    )]);
    assert_eq!(
        renamed(&session, "main.wzi", "Describe", "Describes"),
        [
            "interface Describes {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n\nconform Point to Describes {\n    fn describe(point: Point) -> String {\n        \"point\"\n    }\n}\n\nfn show<T: Describes + Show>(value: T) -> String {\n    \"{value}\"\n}\n"
        ]
    );
}

/// A written binding is a separate name; a bare import's binding follows the rename.
#[test]
fn a_std_path_is_never_an_occurrence_of_a_project_module_named_std() {
    let main = "import std as project\nimport std.fs\n\nfn main() {}\n";
    let session = session_of(&[("main", main), ("std", "pub struct Thing {}\n")]);
    let edited = renamed(&session, "std.wzi", "pub", "util");
    assert_eq!(
        edited[0],
        "import util as project\nimport std.fs\n\nfn main() {}\n"
    );

    let main = "import std.Describe as Bound\n\nfn main() {}\n";
    let session = session_of(&[
        ("main", main),
        (
            "std",
            "pub interface Describe {\n    fn describe(value: Self) -> String\n}\n",
        ),
    ]);
    let edited = renamed(&session, "std.wzi", "Describe", "Describes");
    assert_eq!(edited[0], main);
}

#[test]
fn an_interface_renames_across_the_modules_that_import_it() {
    let shapes = "pub interface Describe {\n    fn describe(value: Self) -> String\n}\n";
    let renamed_shapes = "pub interface Describes {\n    fn describe(value: Self) -> String\n}\n";
    let session = session_of(&[
        (
            "main",
            "import shapes\nimport shapes.Describe as Describing\n\nfn first<T: Describing>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describe>(value: T) -> T {\n    value\n}\n",
        ),
        ("shapes", shapes),
    ]);
    assert_eq!(
        renamed(&session, "shapes.wzi", "Describe", "Describes"),
        [
            "import shapes\nimport shapes.Describes as Describing\n\nfn first<T: Describing>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describes>(value: T) -> T {\n    value\n}\n",
            renamed_shapes,
        ]
    );
    let session = session_of(&[
        (
            "main",
            "import shapes\nimport shapes.Describe\n\nfn first<T: Describe>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describe>(value: T) -> T {\n    value\n}\n",
        ),
        ("shapes", shapes),
    ]);
    assert_eq!(
        renamed(&session, "shapes.wzi", "Describe", "Describes"),
        [
            "import shapes\nimport shapes.Describes\n\nfn first<T: Describes>(value: T) -> T {\n    value\n}\n\nfn second<T: shapes.Describes>(value: T) -> T {\n    value\n}\n",
            renamed_shapes,
        ]
    );
}

#[test]
fn a_conformance_parameter_renames_with_its_uses_in_the_block() {
    let session = session_of(&[(
        "main",
        "struct Pair<T> {\n    first: T\n}\n\nconform Pair<T: Show> to Describe {\n    fn describe(pair: Pair<T>) -> String {\n        \"pair\"\n    }\n}\n",
    )]);
    assert_eq!(
        renamed(&session, "main.wzi", "T: Show", "Item"),
        [
            "struct Pair<T> {\n    first: T\n}\n\nconform Pair<Item: Show> to Describe {\n    fn describe(pair: Pair<Item>) -> String {\n        \"pair\"\n    }\n}\n"
        ]
    );
}

#[test]
fn a_type_named_like_a_derived_trait_leaves_bounds_alone() {
    let session = session_of(&[(
        "main",
        "struct Show {\n    x: Int\n}\n\nfn shown<T: Show>(value: T) -> T {\n    value\n}\n\nfn make() -> Show {\n    Show(x: 1)\n}\n",
    )]);
    assert_eq!(
        renamed(&session, "main.wzi", "Show", "Shown"),
        [
            "struct Shown {\n    x: Int\n}\n\nfn shown<T: Show>(value: T) -> T {\n    value\n}\n\nfn make() -> Shown {\n    Shown(x: 1)\n}\n"
        ]
    );
}

#[test]
fn a_requirement_renames_with_its_implementations_and_their_calls() {
    let session = session_of(&[("main", REQUIREMENT)]);
    let renamed_source = REQUIREMENT.replace("describe(", "render(");
    assert_eq!(renamed_source.matches("render(").count(), 6);
    for needle in [
        "describe(value: Self",
        "describe(label: Label",
        "describe(label)",
    ] {
        assert_eq!(
            renamed(&session, "main.wzi", needle, "render"),
            std::slice::from_ref(&renamed_source),
            "from {needle}"
        );
    }
}

#[test]
fn an_interface_and_a_type_never_rename_into_one_name() {
    let session = session_of(&[(
        "main",
        "interface Describe {\n    fn describe(value: Self) -> String\n}\n\nstruct Point {\n    x: Int\n}\n",
    )]);
    let index = session
        .modules
        .iter()
        .position(|module| module.path == "main.wzi")
        .unwrap();
    for (needle, new_name) in [("Describe", "Point"), ("Point", "Describe")] {
        let offset = session.modules[index].source.find(needle).unwrap() as u32;
        let Err(RenameError::Rejected(failure)) = session.rename("main.wzi", offset, new_name)
        else {
            panic!("renaming `{needle}` to `{new_name}` is refused");
        };
        assert_eq!(failure.code, "rename-collision");
        assert!(
            failure.message.contains("`duplicate-name`"),
            "{}",
            failure.message
        );
    }
}
