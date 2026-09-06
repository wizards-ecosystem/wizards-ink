use super::*;
use crate::check::types::materialize::Controlled;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

struct Names;

impl TypeNames for Names {
    fn struct_name(&self, _: StructId) -> &str {
        "Record"
    }

    fn enum_name(&self, _: EnumId) -> &str {
        "Choice"
    }

    fn param_name(&self, index: u32) -> Option<&str> {
        (index == 2).then_some("Elem")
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

fn boundary<T>(
    work: u64,
    storage: u64,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
    check: impl Fn(T),
) {
    for (work_limit, storage_limit) in [(work, storage), (work + 1, storage + 1)] {
        let budget = control(work_limit, storage_limit);
        check(run(&budget).unwrap());
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
    }
    for (work_limit, storage_limit) in [(work - 1, storage), (work, storage - 1)] {
        let budget = control(work_limit, storage_limit);
        assert!(matches!(
            run(&budget),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
}

#[test]
fn retirement_metadata_bills_inspection_without_charging_the_future_disposal() {
    for (ty, inspection, storage, retirement) in [
        (Ty::Int, 1, 96, 1),
        (Ty::unit(), 1, 96, 2),
        (Ty::List(Box::new(Ty::Int)), 3, 160, 3),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 5, 224, 4),
        (Ty::Fn(Vec::new(), Box::new(Ty::unit())), 3, 160, 5),
    ] {
        boundary(
            inspection,
            storage,
            |budget| ty.retirement_work_in(budget),
            |work| assert_eq!(work, retirement),
        );
    }
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(
        Ty::Int.retirement_work_in(&budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}

#[test]
fn variable_rewriting_uses_the_shared_walk_and_retains_callback_failures() {
    let input = Ty::Var(2);
    boundary(
        2,
        64,
        |budget| {
            input.rewrite_vars_in(budget, |index| {
                budget.work(1)?;
                budget.nodes(1)?;
                Ok(Ty::Param(index))
            })
        },
        |output| assert_eq!(output, Ty::Param(2)),
    );
    assert_eq!(input, Ty::Var(2));
    let budget = CompilerControl::new(CompilerProfile::default());
    assert_eq!(
        input.rewrite_vars_in(&budget, |_| {
            assert!(budget.cancel_handle().cancel());
            Ok(Ty::Error)
        }),
        Err(CompilerError::Cancelled)
    );
    let fresh = CompilerControl::new(CompilerProfile::default());
    let mut calls = 0;
    assert_eq!(
        Ty::Param(4)
            .rewrite_vars_in(&fresh, |_| {
                calls += 1;
                Ok(Ty::Error)
            })
            .unwrap(),
        Ty::Param(4)
    );
    assert_eq!(calls, 0);
}

#[test]
fn copy_charges_nodes_frames_vector_slots_and_box_ownership() {
    boundary(
        1,
        64,
        |budget| Ty::Int.copy_in(budget),
        |ty| assert_eq!(ty, Ty::Int),
    );
    let list = Ty::List(Box::new(Ty::Int));
    // Two nodes, two frames, two four-slot vectors, and one boxed owner.
    boundary(
        6,
        328,
        |budget| list.copy_in(budget),
        |ty| assert_eq!(ty, list),
    );
    let tuple = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
    // Three nodes/frames, three four-slot vectors; moving the result adds two work.
    boundary(
        11,
        480,
        |budget| tuple.copy_in(budget),
        |ty| assert_eq!(ty, tuple),
    );
    boundary(
        3,
        192,
        |budget| Ty::unit().copy_in(budget),
        |ty| assert!(ty.is_unit()),
    );
}

#[test]
fn equality_bills_both_nodes_and_stops_at_the_first_mismatch() {
    boundary(
        3,
        96,
        |budget| walk::equal(&Ty::Int, &Ty::Int, &Controlled(budget)),
        |same| assert!(same),
    );
    boundary(
        3,
        96,
        |budget| walk::equal(&Ty::Int, &Ty::Bool, &Controlled(budget)),
        |same| assert!(!same),
    );
    let left = Ty::Tuple(vec![Ty::Int, Ty::List(Box::new(Ty::Str))]);
    let right = Ty::Tuple(vec![Ty::Bool, Ty::List(Box::new(Ty::Bool))]);
    boundary(
        10,
        224,
        |budget| walk::equal(&left, &right, &Controlled(budget)),
        |same| assert!(!same),
    );
}

#[test]
fn instantiation_copies_replacements_without_rewriting_their_parameters() {
    let argument = Ty::List(Box::new(Ty::Param(1)));
    let args = [argument.clone(), Ty::Int];
    boundary(
        8,
        328,
        |budget| Ty::Param(0).instantiate_in(&args, budget),
        |ty| {
            assert_eq!(ty, argument);
            assert_eq!(ty, Ty::Param(0).instantiate(&args));
        },
    );
    boundary(
        2,
        64,
        |budget| Ty::Param(1).instantiate_in(&[], budget),
        |ty| assert_eq!(ty, Ty::Error),
    );
}

#[test]
fn display_charges_text_growth_and_retains_unit_return_elision() {
    boundary(
        5,
        100,
        |budget| display_in(&Ty::Int, &Names, budget),
        |text| assert_eq!(text, "Int"),
    );
    let list = Ty::List(Box::new(Ty::Int));
    boundary(
        19,
        234,
        |budget| display_in(&list, &Names, budget),
        |text| assert_eq!(text, "List<Int>"),
    );
    let function = Ty::Fn(Vec::new(), Box::new(Ty::unit()));
    boundary(
        8,
        164,
        |budget| display_in(&function, &Names, budget),
        |text| assert_eq!(text, "fn()"),
    );
}

#[test]
fn controlled_and_ordinary_operations_preserve_every_type_shape() {
    let cases = [
        (Ty::Int, "Int"),
        (Ty::Float, "Float"),
        (Ty::Bool, "Bool"),
        (Ty::Str, "String"),
        (Ty::Never, "Never"),
        (Ty::Error, "{error}"),
        (Ty::unit(), "()"),
        (Ty::Tuple(vec![Ty::Int, Ty::Str]), "(Int, String)"),
        (Ty::List(Box::new(Ty::Bool)), "List<Bool>"),
        (
            Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int)),
            "Map<String, Int>",
        ),
        (Ty::Set(Box::new(Ty::Bool)), "Set<Bool>"),
        (Ty::Deque(Box::new(Ty::Int)), "Deque<Int>"),
        (Ty::Heap(Box::new(Ty::Int)), "Heap<Int>"),
        (Ty::Task(Box::new(Ty::Str)), "Task<String>"),
        (Ty::Chan(Box::new(Ty::Int)), "Channel<Int>"),
        (
            Ty::Fn(vec![Ty::Int, Ty::Bool], Box::new(Ty::Str)),
            "fn(Int, Bool) -> String",
        ),
        (Ty::Fn(vec![Ty::Int], Box::new(Ty::unit())), "fn(Int)"),
        (Ty::Struct(StructId(0), vec![Ty::Int]), "Record<Int>"),
        (Ty::Enum(EnumId(0), Vec::new()), "Choice"),
        (Ty::Param(0), "T"),
        (Ty::Param(2), "Elem"),
        (Ty::Param(7), "T7"),
        (Ty::Param(u32::MAX), "T4294967295"),
        (Ty::Var(3), "_"),
    ];
    for (ty, expected) in cases {
        let budget = CompilerControl::new(CompilerProfile::default());
        let copied = ty.copy_in(&budget).unwrap();
        assert_eq!(copied, ty.clone());
        assert!(walk::equal(&ty, &copied, &Controlled(&budget)).unwrap());
        assert_eq!(display_in(&ty, &Names, &budget).unwrap(), expected);
        assert_eq!(display(&ty, &Names), expected);
    }
    for (left, right) in [
        (
            Ty::Struct(StructId(0), Vec::new()),
            Ty::Struct(StructId(1), Vec::new()),
        ),
        (
            Ty::Enum(EnumId(0), Vec::new()),
            Ty::Enum(EnumId(1), Vec::new()),
        ),
        (Ty::Tuple(Vec::new()), Ty::Tuple(vec![Ty::Int])),
        (Ty::Param(0), Ty::Param(1)),
        (Ty::Var(0), Ty::Var(1)),
        (Ty::List(Box::new(Ty::Int)), Ty::Set(Box::new(Ty::Int))),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        assert!(!walk::equal(&left, &right, &Controlled(&budget)).unwrap());
        assert_ne!(left, right);
    }
}

#[test]
fn cancelled_control_refuses_even_leaf_operations() {
    let budget = CompilerControl::new(CompilerProfile::default());
    assert!(budget.cancel_handle().cancel());
    assert_eq!(Ty::Int.copy_in(&budget), Err(CompilerError::Cancelled));
    assert_eq!(
        walk::equal(&Ty::Int, &Ty::Int, &Controlled(&budget)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        Ty::Param(0).instantiate_in(&[Ty::Int], &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        display_in(&Ty::Int, &Names, &budget),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(budget.usage(), CompilerUsage::default());
}
