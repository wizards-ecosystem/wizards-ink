use super::*;
use crate::check::types::materialize::Ordinary;
use crate::check::types::{EnumId, ModuleId, StructId};
use crate::check::world::{EnumInfo, StructInfo};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

fn limited(work: u64, storage: u64) -> CompilerControl {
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

fn empty_world() -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    world.resource_shapes = ResourceShapes::default();
    world
}

fn structure(name: &str, fields: Vec<(String, Ty)>, resource: bool) -> StructInfo {
    StructInfo {
        module: ModuleId(0),
        name: name.into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: u32::from(!resource),
        generic_names: if resource {
            Vec::new()
        } else {
            vec!["T".into()]
        },
        bounds: if resource {
            Vec::new()
        } else {
            vec![TraitSet::new()]
        },
        fields,
        is_pub: false,
        is_opaque: false,
        is_resource: resource,
        close: None,
        span: Span::new(0, 0),
    }
}

#[test]
fn empty_fixpoint_has_exact_work_and_storage_refusal_boundaries() {
    for (work, storage, succeeds) in [(6, 64, true), (7, 65, true), (5, 64, false), (6, 63, false)]
    {
        let mut world = empty_world();
        let budget = limited(work, storage);
        let result = world.refresh_resource_shapes_in(&budget);
        if succeeds {
            result.unwrap();
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 6,
                    storage: 64,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
        assert!(world.resource_shapes.structs.is_empty());
        assert!(world.resource_shapes.enums.is_empty());
    }
}

#[test]
fn scalar_formulas_bill_result_transfer_and_selected_disposal() {
    let world = empty_world();
    for (ty, work, storage, params) in [
        (Ty::Int, 10, 192, vec![]),
        (Ty::Param(0), 11, 288, vec![0]),
        (Ty::List(Box::new(Ty::Param(0))), 14, 352, vec![0]),
    ] {
        for (work_limit, storage_limit) in
            [(work, storage), (work - 1, storage), (work, storage - 1)]
        {
            let budget = limited(work_limit, storage_limit);
            let result = world.cleanup_params_in(&budget, &ty);
            if work_limit == work && storage_limit == storage {
                assert_eq!(result.unwrap(), params);
                assert_eq!(
                    budget.usage(),
                    CompilerUsage {
                        work,
                        storage,
                        ..CompilerUsage::default()
                    }
                );
            } else {
                assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            }
        }
    }
    for (ty, bounds, work, storage, expected) in [
        (Ty::Int, vec![], 12, 192, false),
        (Ty::Param(0), vec![], 16, 288, true),
        (Ty::Param(0), vec![TraitSet::new()], 17, 288, true),
        (
            Ty::Param(0),
            vec![TraitSet::from([Trait::Eq, Trait::Ord])],
            17,
            288,
            true,
        ),
        (
            Ty::Param(0),
            vec![TraitSet::from([Trait::Eq, Trait::Hash, Trait::Copy])],
            17,
            288,
            false,
        ),
        (
            Ty::Param(0),
            vec![TraitSet::from([Trait::Copy])],
            17,
            288,
            false,
        ),
    ] {
        let budget = limited(work, storage);
        assert_eq!(
            world.holds_resource_with_bounds_in(&budget, &ty, &bounds),
            Ok(expected)
        );
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        let refused = limited(work - 1, storage);
        assert!(matches!(
            world.holds_resource_with_bounds_in(&refused, &ty, &bounds),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn sorted_union_prepares_entry_growth_and_preserves_duplicates() {
    for storage in [383, 384] {
        let budget = limited(13, storage);
        let mut left = Formula::param(2, &Controlled(&budget)).unwrap();
        let right = Formula::param(0, &Controlled(&budget)).unwrap();
        let result = left.union(right, &Controlled(&budget));
        if storage == 383 {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(left.params, [2]);
        } else {
            result.unwrap();
            assert_eq!(left.params, [0, 2]);
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 13,
                    storage: 384,
                    ..CompilerUsage::default()
                }
            );
        }
    }
    let budget = limited(13, 480);
    let mut left = Formula::param(2, &Controlled(&budget)).unwrap();
    let right = Formula::param(2, &Controlled(&budget)).unwrap();
    left.union(right, &Controlled(&budget)).unwrap();
    assert_eq!(left.params, [2]);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 11,
            storage: 320,
            ..CompilerUsage::default()
        }
    );

    let right = Formula::param(0, &Controlled(&budget)).unwrap();
    let before = budget.usage();
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        left.union(right, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(left.params, [2]);
    assert_eq!(budget.usage(), before);
}

#[test]
fn recursive_shapes_reach_the_same_fixed_point_and_keep_fixed_resources() {
    let mut world = empty_world();
    world.structs.push(structure(
        "A",
        vec![("b".into(), Ty::Struct(StructId(1), vec![Ty::Param(0)]))],
        false,
    ));
    world.structs.push(structure(
        "B",
        vec![
            ("a".into(), Ty::Struct(StructId(0), vec![Ty::Param(0)])),
            ("value".into(), Ty::Param(0)),
        ],
        false,
    ));
    world.enums.push(EnumInfo {
        module: ModuleId(0),
        name: "E".into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 1,
        generic_names: vec!["T".into()],
        bounds: vec![TraitSet::new()],
        variants: vec![
            (
                "Again".into(),
                vec![Ty::Enum(EnumId(0), vec![Ty::Param(0)])],
            ),
            (
                "Item".into(),
                vec![Ty::Struct(StructId(0), vec![Ty::Param(0)])],
            ),
        ],
        is_pub: false,
        is_opaque: false,
        span: Span::new(0, 0),
    });
    let expected = ordinary(ResourceShapes::solve(&world, &Ordinary));
    let budget = CompilerControl::new(CompilerProfile::default());
    world.refresh_resource_shapes_in(&budget).unwrap();
    for (actual, expected) in world
        .resource_shapes
        .structs
        .iter()
        .chain(&world.resource_shapes.enums)
        .zip(expected.structs.iter().chain(&expected.enums))
    {
        assert_eq!(actual.params, [0]);
        assert!(ordinary(actual.equal(expected, &Ordinary)));
    }
    let ty = Ty::Enum(EnumId(0), vec![Ty::Param(0)]);
    let copy = [TraitSet::from([Trait::Copy])];
    assert!(
        !world
            .holds_resource_with_bounds_in(&budget, &ty, &copy)
            .unwrap()
    );
    assert_eq!(world.cleanup_params_in(&budget, &ty).unwrap(), [0]);
    assert_eq!(world.cleanup_params(&ty), BTreeSet::from([0]));

    world.structs.push(structure("R", Vec::new(), true));
    world.structs[1]
        .fields
        .push(("fixed".into(), Ty::Struct(StructId(2), Vec::new())));
    world.refresh_resource_shapes_in(&budget).unwrap();
    assert!(
        world
            .holds_resource_with_bounds_in(&budget, &ty, &copy)
            .unwrap()
    );
    assert_eq!(world.cleanup_params_in(&budget, &ty).unwrap(), [0]);
    for ty in [
        Ty::Task(Box::new(ty)),
        Ty::Chan(Box::new(Ty::Param(0))),
        Ty::Fn(vec![Ty::Param(0)], Box::new(Ty::Param(0))),
    ] {
        assert!(!world.holds_resource_in(&budget, &ty).unwrap());
        assert!(world.cleanup_params_in(&budget, &ty).unwrap().is_empty());
    }
}

#[test]
fn formula_equality_ignores_retained_capacity_and_compares_ordered_members() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let mut left = Formula::param(0, &Controlled(&setup)).unwrap();
    left.union(
        Formula::param(1, &Controlled(&setup)).unwrap(),
        &Controlled(&setup),
    )
    .unwrap();
    let mut right = Formula::new(false, &Controlled(&setup)).unwrap();
    for index in 0..5 {
        right
            .union(
                Formula::param(index, &Controlled(&setup)).unwrap(),
                &Controlled(&setup),
            )
            .unwrap();
    }
    right.params.truncate(2);
    let budget = limited(8, 0);
    assert!(left.equal(&right, &Controlled(&budget)).unwrap());
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 8,
            ..CompilerUsage::default()
        }
    );
    right.params[1] = 2;
    assert!(!left.equal(&right, &Controlled(&limited(8, 0))).unwrap());
    assert!(matches!(
        left.equal(&right, &Controlled(&limited(7, 0))),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

struct CancelAtPublication(CompilerControl);

impl Budget for CancelAtPublication {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.0.charge(usage)?;
        if self.0.usage().work == 19 {
            assert!(self.0.cancel_handle().cancel());
        }
        Ok(())
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.0.poll()
    }
    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.0.stop_error(error)
    }
    fn overflow_error(&self) -> CompilerError {
        self.0.overflow_error()
    }
}

#[test]
fn cancellation_after_preparation_preserves_the_published_shape_owner() {
    let mut world = empty_world();
    world.structs.push(structure("T", Vec::new(), false));
    world.refresh_resource_shapes_with(&Ordinary).unwrap();
    let before = world.resource_shapes.structs.as_ptr();
    let budget = CancelAtPublication(limited(19, 224));
    assert_eq!(
        world.refresh_resource_shapes_in(&budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(world.resource_shapes.structs.as_ptr(), before);
    assert!(!world.resource_shapes.structs[0].always);
    assert!(world.resource_shapes.structs[0].params.is_empty());
    assert_eq!(
        budget.0.usage(),
        CompilerUsage {
            work: 19,
            storage: 224,
            ..CompilerUsage::default()
        }
    );
}
