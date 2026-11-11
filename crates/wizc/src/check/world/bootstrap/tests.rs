use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::check::infer::TableStorage;
use crate::check::types::Ty;
use crate::check::types::materialize::Materializer;
use crate::check::world::SignatureTypeCheck;
use crate::check::world::materialize::{function, leaf, map, tuple, unary};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

struct StopAtPoll {
    control: CompilerControl,
    target: usize,
    stop: InjectedStop,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl StopAtPoll {
    fn new(target: usize, stop: InjectedStop) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            stop,
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }
}

impl Budget for StopAtPoll {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if poll != self.target {
            return self.control.poll();
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match self.stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            InjectedStop::Panic => panic!("poll {poll}"),
        }
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

struct StopAtAdmission {
    control: CompilerControl,
    at: usize,
    admissions: Cell<usize>,
    panic: bool,
}

impl StopAtAdmission {
    fn new(at: usize, panic: bool) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            at,
            admissions: Cell::new(0),
            panic,
        }
    }
}

impl Budget for StopAtAdmission {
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
        self.control.admit_retirement(work)?;
        let admissions = self.admissions.get() + 1;
        self.admissions.set(admissions);
        if admissions == self.at {
            assert!(!self.panic, "producer panic after retirement admission");
            self.control.cancel_handle().cancel();
        }
        Ok(())
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn assert_usage(control: &CompilerControl, work: u64, storage: u64) {
    assert_eq!(
        control.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
}

fn admitted_map(budget: &StopAtPoll) -> Result<Ty, CompilerError> {
    let meter = Controlled(budget);
    let key = leaf(&meter, || Ty::Int)?;
    let value = leaf(&meter, || Ty::Str)?;
    map(&meter, key, value)
}

fn admitted_function(budget: &StopAtPoll) -> Result<Ty, CompilerError> {
    let meter = Controlled(budget);
    let params = vector(&meter)?;
    let return_type = leaf(&meter, || Ty::Bool)?;
    function(
        &meter,
        params,
        return_type,
        crate::check::types::Row::free(),
    )
}

fn map_signature_check(control: &CompilerControl) -> Vec<SignatureTypeCheck> {
    let meter = Controlled(control);
    let mut checks = vector(&meter).unwrap();
    let check = record(&meter, || {
        Ok(SignatureTypeCheck::MapKey {
            key: leaf(&meter, || Ty::Int)?,
            bounds: vector(&meter)?,
            names: vector(&meter)?,
            span: Span::new(0, 0),
        })
    })
    .unwrap();
    meter.grow(&mut checks, &mut 0, 1).unwrap();
    checks.push(check);
    checks
}

#[test]
fn type_constructors_admit_their_records_and_actual_box_storage() {
    for (kind, work, storage) in [(0, 2, 64), (1, 3, 128), (2, 5, 136)] {
        for (work_limit, storage_limit, success) in [
            (work, storage, true),
            (work + 1, storage + 1, true),
            (work - 1, storage, false),
            (work, storage - 1, false),
        ] {
            let control = control(work_limit, storage_limit);
            let meter = Controlled(&control);
            let make = || {
                Ok::<_, CompilerError>(match kind {
                    0 => leaf(&meter, || Ty::Int)?,
                    1 => tuple(&meter, sequence![&meter;])?,
                    _ => unary(&meter, leaf(&meter, || Ty::Int)?, Ty::List)?,
                })
            };
            if success {
                let value = make().unwrap();
                assert_eq!(
                    value,
                    match kind {
                        0 => Ty::Int,
                        1 => Ty::unit(),
                        _ => Ty::List(Box::new(Ty::Int)),
                    }
                );
                assert_usage(&control, work, storage);
            } else {
                assert!(matches!(make(), Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
}

#[test]
fn map_second_box_preserves_abnormal_stops_after_admitting_the_whole_input() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPoll::new(9, stop);
        let run = || admitted_map(&budget);
        match stop {
            InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(budget.polls.get(), 9);
        assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1, 1, 1]);
        let expected = CompilerUsage {
            work: 8,
            storage: 208,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            InjectedStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                );
                assert_eq!(budget.control.poll(), Err(CompilerError::Invalidated));
            }
            InjectedStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled));
                assert_eq!(budget.control.poll(), Err(CompilerError::Cancelled));
            }
            InjectedStop::Panic => assert_eq!(budget.control.stop_reason(), None),
        }
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn function_return_box_preserves_abnormal_stops_after_admitting_the_whole_input() {
    for stop in [
        InjectedStop::Error,
        InjectedStop::Cancel,
        InjectedStop::Panic,
    ] {
        let budget = StopAtPoll::new(6, stop);
        let run = || admitted_function(&budget);
        match stop {
            InjectedStop::Error => assert_eq!(run(), Err(CompilerError::Invalidated)),
            InjectedStop::Cancel => assert_eq!(run(), Err(CompilerError::Cancelled)),
            InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
        }
        assert_eq!(budget.polls.get(), 6);
        assert_eq!(&*budget.admitted.borrow(), &[1, 1, 1, 1]);
        let expected = CompilerUsage {
            work: 6,
            storage: 200,
            ..CompilerUsage::default()
        };
        assert_eq!(budget.usage_at_stop.get(), Some(expected));
        assert_eq!(budget.control.usage(), expected);
        match stop {
            InjectedStop::Error => {
                assert_eq!(
                    budget.control.stop_reason(),
                    Some(CompilerError::Invalidated)
                );
                assert_eq!(budget.control.poll(), Err(CompilerError::Invalidated));
            }
            InjectedStop::Cancel => {
                assert_eq!(budget.control.stop_reason(), Some(CompilerError::Cancelled));
                assert_eq!(budget.control.poll(), Err(CompilerError::Cancelled));
            }
            InjectedStop::Panic => assert_eq!(budget.control.stop_reason(), None),
        }
        assert_eq!(budget.control.usage(), expected);
    }
}

#[test]
fn an_empty_module_begins_with_owned_empty_maps_and_storage() {
    for (work, storage, success) in [(12, 516, true), (11, 516, false), (12, 515, false)] {
        let control = control(work, storage);
        let result = module(&Controlled(&control), &[], "m", &[], &[]);
        if success {
            let info = result.unwrap();
            assert_eq!(info.name, "m");
            assert!(info.types.is_empty());
            assert!(info.values.is_empty());
            assert!(info.variants.is_empty());
            assert!(info.imports.is_empty());
            assert!(info.marked_imports.is_empty());
            assert!(info.interfaces.is_empty());
            assert_eq!(info.storage.types.capacity, 0);
            assert_eq!(info.storage.values.capacity, 0);
            assert_usage(&control, 12, 516);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn replacement_preserves_the_key_and_capacity_and_prepares_old_value_disposal() {
    for (work, bytes, success) in [(14, 228, true), (13, 228, false), (14, 227, false)] {
        let control = control(work, bytes);
        let meter = Controlled(&control);
        let mut values = HashMap::new();
        let mut storage = super::super::storage::MapStorage::default();
        storage
            .insert(&meter, &mut values, "a", || {
                record(&meter, || Ok(TypeDef::Struct(StructId(0))))
            })
            .unwrap();
        assert_usage(&control, 8, 164);
        let key_address = values.keys().next().unwrap().as_ptr();
        let result = storage.insert(&meter, &mut values, "a", || {
            record(&meter, || Ok(TypeDef::Enum(EnumId(1))))
        });
        if success {
            result.unwrap();
            assert_eq!(values["a"], TypeDef::Enum(EnumId(1)));
            assert_usage(&control, 14, 228);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(values["a"], TypeDef::Struct(StructId(0)));
        }
        assert_eq!(values.len(), 1);
        assert_eq!(values.keys().next().unwrap().as_ptr(), key_address);
        assert_eq!(storage.capacity, 4);
        assert_eq!(storage.key_bytes, 1);
    }
}

#[test]
fn cancellation_after_value_preparation_does_not_install_the_entry() {
    let control = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&control);
    let mut values = HashMap::new();
    let mut storage = super::super::storage::MapStorage::default();
    let result = storage.insert(&meter, &mut values, "a", || {
        record(&meter, || {
            control.cancel_handle().cancel();
            Ok(TypeDef::Struct(StructId(0)))
        })
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert!(values.is_empty());
    assert_eq!(storage.capacity, 4);
    assert_eq!(storage.key_bytes, 0);
    assert_usage(&control, 5, 160);
}

#[test]
fn builtin_selection_bills_row_and_comparison_separately() {
    let builtins = [
        BuiltinSig {
            name: "x",
            generics: 0,
            params: Vec::new(),
            return_type: Ty::Int,
            first_inout: false,
            first_read: false,
            kind: Builtin::Sqrt,
        },
        BuiltinSig {
            name: "x",
            generics: 0,
            params: Vec::new(),
            return_type: Ty::Int,
            first_inout: false,
            first_read: false,
            kind: Builtin::EnvArgs,
        },
    ];
    let exact = control(6, 160);
    assert_eq!(
        ids_of_kind(&Controlled(&exact), &builtins, Builtin::EnvArgs).unwrap(),
        [BuiltinId(1)]
    );
    assert_usage(&exact, 6, 160);
    let below = control(5, 160);
    assert!(matches!(
        ids_of_kind(&Controlled(&below), &builtins, Builtin::EnvArgs),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let exact = control(13, 160);
    assert_eq!(
        ids_of(&Controlled(&exact), &builtins, "x").unwrap(),
        [BuiltinId(0)]
    );
    assert_usage(&exact, 13, 160);
}

#[test]
fn ordinary_and_controlled_bootstraps_preserve_the_complete_declared_projection() {
    let ordinary = World::new();
    let control = CompilerControl::new(CompilerProfile::default());
    let controlled = World::new_in(&control).unwrap();
    assert_eq!(controlled.builtins.len(), 686);
    assert_eq!(controlled.range, StructId(0));
    assert_eq!(controlled.caps, StructId(1));
    assert_eq!(controlled.utf8_error, StructId(2));
    assert_eq!(controlled.fault, StructId(3));
    assert_eq!(controlled.option, EnumId(0));
    assert_eq!(controlled.result, EnumId(1));
    assert_eq!(controlled.parse_error, EnumId(2));
    assert_eq!(controlled.fs_error, EnumId(3));
    assert_eq!(controlled.desc, EnumId(4));
    assert_eq!(controlled.fault_kind, EnumId(5));
    assert_eq!(ordinary.builtins.len(), controlled.builtins.len());
    for (left, right) in ordinary.builtins.iter().zip(&controlled.builtins) {
        assert_eq!(left.name, right.name);
        assert_eq!(left.generics, right.generics);
        assert_eq!(left.params, right.params);
        assert_eq!(left.return_type, right.return_type);
        assert_eq!(left.kind, right.kind);
        assert_eq!(left.first_inout, right.first_inout);
    }
    assert_eq!(ordinary.structs.len(), controlled.structs.len());
    for (left, right) in ordinary.structs.iter().zip(&controlled.structs) {
        assert_eq!(format!("{left:?}"), format!("{right:?}"));
    }
    assert_eq!(ordinary.enums.len(), controlled.enums.len());
    for (left, right) in ordinary.enums.iter().zip(&controlled.enums) {
        assert_eq!(format!("{left:?}"), format!("{right:?}"));
    }
    assert_eq!(ordinary.modules.len(), controlled.modules.len());
    for (left, right) in ordinary.modules.iter().zip(&controlled.modules) {
        assert_eq!(left.name, right.name);
        assert_eq!(left.types, right.types);
        assert_eq!(left.values, right.values);
        assert_eq!(left.variants, right.variants);
        assert_eq!(left.imports, right.imports);
        assert_eq!(left.marked_imports, right.marked_imports);
    }
    assert_eq!(ordinary.prelude_values, controlled.prelude_values);
    assert_eq!(ordinary.prelude_fns, controlled.prelude_fns);
    assert_eq!(ordinary.prelude_module, controlled.prelude_module);
    assert!(controlled.fns.is_empty());
    assert!(controlled.fn_sites.is_empty());
    assert!(controlled.consts.is_empty());
    assert!(controlled.tests.is_empty());
    assert_eq!(
        controlled
            .effects
            .all()
            .map(|id| controlled.effects.path(id))
            .collect::<Vec<_>>(),
        [
            "env", "fs", "fs.read", "fs.write", "io", "proc", "random", "secrets", "time"
        ]
    );
    for id in ordinary.effects.all() {
        assert_eq!(ordinary.effects.path(id), controlled.effects.path(id));
        assert_eq!(ordinary.effects.parent(id), controlled.effects.parent(id));
        assert_eq!(
            ordinary.effects.children(id),
            controlled.effects.children(id)
        );
        assert_eq!(
            ordinary.effects.is_declared(id),
            controlled.effects.is_declared(id)
        );
        assert_eq!(ordinary.effects.owner(id), controlled.effects.owner(id));
    }
    assert_eq!(
        format!("{:?}", ordinary.resource_shapes),
        format!("{:?}", controlled.resource_shapes)
    );
    assert!(control.usage().work > 0);
    assert!(control.usage().storage > 0);
}

#[test]
fn initial_cancellation_refuses_world_construction_without_a_partial_bill() {
    let control = CompilerControl::new(CompilerProfile::default());
    control.cancel_handle().cancel();
    assert!(matches!(
        World::new_in(&control),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(control.usage(), CompilerUsage::default());
}

#[test]
fn world_construction_and_orderly_retirement_have_exact_aggregate_boundaries() {
    let measured = CompilerControl::new(CompilerProfile::default());
    let world = World::new_in(&measured).unwrap();
    let construction = measured.usage();
    world.prepare_drop(&Controlled(&measured)).unwrap();
    let complete = measured.usage();
    assert!(complete.work > construction.work);
    drop(world);
    assert_eq!(measured.usage(), complete);

    let exact = control(complete.work, complete.storage);
    let world = World::new_in(&exact).unwrap();
    assert_eq!(exact.usage(), construction);
    world.prepare_drop(&Controlled(&exact)).unwrap();
    assert_eq!(exact.usage(), complete);
    drop(world);
    assert_eq!(exact.usage(), complete);

    let short_retirement = control(complete.work - 1, complete.storage);
    let world = World::new_in(&short_retirement).unwrap();
    assert!(matches!(
        world.prepare_drop(&Controlled(&short_retirement)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    drop(world);

    for limited in [
        control(construction.work - 1, construction.storage),
        control(construction.work, construction.storage - 1),
    ] {
        assert!(matches!(
            World::new_in(&limited),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn partial_world_unwind_uses_admission_without_new_charges() {
    let cancelled = StopAtAdmission::new(20, false);
    assert!(matches!(
        World::new_in(&cancelled),
        Err(CompilerError::Cancelled)
    ));
    let cancelled_usage = cancelled.control.usage();
    assert_eq!(cancelled.admissions.get(), 20);
    assert_eq!(cancelled.control.usage(), cancelled_usage);

    let panicking = StopAtAdmission::new(20, true);
    assert!(catch_unwind(AssertUnwindSafe(|| World::new_in(&panicking))).is_err());
    let panic_usage = panicking.control.usage();
    assert_eq!(panicking.admissions.get(), 20);
    assert_eq!(panicking.control.usage(), panic_usage);
}

#[test]
fn signature_checks_charge_admission_then_one_normal_traversal() {
    let normal = control(3031, 20_696);
    let checks = map_signature_check(&normal);
    assert_usage(&normal, 7, 352);
    let world = World::new();
    let mut diagnostics = Vec::new();
    let storage = TableStorage::default();
    world
        .validate_signature_types_in(&normal, ModuleId(0), checks, &mut diagnostics, &storage)
        .unwrap();
    assert!(diagnostics.is_empty());
    assert_usage(&normal, 3031, 20_696);

    let short = control(3030, 20_696);
    let checks = map_signature_check(&short);
    assert!(matches!(
        World::new().validate_signature_types_in(
            &short,
            ModuleId(0),
            checks,
            &mut Vec::new(),
            &TableStorage::default(),
        ),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let short = control(3031, 20_695);
    let checks = map_signature_check(&short);
    assert!(matches!(
        World::new().validate_signature_types_in(
            &short,
            ModuleId(0),
            checks,
            &mut Vec::new(),
            &TableStorage::default(),
        ),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let cancelled = CompilerControl::new(CompilerProfile::default());
    let checks = map_signature_check(&cancelled);
    assert_usage(&cancelled, 7, 352);
    cancelled.cancel_handle().cancel();
    assert_eq!(
        World::new().validate_signature_types_in(
            &cancelled,
            ModuleId(0),
            checks,
            &mut Vec::new(),
            &TableStorage::default(),
        ),
        Err(CompilerError::Cancelled)
    );
    assert_usage(&cancelled, 7, 352);
}
