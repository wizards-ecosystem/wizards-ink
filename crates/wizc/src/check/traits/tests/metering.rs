use crate::check::types::StructId;
use crate::check::world::StructInfo;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};
use crate::span::Span;

use super::super::*;

fn blame_from_ordinary(
    world: &World,
    from: ModuleId,
    ty: &Ty,
    wanted: Trait,
    bounds: &[TraitSet],
) -> Option<Ty> {
    ordinary(blame_with(world, from, ty, wanted, bounds, &Ordinary))
}

fn profile(work: u64, storage: u64) -> CompilerProfile {
    CompilerLimits {
        work,
        storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

fn empty_world() -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    settle(&mut world);
    world
}

fn settle(world: &mut World) {
    world
        .refresh_shapes_and_trait_tables_in(&crate::compiler_control::CompilerControl::new(
            CompilerProfile::default(),
        ))
        .unwrap();
}

fn structure(generics: u32, fields: Vec<Ty>) -> StructInfo {
    StructInfo {
        module: ModuleId(0),
        name: "S".into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics,
        generic_names: (0..generics).map(|index| format!("T{index}")).collect(),
        bounds: vec![TraitSet::new(); generics as usize],
        fields: fields
            .into_iter()
            .enumerate()
            .map(|(index, ty)| (format!("f{index}"), ty))
            .collect(),
        public: true,
        opaque: false,
        resource: false,
        task_bound: false,
        close: None,
        span: Span::new(0, 0),
    }
}

fn checked_holds(world: &World, from: ModuleId, ty: &Ty, wanted: Trait) -> bool {
    let budget = CompilerControl::new(CompilerProfile::default());
    holds_from_in(&budget, world, from, ty, wanted, &[]).unwrap()
}

fn checked_blame(world: &World, from: ModuleId, ty: &Ty, wanted: Trait) -> Option<Ty> {
    let budget = CompilerControl::new(CompilerProfile::default());
    blame_from_in(&budget, world, from, ty, wanted, &[]).unwrap()
}

#[test]
fn scalar_solver_and_public_request_have_exact_admission_and_sticky_stops() {
    let world = empty_world();
    let request = CompilerRequest::new(profile(71 + 59, 448 + 256));
    assert!(holds_from(&request, &world, ModuleId(0), &Ty::Int, Trait::Hash, &[]).unwrap());
    assert_eq!(
        request.control().usage(),
        CompilerUsage {
            work: 71,
            storage: 448,
            ..CompilerUsage::default()
        }
    );
    assert!(holds_from(&request, &world, ModuleId(0), &Ty::Int, Trait::Hash, &[]).unwrap());
    assert_eq!(
        request.control().usage(),
        CompilerUsage {
            work: 71 + 59,
            storage: 448 + 256,
            ..CompilerUsage::default()
        }
    );
    for (work, storage) in [(70, 448), (71, 447)] {
        let world = empty_world();
        let request = CompilerRequest::new(profile(work, storage));
        let error =
            holds_from(&request, &world, ModuleId(0), &Ty::Int, Trait::Hash, &[]).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(request.try_publish(), Err(error));
    }
    let cancelled = CompilerRequest::new(profile(71, 448));
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        holds_from(&cancelled, &world, ModuleId(0), &Ty::Int, Trait::Hash, &[]),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.control().usage(), CompilerUsage::default());
    let retry = CompilerRequest::new(profile(59, 256));
    assert!(holds_from(&retry, &world, ModuleId(0), &Ty::Int, Trait::Hash, &[]).unwrap());
    assert_eq!(
        retry.control().usage(),
        CompilerUsage {
            work: 59,
            storage: 256,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn scalar_blame_and_parameter_formulas_have_independent_exact_bills() {
    let world = empty_world();
    let request = CompilerRequest::new(profile(89, 640));
    assert_eq!(
        blame_from(&request, &world, ModuleId(0), &Ty::Float, Trait::Hash, &[]).unwrap(),
        Some(Ty::Float)
    );
    assert_eq!(
        request.control().usage(),
        CompilerUsage {
            work: 89,
            storage: 640,
            ..CompilerUsage::default()
        }
    );
    for (work, storage) in [(88, 640), (89, 639)] {
        let world = empty_world();
        let request = CompilerRequest::new(profile(work, storage));
        assert!(matches!(
            blame_from(&request, &world, ModuleId(0), &Ty::Float, Trait::Hash, &[]),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let budget = CompilerControl::new(profile(65, 352));
    assert!(
        holds_from_in(
            &budget,
            &world,
            ModuleId(0),
            &Ty::Param(0),
            Trait::Hash,
            &[TraitSet::from([Trait::Hash])],
        )
        .unwrap()
    );
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 65,
            storage: 352,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn ordered_formula_members_preserve_duplicates_and_selected_disposal_cost() {
    let budget = CompilerControl::new(profile(22, 224));
    let meter = Controlled(&budget);
    let mut formula = formula::Formula::param(2, &meter).unwrap();
    assert!(formula.params.insert(0, &meter).unwrap());
    assert!(!formula.params.insert(2, &meter).unwrap());
    assert_eq!(formula.params.items, [0, 2]);
    formula.prepare_drop(&meter).unwrap();
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work: 22,
            storage: 224,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn greatest_fixed_point_and_nominal_cycle_blame_keep_their_declared_order() {
    let mut world = empty_world();
    world
        .structs
        .push(structure(0, vec![Ty::Struct(StructId(1), Vec::new())]));
    world.structs.push(structure(0, vec![Ty::Float]));
    settle(&mut world);
    let a = Ty::Struct(StructId(0), Vec::new());
    assert!(!checked_holds(&world, ModuleId(0), &a, Trait::Hash));
    assert_eq!(
        checked_blame(&world, ModuleId(0), &a, Trait::Hash),
        Some(Ty::Float)
    );
    assert!(!holds_from_ordinary(
        &world,
        ModuleId(0),
        &a,
        Trait::Hash,
        &[]
    ));

    world.structs.clear();
    world
        .structs
        .push(structure(0, vec![Ty::List(Box::new(a.clone()))]));
    settle(&mut world);
    assert!(checked_holds(&world, ModuleId(0), &a, Trait::Hash));
    world.structs[0].fields.push(("bad".into(), Ty::Float));
    settle(&mut world);
    assert!(!checked_holds(&world, ModuleId(0), &a, Trait::Hash));
    assert_eq!(checked_blame(&world, ModuleId(0), &a, Trait::Hash), Some(a));

    world.structs.clear();
    world.structs.push(structure(
        1,
        vec![
            Ty::List(Box::new(Ty::Struct(
                StructId(0),
                vec![Ty::List(Box::new(Ty::Param(0)))],
            ))),
            Ty::Float,
        ],
    ));
    settle(&mut world);
    let start = Ty::Struct(StructId(0), vec![Ty::Int]);
    assert_eq!(
        checked_blame(&world, ModuleId(0), &start, Trait::Hash),
        Some(Ty::Struct(StructId(0), vec![Ty::List(Box::new(Ty::Int))]))
    );
}

#[test]
fn owned_blame_transfers_the_first_failing_child_and_preserves_opacity() {
    let mut world = empty_world();
    let function = Ty::Fn(
        Vec::new(),
        Box::new(Ty::Int),
        crate::check::types::Row::free(),
    );
    let contents = Ty::Tuple(vec![
        Ty::Int,
        Ty::Map(Box::new(Ty::Param(0)), Box::new(function)),
    ]);
    world.structs.push(structure(1, vec![contents]));
    settle(&mut world);
    let ty = Ty::Struct(StructId(0), vec![Ty::Float]);
    assert_eq!(
        checked_blame(&world, ModuleId(0), &ty, Trait::Hash),
        Some(Ty::Float)
    );
    assert_eq!(
        blame_from_ordinary(&world, ModuleId(0), &ty, Trait::Hash, &[]),
        Some(Ty::Float)
    );

    world.structs[0].fields = vec![("value".into(), Ty::Param(0))];
    world.structs[0].opaque = true;
    settle(&mut world);
    assert!(checked_holds(&world, ModuleId(0), &ty, Trait::Show));
    assert!(!checked_holds(&world, ModuleId(1), &ty, Trait::Show));
    assert!(checked_holds(&world, ModuleId(1), &ty, Trait::Copy));
    assert_eq!(
        checked_blame(&world, ModuleId(1), &ty, Trait::Show),
        Some(ty.clone())
    );
    world.structs[0].resource = true;
    settle(&mut world);
    assert!(!checked_holds(&world, ModuleId(0), &ty, Trait::Copy));
    assert!(!checked_holds(&world, ModuleId(1), &ty, Trait::Copy));
}

#[test]
fn modules_owning_no_opaque_nominal_share_one_solved_table() {
    fn bill(world: &World, from: ModuleId, ty: &Ty) -> CompilerUsage {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert!(holds_from_in(&budget, world, from, ty, Trait::Copy, &[]).unwrap());
        budget.usage()
    }
    let mut world = empty_world();
    world.structs.push(structure(0, vec![Ty::Int]));
    settle(&mut world);
    let ty = Ty::Struct(StructId(0), Vec::new());
    let solved = bill(&world, ModuleId(0), &ty);
    let shared = bill(&world, ModuleId(1), &ty);
    let again = bill(&world, ModuleId(2), &ty);
    assert!(solved.storage > shared.storage);
    assert_eq!(shared, again);

    world.structs[0].module = ModuleId(1);
    world.structs[0].opaque = true;
    settle(&mut world);
    let owner = bill(&world, ModuleId(1), &ty);
    let outsider = bill(&world, ModuleId(2), &ty);
    let outsider_again = bill(&world, ModuleId(3), &ty);
    assert!(owner.storage > outsider_again.storage);
    assert!(outsider.storage > outsider_again.storage);
    assert_eq!(bill(&world, ModuleId(4), &ty), outsider_again);
    assert!(bill(&world, ModuleId(1), &ty).storage < owner.storage);
}
