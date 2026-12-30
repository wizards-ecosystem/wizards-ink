use std::path::Path;

use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizc::vm;
use wizexec::authority::{Launch, record::LaunchRecord};

fn launch(program: &wizir::code::Program) -> LaunchRecord {
    LaunchRecord {
        launch: Launch::unflagged_for(program),
        profile: wizexec::execution::ExecutionProfile::default(),
    }
}

#[test]
fn a_scheduled_program_must_fit_the_verifier_budget() {
    let mut program = mono("concurrency/a_task_list_uses_ordinary_list_storage");
    let target = wizgen::Target::LinuxMusl;
    wizgen::object(&program, &launch(&program), target)
        .expect("spawn and join compile to native code");
    program.bodies[0].registers = wizir::image::MAX_BODY_REGISTERS + 1;
    assert!(matches!(
        wizir::image::encode(&program),
        Err(wizir::image::ImageError::Unrepresentable(_))
    ));
    assert!(wizgen::object(&program, &launch(&program), target).is_err());
}

fn mono(name: &str) -> wizir::code::Program {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/programs")
        .join(format!("{name}.wzi"));
    mono_of(std::fs::read_to_string(&path).expect("corpus source"))
}

fn mono_of(source: String) -> wizir::code::Program {
    let modules = vec![project::analyze_source("main", "main.wzi", source).expect("parses")];
    let modules = project::with_prelude(modules).expect("prelude");
    let checked = project::check_modules(&modules, 0).expect("checks");
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
    vm::compile_mono(&checked, &units).expect("mono image")
}

#[test]
fn a_type_with_ever_larger_parts_is_refused_by_name_when_it_is_converted() {
    let source = "
struct Chain<U> {
    next: fn(Chain<List<U>>) -> Int
}

fn follow<U>(chain: Chain<U>, n: Int) -> Int {
    if n == 0 { return 0 }
    let next: Chain<List<U>> = Chain(next: fn(_c) { n })
    (chain.next)(next) + follow(next, n - 1)
}

fn main() uses io {
    let chain: Chain<Int> = Chain(next: fn(_c) { 1 })
    print(\"{follow(chain, 3)}\")
}
";
    let program = mono_of(source.to_owned());
    let refused = wizgen::object(&program, &launch(&program), wizgen::Target::LinuxMusl)
        .expect_err("no finite set of conversions holds this type");
    assert!(
        refused.contains("Chain has parts of ever larger types"),
        "{refused}"
    );
}

#[test]
fn a_program_builds_to_identical_object_bytes_twice() {
    use wizexec::execution::{ExecutionOptions, TaskKey};

    let emit = || {
        let program = mono("core/scalar_loops_and_calls_build_ahead_of_time");
        wizgen::object(&program, &launch(&program), wizgen::Target::LinuxMusl)
            .expect("the program compiles")
    };
    assert!(emit() == emit(), "rebuilding changes the object bytes");

    let program = mono("core/scalar_loops_and_calls_build_ahead_of_time");
    let compiled = wizgen::lower::load(&program, &launch(&program).launch, true)
        .expect("typed scalar lowering");
    let run = |max_call_depth, max_memory| {
        let profile = ExecutionOptions {
            max_call_depth,
            max_memory,
        }
        .validate()
        .unwrap();
        compiled
            .run(
                profile,
                &mut wizexec::runtime::SimulationDriver::with_profile(0, profile),
            )
            .unwrap()
    };
    run(32, ExecutionOptions::DEFAULT_MAX_MEMORY).expect("native loops and recursive calls");
    let failure = run(2, ExecutionOptions::DEFAULT_MAX_MEMORY)
        .expect_err("recursive call exceeds the profile");
    assert_eq!(
        failure.cause,
        wizexec::compiled::failure::Cause::Depth {
            limit: 2,
            attempted: 3,
            task: wizexec::execution::TaskKey::ROOT,
        }
    );
    assert_eq!(failure.trace.len(), 3);

    let failure = run(32, 0).expect_err("the root frame needs guest memory");
    assert_eq!(failure.source_site(), None);
    let wizexec::compiled::failure::Cause::FrameMemory(limit) = failure.cause else {
        panic!("expected a memory refusal");
    };
    assert_eq!(limit.task, TaskKey::ROOT);
    assert_eq!(limit.limit, 0);
    assert!(limit.attempted > 0);
    run(32, ExecutionOptions::DEFAULT_MAX_MEMORY).expect("a fresh run owns its budget");
}

#[test]
fn a_lent_transfer_acquires_no_owner_on_return_or_failure() {
    use wizir::code::{Mode, Op, Root};

    let source = r#"
struct Item {
    number: Int
}

fn number(value: read Item) -> Int {
    value.number
}

fn inspect(value: read Item, fails: Bool) -> Int {
    let copy = value
    let n = number(value)
    if fails {
        panic("borrowed owner")
    }
    n + copy.number
}

fn main() {
    assert inspect(Item(number: 6), FAILS) == 12
}
"#;
    for mode in [Mode::Borrow, Mode::Move] {
        for fails in [false, true] {
            let mut program = mono_of(source.replace("FAILS", &fails.to_string()));
            let body = program
                .bodies
                .iter_mut()
                .find(|body| body.name == "inspect")
                .unwrap();
            let operand = body
                .code
                .iter_mut()
                .find_map(|op| match op {
                    Op::Load(_, source)
                        if source.place.root == Root::Local(0)
                            && source.has_empty_path()
                            && source.mode == Mode::Borrow =>
                    {
                        Some(source)
                    }
                    _ => None,
                })
                .expect("the call borrows its read parameter");
            operand.mode = mode;
            let compiled =
                wizgen::load(&program, &launch(&program)).expect("verified lent transfer");
            let outcome = compiled.run(&mut wizexec::runtime::SimulationDriver::new(0));
            assert_eq!(outcome.code, u8::from(fails));
            assert_eq!(outcome.failure.is_some(), fails);
            if fails {
                assert!(outcome.failure.unwrap().contains("borrowed owner"));
            }
        }
    }
}

#[test]
fn a_refused_copy_preserves_owners_and_closes_nested_resources_newest_first() {
    use std::cell::RefCell;
    use wizexec::compiled::Refused;
    use wizexec::compiled::abi::{Context, Header, SiteId, Status, Text, TrapKind, UNWINDING};
    use wizexec::compiled::failure::Cause;
    use wizexec::compiled::object::Objects;
    use wizexec::compiled::start::{
        enter, wizzy_alloc, wizzy_cleanup, wizzy_free, wizzy_separate, wizzy_suppress, wizzy_trap,
    };
    use wizexec::execution::ExecutionProfile;
    use wizgen::lower::{layouts::Layouts, metadata::Metadata};
    use wizir::code::{Shape, Types};
    use wizir::ids::{Close, FnId, StructId};
    use wizir::run_world::{RunStruct, RunWorld};

    unsafe extern "C" fn close(ctx: *mut Context, value: *mut Header) -> Status {
        // SAFETY: This closer consumes a unique Ticket whose only field follows its header.
        unsafe {
            let site = (*value.add(1).cast::<i64>()) as u32;
            (*value).count.set(0);
            wizzy_free(ctx, value);
            wizzy_trap(ctx, TrapKind::Unreachable as u32, SiteId(site))
        }
    }

    let mut types = Types::default();
    let int = types.intern(Shape::Int);
    let text = types.intern(Shape::Str);
    let record = types.intern(Shape::Tuple(vec![text]));
    let mut world = RunWorld::default();
    world.structs.push(RunStruct {
        name: "Ticket".to_owned(),
        generics: 0,
        fields: vec!["number".to_owned()],
        field_types: vec![int],
        close: Some(Close::Fn(FnId(0))),
    });
    let ticket = types.intern(Shape::Struct(StructId(0), vec![]));
    let pair = types.intern(Shape::Tuple(vec![ticket, ticket]));
    let mut layouts = Layouts::new(types);
    let mut define = |ty| layouts.define(&world, ty).unwrap();
    let (text, record, ticket, pair) = (define(text), define(record), define(ticket), define(pair));
    let data = Metadata::new(&layouts, &world, |_| Ok(close)).unwrap();
    let bytes = |id| u64::from(layouts.layout(id).object_size);
    let limit = bytes(pair) + 2 * bytes(ticket) + bytes(text) + 2 * bytes(record);
    let memory = RefCell::new(Objects::new(data.table(), limit));
    let failure = enter(
        &memory,
        ExecutionProfile::default(),
        0,
        &mut wizexec::runtime::SimulationDriver::new(0),
        |ctx| {
            // SAFETY: Each allocation is within the budget up to the deliberately refused
            // copy. Every initialized child transfers one count to the containing object.
            unsafe {
                let tickets = wizzy_alloc(ctx, pair, bytes(pair));
                assert!(!tickets.is_null());
                for (i, field) in layouts.layout(pair).fields.iter().enumerate() {
                    let child = wizzy_alloc(ctx, ticket, bytes(ticket));
                    assert!(!child.is_null());
                    child.add(1).cast::<i64>().write(i as i64);
                    tickets
                        .byte_add(field.offset as usize)
                        .cast::<*mut Header>()
                        .write(child);
                }
                let string = wizzy_alloc(ctx, text, bytes(text)).cast::<Text>();
                assert!(!string.is_null());
                (*string).len = 0;
                let value = wizzy_alloc(ctx, record, bytes(record));
                assert!(!value.is_null());
                value.add(1).cast::<*mut Text>().write(string);
                (*value).count.set(3);
                let copy = wizzy_separate(ctx, value);
                assert!(!copy.is_null() && copy != value);
                assert!(wizzy_separate(ctx, value).is_null());
                assert_eq!((*value).count.get(), 2);
                assert_eq!((*string).header.count.get(), 2);
                for owner in [copy, value, value] {
                    assert_eq!(wizzy_cleanup(ctx, owner), 0);
                }
                assert_eq!(wizzy_cleanup(ctx, tickets), UNWINDING);
                wizzy_suppress(ctx);
                UNWINDING
            }
        },
    )
    .unwrap_err();
    assert_eq!(
        failure.cause,
        Cause::Memory(Refused::Limit(Box::new(wizexec::execution::MemoryLimit {
            limit,
            attempted: limit + bytes(record),
            task: wizexec::execution::TaskKey::ROOT,
        })))
    );
    let secondary = &failure.suppressed[0];
    assert_eq!(secondary.trace, [SiteId(1)]);
    assert_eq!(secondary.suppressed[0].trace, [SiteId(0)]);
    let stats = memory.borrow().stats();
    assert_eq!(stats.live, 0);
    assert_eq!(stats.frees, stats.allocations);
}

#[test]
fn a_bridged_call_converts_its_values_and_closes_them_when_one_is_refused() {
    use std::cell::RefCell;
    use std::mem::MaybeUninit;
    use std::ptr::{NonNull, null, null_mut};
    use wizexec::compiled::abi::{Closure, Context, Header, Status, Text, TrapKind, UNWINDING};
    use wizexec::compiled::callbacks::{wizzy_bridge_arguments, wizzy_bridge_result};
    use wizexec::compiled::failure::Cause;
    use wizexec::compiled::object::Objects;
    use wizexec::compiled::start::{enter, wizzy_adapt, wizzy_alloc, wizzy_cleanup, wizzy_free};
    use wizexec::execution::{ExecutionOptions, ExecutionProfile};
    use wizgen::lower::{layouts::Layouts, metadata::Metadata};
    use wizir::code::{Shape, Types};
    use wizir::run_world::RunWorld;

    unsafe extern "C" fn close(ctx: *mut Context, value: *mut Header) -> Status {
        // SAFETY: No layout here names a closer.
        unsafe { wizzy_free(ctx, value) };
        0
    }
    unsafe extern "C" fn entry(
        _: *mut Context,
        _: *mut Closure,
        _: *mut u8,
        _: *const u8,
    ) -> Status {
        0
    }

    type Slot = [MaybeUninit<u64>; 3];
    let empty: Slot = [MaybeUninit::uninit(); 3];
    let mut types = Types::default();
    let (int, text) = (types.intern(Shape::Int), types.intern(Shape::Str));
    let erased = types.intern(Shape::Param(0));
    let own = types.intern(Shape::Callable(vec![text, int], text));
    let seen = types.intern(Shape::Callable(vec![erased, erased], erased));
    let world = RunWorld::default();
    let mut layouts = Layouts::new(types);
    let [int, text, erased, own, seen] =
        [int, text, erased, own, seen].map(|ty| layouts.define(&world, ty).unwrap());
    layouts.prepare_conversion(&world, own, seen).unwrap();
    layouts.prepare_conversion(&world, text, erased).unwrap();
    layouts.prepare_conversion(&world, int, erased).unwrap();
    let mut data = Metadata::new(&layouts, &world, |_| Ok(close)).unwrap();
    data.link_callbacks(|_| entry);
    let limit = ExecutionOptions::DEFAULT_MAX_MEMORY;
    let memory = RefCell::new(Objects::new(data.table(), limit));
    let failure = enter(
        &memory,
        ExecutionProfile::default(),
        0,
        &mut wizexec::runtime::SimulationDriver::new(0),
        |ctx| {
            // SAFETY: Every slot is initialized at the layout it is converted from, and each owner is
            // cleaned up once.
            unsafe {
                let string = wizzy_alloc(ctx, text, size_of::<Text>() as u64).cast::<Text>();
                (*string).len = 0;
                let closure = wizzy_alloc(ctx, own, size_of::<Closure>() as u64).cast::<Closure>();
                (*closure).code = null();
                let mut bridge = null_mut::<Header>();
                let held = (&raw const closure).cast();
                assert_eq!(
                    wizzy_adapt(ctx, own, held, seen, (&raw mut bridge).cast()),
                    0
                );
                let boxed = |ctx: *mut Context, layout, value: *const u8| {
                    let mut slot = empty;
                    assert_eq!(
                        wizzy_adapt(ctx, layout, value, erased, slot.as_mut_ptr().cast()),
                        0
                    );
                    slot
                };
                let name = (&raw const string).cast::<u8>();
                let number = 7_i64;
                let call = NonNull::new(bridge).unwrap().cast();
                let mut inputs = [
                    boxed(ctx, text, name),
                    boxed(ctx, int, (&raw const number).cast()),
                ];
                let mut target = MaybeUninit::uninit();
                let status = wizzy_bridge_arguments(
                    ctx,
                    call,
                    seen,
                    inputs.as_mut_ptr(),
                    target.as_mut_ptr(),
                );
                assert_eq!(status, 0);
                assert_eq!(inputs[0].as_ptr().cast::<*mut Text>().read(), string);
                assert_eq!(inputs[1].as_ptr().cast::<i64>().read(), number);
                let mut result = inputs[0];
                assert_eq!(wizzy_bridge_result(ctx, call, seen, &raw mut result), 0);
                assert_eq!(
                    wizzy_cleanup(ctx, result.as_ptr().cast::<*mut Header>().read()),
                    0
                );

                let mut inputs = [boxed(ctx, text, name), boxed(ctx, text, name)];
                let status = wizzy_bridge_arguments(
                    ctx,
                    call,
                    seen,
                    inputs.as_mut_ptr(),
                    target.as_mut_ptr(),
                );
                assert_eq!(status, UNWINDING);
                assert_eq!((*string).header.count.get(), 1);
                for owner in [bridge, closure.cast(), string.cast()] {
                    assert_eq!(wizzy_cleanup(ctx, owner), 0);
                }
                UNWINDING
            }
        },
    )
    .unwrap_err();
    assert_eq!(failure.cause, Cause::Trap(TrapKind::Unreachable));
    let stats = memory.borrow().stats();
    assert_eq!(stats.live, 0);
    assert_eq!(stats.frees, stats.allocations);
}
