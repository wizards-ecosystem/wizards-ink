use super::*;
use crate::check::traits::TraitSet;
use crate::check::types::{EnumId, ModuleId, StructId};
use crate::check::world::{Builtin, EnumInfo, StructInfo};
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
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

fn exact<T: std::fmt::Debug + PartialEq>(
    work: u64,
    storage: u64,
    expected: T,
    run: impl Fn(&dyn Budget) -> Result<T, CompilerError>,
) {
    let budget = limited(work, storage);
    assert_eq!(run(&budget).unwrap(), expected);
    assert_eq!(
        budget.usage(),
        CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        }
    );
    let short_work = limited(work - 1, storage);
    let error = run(&short_work).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(short_work.poll(), Err(error));
    if storage != 0 {
        let short_storage = limited(work, storage - 1);
        let error = run(&short_storage).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(short_storage.poll(), Err(error));
    }
}

fn world_with(kinds: &[Builtin]) -> World {
    let mut world = World::new();
    world.structs.clear();
    world.enums.clear();
    let mut available = std::mem::take(&mut world.builtins);
    for kind in kinds {
        let index = available
            .iter()
            .position(|signature| signature.kind == *kind)
            .unwrap();
        world.builtins.push(available.remove(index));
    }
    world
}

fn structure(fields: Vec<(String, Ty)>, resource: bool, close: Option<FnId>) -> StructInfo {
    StructInfo {
        module: ModuleId(0),
        name: "S".into(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 1,
        generic_names: vec!["T".into()],
        bounds: vec![TraitSet::new()],
        fields,
        is_pub: false,
        is_opaque: false,
        is_resource: resource,
        close,
        span: Span::new(0, 0),
    }
}

#[test]
fn scalar_and_moved_children_have_exact_cleanup_bills() {
    let world = world_with(&[]);
    for (ty, work, storage) in [
        (Ty::Int, 12, 448),
        (Ty::unit(), 14, 480),
        (Ty::List(Box::new(Ty::Int)), 21, 712),
        (Ty::Tuple(vec![Ty::Int, Ty::Bool]), 30, 960),
    ] {
        let before = ty.clone();
        exact(work, storage, Vec::<FnId>::new(), |budget| {
            world.cleanup_fns_in(budget, &ty)
        });
        assert_eq!(ty, before);
        assert!(world.cleanup_fns(&ty).is_empty());
    }
    let mut world = world_with(&[]);
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(7))));
    let resource = Ty::Struct(StructId(0), Vec::new());
    exact(17, 672, vec![FnId(7)], |budget| {
        world.cleanup_fns_in(budget, &resource)
    });
    world.structs[0].is_resource = false;
    world.structs[0].close = None;
    exact(29, 672, Vec::<FnId>::new(), |budget| {
        world.cleanup_fns_in(budget, &resource)
    });
}

#[test]
fn generic_nominal_cycles_keep_argument_discovery_and_sorted_unique_cleanup_ids() {
    let mut world = world_with(&[]);
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(7))));
    world
        .structs
        .push(structure(Vec::new(), true, Some(FnId(3))));
    world.structs.push(structure(
        vec![
            ("value".into(), Ty::Param(0)),
            (
                "again".into(),
                Ty::Struct(StructId(2), vec![Ty::Struct(StructId(1), Vec::new())]),
            ),
        ],
        false,
        None,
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
                "Value".into(),
                vec![Ty::Struct(StructId(2), vec![Ty::Param(0)])],
            ),
        ],
        is_pub: false,
        is_opaque: false,
        span: Span::new(0, 0),
    });
    let resource = || Ty::Struct(StructId(0), Vec::new());
    let second = || Ty::Struct(StructId(1), Vec::new());
    let inputs = [
        Ty::Tuple(vec![
            Ty::Struct(StructId(2), vec![resource()]),
            Ty::Struct(StructId(2), vec![second()]),
        ]),
        Ty::Enum(EnumId(0), vec![resource()]),
        Ty::Tuple(vec![
            Ty::Set(Box::new(resource())),
            Ty::Deque(Box::new(second())),
            Ty::Heap(Box::new(resource())),
            Ty::Map(Box::new(second()), Box::new(resource())),
        ]),
    ];
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    for ty in inputs {
        assert_eq!(
            world.cleanup_fns_in(&budget, &ty).unwrap(),
            [FnId(3), FnId(7)]
        );
        assert_eq!(world.cleanup_fns(&ty), [FnId(3), FnId(7)]);
    }
    for ty in [
        Ty::Fn(vec![resource()], Box::new(second())),
        Ty::Task(Box::new(resource())),
        Ty::Chan(Box::new(second())),
    ] {
        assert!(world.cleanup_fns_in(&budget, &ty).unwrap().is_empty());
        assert!(world.cleanup_fns(&ty).is_empty());
    }
}

#[test]
fn remembered_nominal_ids_retain_capacity_and_precharge_complete_scalar_keys() {
    for (work, storage, succeeds) in [(31, 96, true), (30, 96, false), (31, 95, false)] {
        let mut seen = HashSet::new();
        let mut capacity = 0;
        for id in 0..4 {
            assert!(ordinary(remember(&Ordinary, &mut seen, &mut capacity, id)));
        }
        assert_eq!(capacity, 4);
        let before = seen.clone();
        let budget = limited(work, storage);
        let result = remember(&Controlled(&budget), &mut seen, &mut capacity, 4);
        if succeeds {
            assert_eq!(result, Ok(true));
            assert_eq!(seen.len(), 5);
            assert_eq!(capacity, 8);
            assert_eq!(budget.usage().work, 31);
            assert_eq!(budget.usage().storage, 96);
        } else {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert_eq!(seen, before);
            if work == 30 {
                assert_eq!(capacity, 8);
                let fresh = limited(11, 64);
                assert_eq!(
                    remember(&Controlled(&fresh), &mut seen, &mut capacity, 4),
                    Ok(true)
                );
                assert_eq!(fresh.usage().work, 11);
                assert_eq!(fresh.usage().storage, 64);
            }
        }
    }
}

#[test]
fn carriable_paths_preserve_sorting_duplicates_and_exact_collection_bills() {
    let empty = world_with(&[]);
    exact(2, 64, Vec::<&str>::new(), |budget| {
        empty.carriable_effects_in(budget)
    });
    let one = world_with(&[Builtin::Print]);
    exact(4, 96, vec!["io"], |budget| one.carriable_effects_in(budget));
    let duplicate = world_with(&[Builtin::TimeNowMs, Builtin::TimeSleepMs]);
    exact(38, 96, vec!["time"], |budget| {
        duplicate.carriable_effects_in(budget)
    });
    let mixed = world_with(&[Builtin::TimeNowMs, Builtin::Print, Builtin::TimeSleepMs]);
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    assert_eq!(mixed.carriable_effects_in(&budget).unwrap(), ["io", "time"]);
    assert_eq!(mixed.carriable_effects(), ["io", "time"]);
}

#[test]
fn forbidden_paths_keep_exact_and_dotted_prefix_semantics_with_typed_refusal() {
    let empty = world_with(&[]);
    exact(1, 0, false, |budget| {
        empty.deterministically_forbidden_in(budget, "time")
    });
    let print = world_with(&[Builtin::Print]);
    exact(3, 0, false, |budget| {
        print.deterministically_forbidden_in(budget, "io")
    });
    let time = world_with(&[Builtin::TimeNowMs]);
    for (path, work, expected) in [
        ("time", 13, true),
        ("time.extra", 17, true),
        ("timer", 17, false),
        ("ti", 6, false),
    ] {
        exact(work, 0, expected, |budget| {
            time.deterministically_forbidden_in(budget, path)
        });
    }
    let budget = CompilerControl::new(CompilerLimits::V1.validate().unwrap());
    for (path, expected) in [
        ("", false),
        ("time.", true),
        ("time..extra", true),
        ("time.\u{e9}", true),
        ("time\u{e9}", false),
        ("ti\u{e9}me", false),
        ("ti\u{1f600}", false),
        ("TIME", false),
    ] {
        assert_eq!(
            time.deterministically_forbidden_in(&budget, path).unwrap(),
            expected
        );
        assert_eq!(time.deterministically_forbidden(path), expected);
    }
}

struct CancelAt {
    control: CompilerControl,
    work: u64,
}

impl Budget for CancelAt {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        if self.control.usage().work == self.work {
            self.control.cancel_handle().cancel();
        }
        Ok(())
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

#[test]
fn cancelled_world_queries_never_return_partial_success() {
    let world = world_with(&[Builtin::TimeNowMs]);
    let stopped = limited(12, 448);
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        world.cleanup_fns_in(&stopped, &Ty::Int),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        world.carriable_effects_in(&stopped),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(
        world.deterministically_forbidden_in(&stopped, "time"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
    let cleanup = CancelAt {
        control: limited(12, 448),
        work: 12,
    };
    assert_eq!(
        world.cleanup_fns_in(&cleanup, &Ty::Int),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cleanup.control.usage().work, 12);
    assert_eq!(cleanup.control.usage().storage, 448);
    let print = world_with(&[Builtin::Print]);
    let paths = CancelAt {
        control: limited(4, 96),
        work: 4,
    };
    assert_eq!(
        print.carriable_effects_in(&paths),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(paths.control.usage().work, 4);
    assert_eq!(paths.control.usage().storage, 96);
    let forbidden = CancelAt {
        control: limited(13, 0),
        work: 13,
    };
    assert_eq!(
        world.deterministically_forbidden_in(&forbidden, "time"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(forbidden.control.usage().work, 13);
    assert_eq!(
        world.deterministically_forbidden_in(&limited(13, 0), "time"),
        Ok(true)
    );
}
