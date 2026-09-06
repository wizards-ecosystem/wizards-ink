use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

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

#[test]
fn type_constructors_admit_their_records_and_actual_box_storage() {
    for (kind, work, storage) in [(0, 1, 64), (1, 1, 128), (2, 2, 136)] {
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
fn an_empty_module_begins_with_owned_empty_maps_and_storage() {
    for (work, storage, success) in [(3, 452, true), (2, 452, false), (3, 451, false)] {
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
            assert_eq!(info.storage.types.capacity, 0);
            assert_eq!(info.storage.values.capacity, 0);
            assert_usage(&control, 3, 452);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
}

#[test]
fn replacement_preserves_the_key_and_capacity_and_prepares_old_value_disposal() {
    for (work, bytes, success) in [(19, 232, true), (18, 232, false), (19, 231, false)] {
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
            assert_usage(&control, 19, 232);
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
    assert_usage(&control, 5, 164);
}

#[test]
fn builtin_selection_bills_row_and_comparison_separately() {
    let builtins = [
        BuiltinSig {
            name: "x",
            generics: 0,
            params: Vec::new(),
            ret: Ty::Int,
            first_inout: false,
            kind: Builtin::Sqrt,
        },
        BuiltinSig {
            name: "x",
            generics: 0,
            params: Vec::new(),
            ret: Ty::Int,
            first_inout: false,
            kind: Builtin::EnvArgs,
        },
    ];
    let exact = control(4, 0);
    assert_eq!(
        id_of(&Controlled(&exact), &builtins, Builtin::EnvArgs).unwrap(),
        BuiltinId(1)
    );
    assert_usage(&exact, 4, 0);
    let below = control(3, 0);
    assert!(matches!(
        id_of(&Controlled(&below), &builtins, Builtin::EnvArgs),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let exact = control(11, 160);
    assert_eq!(
        ids_of(&Controlled(&exact), &builtins, "x").unwrap(),
        [BuiltinId(0)]
    );
    assert_usage(&exact, 11, 160);
}

#[test]
fn ordinary_and_controlled_bootstraps_preserve_the_complete_declared_projection() {
    let ordinary = World::new();
    let control = CompilerControl::new(CompilerProfile::default());
    let controlled = World::new_in(&control).unwrap();
    assert_eq!(controlled.builtins.len(), 125);
    assert_eq!(controlled.range, StructId(0));
    assert_eq!(controlled.caps, StructId(1));
    assert_eq!(controlled.option, EnumId(0));
    assert_eq!(controlled.result, EnumId(1));
    assert_eq!(controlled.parse_error, EnumId(2));
    assert_eq!(controlled.fs_error, EnumId(3));
    assert_eq!(controlled.desc, EnumId(4));
    assert_eq!(ordinary.builtins.len(), controlled.builtins.len());
    for (left, right) in ordinary.builtins.iter().zip(&controlled.builtins) {
        assert_eq!(left.name, right.name);
        assert_eq!(left.generics, right.generics);
        assert_eq!(left.params, right.params);
        assert_eq!(left.ret, right.ret);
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
            "env", "fs", "fs.read", "fs.write", "io", "proc", "random", "time"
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
