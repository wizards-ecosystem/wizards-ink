use super::*;

use crate::ast;
use crate::check::traits;
use crate::check::traits::Trait;
use crate::check::types::materialize::Ordinary;
use crate::check::world::EnumInfo;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

const USER: ModuleId = ModuleId(STD_MODULES as u32);

const EMPTY: BoundScope<'static> = BoundScope {
    traits: &[],
    interfaces: &[],
};

/// Counts polls, and stops at one of them when armed.
struct PollStop {
    control: CompilerControl,
    target: Option<(usize, InjectedStop)>,
    polls: std::cell::Cell<usize>,
}

impl PollStop {
    fn new(target: Option<(usize, InjectedStop)>) -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target,
            polls: std::cell::Cell::new(0),
        }
    }
}

impl Budget for PollStop {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        if let Some((at, halt)) = self.target
            && at == poll
        {
            match halt {
                InjectedStop::Error => return Err(CompilerError::Invalidated),
                InjectedStop::Cancel => {
                    self.control.cancel_handle().cancel();
                }
                InjectedStop::Panic => panic!("injected stop in entailment"),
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

fn interface(world: &mut World, name: &str, generics: u32) -> InterfaceId {
    let id = InterfaceId(world.interfaces.len() as u32);
    world.interfaces.push(InterfaceInfo {
        module: USER,
        name: name.to_string(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics,
        generic_names: (0..generics).map(|index| format!("P{index}")).collect(),
        bounds: (0..generics).map(|_| traits::close([])).collect(),
        requirements: Vec::new(),
        public: true,
        span: Span::new(0, 0),
    });
    id
}

fn conform(
    world: &mut World,
    head: Head,
    generics: u32,
    interface: InterfaceId,
    args: Vec<Ty>,
    witnesses: Vec<BoundWitness>,
    bounds: Vec<TraitSet>,
) -> ConformanceId {
    let id = ConformanceId(world.conformances.len() as u32);
    world.conformances.push(ConformanceInfo {
        module: USER,
        item: id.0,
        span: Span::new(id.0, id.0),
        generics,
        generic_names: (0..generics).map(|index| format!("T{index}")).collect(),
        bounds,
        witnesses,
        head: Some(head),
        interface: Some(interface),
        args,
        implementations: Vec::new(),
        derived: false,
    });
    id
}

fn no_bounds(count: u32) -> Vec<TraitSet> {
    (0..count).map(|_| traits::close([])).collect()
}

fn ask(
    world: &World,
    ty: &Ty,
    interface: InterfaceId,
    args: &[Ty],
    scope: BoundScope<'_>,
) -> Entailment {
    let control = CompilerControl::new(CompilerProfile::default());
    world
        .entails_in(&control, ty, interface, args, scope)
        .unwrap()
}

fn program_enum(world: &mut World, name: &str) -> EnumId {
    let id = EnumId(world.enums.len() as u32);
    world.enums.push(EnumInfo {
        module: USER,
        name: name.to_string(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics: 0,
        generic_names: Vec::new(),
        bounds: Vec::new(),
        variants: Vec::new(),
        labels: Vec::new(),
        public: true,
        opaque: false,
        span: Span::new(0, 0),
    });
    id
}

fn param(label: &str, inout: bool, ty: Ty, nonescaping: bool) -> ParamSig {
    ParamSig {
        label: Some(label.to_string()),
        pattern: ast::PatId(0),
        inout,
        read: false,
        ty,
        default: None,
        span: Span::new(0, 0),
        nonescaping,
    }
}

fn requirement(params: Vec<ParamSig>, return_type: Ty) -> RequirementInfo {
    RequirementInfo {
        name: "next".to_string(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        params,
        return_type,
        declared_effects: EffectSet::new(),
        uses_span: None,
        effect_params: Vec::new(),
        span: Span::new(0, 0),
    }
}

fn implementation(generics: u32, params: Vec<ParamSig>, return_type: Ty) -> FnInfo {
    FnInfo {
        module: USER,
        site: ast::ItemId::Item(0),
        name: "next".to_string(),
        name_span: Span::new(0, 0),
        docs: String::new(),
        generics,
        generic_names: (0..generics).map(|index| format!("T{index}")).collect(),
        bounds: no_bounds(generics),
        witnesses: Vec::new(),
        conformance: None,
        params,
        return_type,
        declared_effects: EffectSet::new(),
        uses_span: None,
        signature_end: 0,
        effect_params: Vec::new(),
        body: ast::ExprId(0),
        public: false,
        span: Span::new(0, 0),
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

#[test]
fn a_head_is_the_type_constructor() {
    let world = World::new();
    assert_eq!(Head::of(&Ty::List(Box::new(Ty::Int))), Some(Head::List));
    let map = Ty::Map(Box::new(Ty::Str), Box::new(Ty::Bool));
    assert_eq!(Head::of(&map), Some(Head::Map));
    let option = Ty::Enum(world.option, vec![Ty::Float]);
    assert_eq!(Head::of(&option), Some(Head::Enum(world.option)));
    assert_eq!(
        Head::Enum(world.option).owner(&world),
        Some(world.enum_info(world.option).module)
    );
    assert_eq!(Head::Int.owner(&world), None);
    assert!(Head::of(&Ty::Tuple(vec![Ty::Int])).is_none());
    assert!(
        Head::of(&Ty::Fn(
            Vec::new(),
            Box::new(Ty::Int),
            crate::check::types::Row::free()
        ))
        .is_none()
    );
    assert!(Head::of(&Ty::Param(0)).is_none());
    let applied = Head::Map.applied_to_params(&Ordinary, 2).unwrap();
    assert_eq!(
        applied,
        Ty::Map(Box::new(Ty::Param(0)), Box::new(Ty::Param(1)))
    );
}

#[test]
fn only_modules_the_program_declares_count_as_its_own() {
    let mut world = World::new();
    assert!(!world.declared_by_program(ModuleId(0)));
    assert!(!world.declared_by_program(ModuleId(STD_MODULES as u32 - 1)));
    assert!(world.declared_by_program(USER));
    world.prelude_module = Some(USER);
    assert!(!world.declared_by_program(USER));
}

#[test]
fn a_program_type_written_directly_as_an_argument_owns_the_conformance() {
    let mut world = World::new();
    let app = program_enum(&mut world, "AppError");
    let control = CompilerControl::new(CompilerProfile::default());
    let meter = Controlled(&control);
    let owns = |args: &[Ty]| world.owns_an_argument(&meter, USER, args).unwrap();
    assert!(owns(&[Ty::Enum(app, Vec::new())]));
    assert!(owns(&[Ty::Int, Ty::Enum(app, Vec::new())]));
    assert!(!owns(&[Ty::Enum(world.option, vec![Ty::Int])]));
    assert!(!owns(&[Ty::List(Box::new(Ty::Enum(app, Vec::new())))]));
    assert!(!owns(&[Ty::Param(0)]));
    assert!(!owns(&[]));
}

#[test]
fn a_second_applicable_conformance_competes_with_the_chosen_one() {
    let mut world = World::new();
    let into = interface(&mut world, "Into", 1);
    let generic = conform(
        &mut world,
        Head::List,
        1,
        into,
        vec![Ty::Param(0)],
        Vec::new(),
        no_bounds(1),
    );
    let ints = conform(
        &mut world,
        Head::List,
        1,
        into,
        vec![Ty::Int],
        Vec::new(),
        no_bounds(1),
    );
    let control = CompilerControl::new(CompilerProfile::default());
    let list = |inner: Ty| Ty::List(Box::new(inner));
    let compete = |chosen, ty: &Ty, args: &[Ty]| {
        world
            .competing_conformance_in(&control, chosen, ty, into, args, EMPTY)
            .unwrap()
    };
    assert_eq!(compete(generic, &list(Ty::Int), &[Ty::Int]), Some(ints));
    assert_eq!(compete(ints, &list(Ty::Int), &[Ty::Int]), Some(generic));
    assert_eq!(compete(generic, &list(Ty::Str), &[Ty::Str]), None);
    assert_eq!(compete(generic, &Ty::Int, &[Ty::Int]), None);
    assert_eq!(
        World::head_arguments_in(&control, &list(Ty::Str)).unwrap(),
        [Ty::Str]
    );
}

#[test]
fn a_conformance_answers_for_its_head_and_interface_arguments() {
    let mut world = World::new();
    let describe = interface(&mut world, "Describe", 0);
    let into = interface(&mut world, "Into", 1);
    let int = conform(
        &mut world,
        Head::Int,
        0,
        describe,
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let to_string = conform(
        &mut world,
        Head::Int,
        0,
        into,
        vec![Ty::Str],
        Vec::new(),
        Vec::new(),
    );
    let to_bool = conform(
        &mut world,
        Head::Int,
        0,
        into,
        vec![Ty::Bool],
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(
        ask(&world, &Ty::Int, describe, &[], EMPTY),
        Entailment::Holds(vec![Evidence::Conformance(int)])
    );
    assert_eq!(
        ask(&world, &Ty::Int, into, &[Ty::Str], EMPTY),
        Entailment::Holds(vec![Evidence::Conformance(to_string)])
    );
    assert_eq!(
        ask(&world, &Ty::Int, into, &[Ty::Bool], EMPTY),
        Entailment::Holds(vec![Evidence::Conformance(to_bool)])
    );
    assert_eq!(
        ask(&world, &Ty::Int, into, &[Ty::Float], EMPTY),
        Entailment::Missing
    );
    assert_eq!(
        ask(&world, &Ty::Str, describe, &[], EMPTY),
        Entailment::Missing
    );
    assert_eq!(
        ask(&world, &Ty::Tuple(vec![Ty::Int]), describe, &[], EMPTY),
        Entailment::Missing
    );
}

#[test]
fn a_type_parameter_conforms_only_through_its_own_bound() {
    let mut world = World::new();
    let describe = interface(&mut world, "Describe", 0);
    let into = interface(&mut world, "Into", 1);
    let bounds = [
        BoundWitness {
            param: 1,
            interface: into,
            args: vec![Ty::Str],
        },
        BoundWitness {
            param: 0,
            interface: describe,
            args: Vec::new(),
        },
    ];
    let scope = BoundScope {
        traits: &[],
        interfaces: &bounds,
    };
    assert_eq!(
        ask(&world, &Ty::Param(0), describe, &[], scope),
        Entailment::Holds(vec![Evidence::Bound(1)])
    );
    assert_eq!(
        ask(&world, &Ty::Param(1), into, &[Ty::Str], scope),
        Entailment::Holds(vec![Evidence::Bound(0)])
    );
    assert_eq!(
        ask(&world, &Ty::Param(1), into, &[Ty::Int], scope),
        Entailment::Missing
    );
    assert_eq!(
        ask(&world, &Ty::Param(1), describe, &[], scope),
        Entailment::Missing
    );
    assert_eq!(
        ask(&world, &Ty::Var(3), describe, &[], scope),
        Entailment::Unknown
    );
    assert_eq!(
        ask(&world, &Ty::Error, describe, &[], scope),
        Entailment::Unknown
    );
}

#[test]
fn a_conditional_conformance_carries_the_evidence_its_bounds_need() {
    let mut world = World::new();
    let describe = interface(&mut world, "Describe", 0);
    let int = conform(
        &mut world,
        Head::Int,
        0,
        describe,
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let list = conform(
        &mut world,
        Head::List,
        1,
        describe,
        Vec::new(),
        vec![BoundWitness {
            param: 0,
            interface: describe,
            args: Vec::new(),
        }],
        no_bounds(1),
    );
    let nested = Ty::List(Box::new(Ty::List(Box::new(Ty::Int))));
    assert_eq!(
        ask(&world, &nested, describe, &[], EMPTY),
        Entailment::Holds(vec![
            Evidence::Conformance(list),
            Evidence::Conformance(list),
            Evidence::Conformance(int)
        ])
    );
    let strings = Ty::List(Box::new(Ty::Str));
    assert_eq!(
        ask(&world, &strings, describe, &[], EMPTY),
        Entailment::Missing
    );
    let generic = Ty::List(Box::new(Ty::Param(0)));
    let bounds = [BoundWitness {
        param: 0,
        interface: describe,
        args: Vec::new(),
    }];
    assert_eq!(
        ask(
            &world,
            &generic,
            describe,
            &[],
            BoundScope {
                traits: &[],
                interfaces: &bounds
            }
        ),
        Entailment::Holds(vec![Evidence::Conformance(list), Evidence::Bound(0)])
    );
    let unknown = Ty::List(Box::new(Ty::Var(0)));
    assert_eq!(
        ask(&world, &unknown, describe, &[], EMPTY),
        Entailment::Unknown
    );
}

#[test]
fn a_conformance_holds_only_where_its_derived_bounds_hold() {
    let mut world = World::new();
    let sorted = interface(&mut world, "Sorted", 0);
    let list = conform(
        &mut world,
        Head::List,
        1,
        sorted,
        Vec::new(),
        Vec::new(),
        vec![traits::close([Trait::Ord])],
    );
    assert_eq!(
        ask(&world, &Ty::List(Box::new(Ty::Int)), sorted, &[], EMPTY),
        Entailment::Holds(vec![Evidence::Conformance(list)])
    );
    let unordered = Ty::List(Box::new(Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int))));
    assert_eq!(
        ask(&world, &unordered, sorted, &[], EMPTY),
        Entailment::Missing
    );
    let bounded = [traits::close([Trait::Ord])];
    assert_eq!(
        ask(
            &world,
            &Ty::List(Box::new(Ty::Param(0))),
            sorted,
            &[],
            BoundScope {
                traits: &bounded,
                interfaces: &[]
            }
        ),
        Entailment::Holds(vec![Evidence::Conformance(list)])
    );
    assert_eq!(
        ask(
            &world,
            &Ty::List(Box::new(Ty::Param(0))),
            sorted,
            &[],
            EMPTY
        ),
        Entailment::Missing
    );
}

#[test]
fn interface_arguments_that_could_be_equal_make_one_pair() {
    let mut world = World::new();
    let into = interface(&mut world, "Into", 1);
    let describe = interface(&mut world, "Describe", 0);
    let to_param = conform(
        &mut world,
        Head::List,
        1,
        into,
        vec![Ty::Param(0)],
        Vec::new(),
        no_bounds(1),
    );
    let to_int = conform(
        &mut world,
        Head::List,
        1,
        into,
        vec![Ty::Int],
        Vec::new(),
        no_bounds(1),
    );
    let to_list = conform(
        &mut world,
        Head::List,
        1,
        into,
        vec![Ty::List(Box::new(Ty::Param(0)))],
        Vec::new(),
        no_bounds(1),
    );
    let other_head = conform(
        &mut world,
        Head::Set,
        1,
        into,
        vec![Ty::Int],
        Vec::new(),
        no_bounds(1),
    );
    let other_interface = conform(
        &mut world,
        Head::List,
        1,
        describe,
        Vec::new(),
        Vec::new(),
        no_bounds(1),
    );
    let int_to_str = conform(
        &mut world,
        Head::Int,
        0,
        into,
        vec![Ty::Str],
        Vec::new(),
        Vec::new(),
    );
    let int_to_bool = conform(
        &mut world,
        Head::Int,
        0,
        into,
        vec![Ty::Bool],
        Vec::new(),
        Vec::new(),
    );
    let int_to_str_again = conform(
        &mut world,
        Head::Int,
        0,
        into,
        vec![Ty::Str],
        Vec::new(),
        Vec::new(),
    );
    let found = |id| world.first_overlap(&Ordinary, id).unwrap();
    assert_eq!(found(to_param), None);
    assert_eq!(found(to_int), Some(to_param));
    // `T = List<T>` is the only way these meet, and no finite type is that.
    assert_eq!(found(to_list), None);
    assert_eq!(found(other_head), None);
    assert_eq!(found(other_interface), None);
    assert_eq!(found(int_to_str), None);
    assert_eq!(found(int_to_bool), None);
    assert_eq!(found(int_to_str_again), Some(int_to_str));
}

#[test]
fn an_implementation_matches_its_requirement_with_self_and_arguments_substituted() {
    let mut world = World::new();
    let iterator = interface(&mut world, "Iterator", 1);
    let id = conform(
        &mut world,
        Head::List,
        1,
        iterator,
        vec![Ty::Param(0)],
        Vec::new(),
        no_bounds(1),
    );
    let option = |ty| Ty::Enum(world.option, vec![ty]);
    let wanted = requirement(
        vec![param("items", true, Ty::Param(1), true)],
        option(Ty::Param(0)),
    );
    let list = || Ty::List(Box::new(Ty::Param(0)));
    let conformance = world.conformance_info(id);
    let check = |given: &FnInfo| {
        World::implementation_mismatch(&Ordinary, conformance, &wanted, given).unwrap()
    };
    let exact = implementation(
        1,
        vec![param("list", true, list(), true)],
        option(Ty::Param(0)),
    );
    assert_eq!(check(&exact), None);
    let by_value = implementation(
        1,
        vec![param("list", false, list(), true)],
        option(Ty::Param(0)),
    );
    assert_eq!(check(&by_value), Some(Mismatch::Inout(0)));
    let wrong_result = implementation(1, vec![param("list", true, list(), true)], option(Ty::Int));
    assert_eq!(
        check(&wrong_result),
        Some(Mismatch::Result(option(Ty::Param(0))))
    );
    let own_parameter = implementation(
        2,
        vec![param("list", true, list(), true)],
        option(Ty::Param(0)),
    );
    assert_eq!(check(&own_parameter), Some(Mismatch::TypeParameters));
    let extra = implementation(
        1,
        vec![
            param("list", true, list(), true),
            param("limit", false, Ty::Int, true),
        ],
        option(Ty::Param(0)),
    );
    assert_eq!(check(&extra), Some(Mismatch::Arity));
}

#[test]
fn an_implementation_keeps_its_requirement_names_and_lends_its_callbacks() {
    let mut world = World::new();
    let middleware = interface(&mut world, "Middleware", 0);
    let id = conform(
        &mut world,
        Head::Int,
        0,
        middleware,
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let next = || {
        Ty::Fn(
            vec![Ty::Str],
            Box::new(Ty::Str),
            crate::check::types::Row::free(),
        )
    };
    let wanted = requirement(
        vec![
            param("layer", false, Ty::Param(0), true),
            param("next", false, next(), true),
        ],
        Ty::Str,
    );
    let conformance = world.conformance_info(id);
    let check = |given: &FnInfo| {
        World::implementation_mismatch(&Ordinary, conformance, &wanted, given).unwrap()
    };
    let exact = implementation(
        0,
        vec![
            param("n", false, Ty::Int, true),
            param("next", false, next(), true),
        ],
        Ty::Str,
    );
    assert_eq!(check(&exact), None);
    let renamed = implementation(
        0,
        vec![
            param("n", false, Ty::Int, true),
            param("then", false, next(), true),
        ],
        Ty::Str,
    );
    assert_eq!(check(&renamed), Some(Mismatch::Name(1)));
    let kept = implementation(
        0,
        vec![
            param("n", false, Ty::Int, true),
            param("next", false, next(), false),
        ],
        Ty::Str,
    );
    assert_eq!(check(&kept), Some(Mismatch::Escapes(1)));
    let wrong_receiver = implementation(
        0,
        vec![
            param("n", false, Ty::Str, true),
            param("next", false, next(), true),
        ],
        Ty::Str,
    );
    assert_eq!(check(&wrong_receiver), Some(Mismatch::Type(0, Ty::Int)));
}

#[test]
fn nested_interface_argument_retirement_visits_every_owned_type_and_container() {
    let values = vec![Ty::Map(
        Box::new(Ty::Tuple(vec![Ty::Int, Ty::Bool])),
        Box::new(Ty::List(Box::new(Ty::Str))),
    )];
    // Vector, map and its boxes, tuple and its vector, two leaves, list and its box, leaf.
    let work = 1 + 3 + 2 + 1 + 1 + 2 + 1;
    let exact = control(work, 0);
    prepare_ty_vector_drop(&values, &Controlled(&exact)).unwrap();
    assert_eq!(exact.usage().work, work);
    let short = control(work - 1, 0);
    assert!(matches!(
        prepare_ty_vector_drop(&values, &Controlled(&short)),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        prepare_ty_vector_drop(&values, &Controlled(&cancelled)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage().work, 0);
}

#[test]
fn entailment_has_an_exact_budget_and_refuses_cleanly_below_it_or_cancelled() {
    let mut world = World::new();
    let describe = interface(&mut world, "Describe", 1);
    let arguments = vec![Ty::Map(
        Box::new(Ty::Int),
        Box::new(Ty::List(Box::new(Ty::Str))),
    )];
    conform(
        &mut world,
        Head::Int,
        0,
        describe,
        arguments.clone(),
        Vec::new(),
        Vec::new(),
    );
    conform(
        &mut world,
        Head::List,
        1,
        describe,
        arguments.clone(),
        vec![BoundWitness {
            param: 0,
            interface: describe,
            args: arguments.clone(),
        }],
        no_bounds(1),
    );
    let ty = Ty::List(Box::new(Ty::List(Box::new(Ty::Int))));
    let measured = CompilerControl::new(CompilerProfile::default());
    let answer = world
        .entails_in(&measured, &ty, describe, &arguments, EMPTY)
        .unwrap();
    assert!(matches!(answer, Entailment::Holds(_)));
    let usage = measured.usage();
    assert!(usage.work > 0);

    let exact = control(usage.work, usage.storage);
    assert_eq!(
        world
            .entails_in(&exact, &ty, describe, &arguments, EMPTY)
            .unwrap(),
        answer
    );
    assert_eq!(exact.usage(), usage);

    for short in [
        control(usage.work - 1, usage.storage),
        control(usage.work, usage.storage - 1),
    ] {
        assert!(matches!(
            world.entails_in(&short, &ty, describe, &arguments, EMPTY),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    let cancelled = CompilerControl::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        world.entails_in(&cancelled, &ty, describe, &arguments, EMPTY),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage().work, CompilerUsage::default().work);

    let counting = PollStop::new(None);
    world
        .entails_in(&counting, &ty, describe, &arguments, EMPTY)
        .unwrap();
    let polls = counting.polls.get();
    assert!(polls > 1);
    for stop_at in sampled_stops(polls) {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = PollStop::new(Some((stop_at, stop)));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                world.entails_in(&budget, &ty, describe, &arguments, EMPTY)
            }));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Invalidated);
                }
                (InjectedStop::Cancel, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Cancelled);
                }
                (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("an unexpected outcome at poll {stop_at}"),
            }
        }
    }
}
