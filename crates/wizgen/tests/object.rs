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
fn an_uninhabited_payload_preserves_the_enum_tag() {
    use wizexec::compiled::abi::Header;
    use wizexec::compiled::layouts::{Payload, Repr};
    use wizgen::lower::{layouts::Layouts, metadata::Metadata};
    use wizir::code::{Shape, Types};
    use wizir::ids::EnumId;
    use wizir::run_world::{RunEnum, RunWorld};

    let mut types = Types::default();
    let param = types.intern(Shape::Param(0));
    let never = types.never();
    let unit = types.intern(Shape::Unit);
    let int = types.intern(Shape::Int);
    let world = RunWorld {
        option: EnumId(0),
        enums: vec![RunEnum {
            name: "Option".to_owned(),
            generics: 1,
            variants: vec!["Some".to_owned(), "None".to_owned()],
            payloads: vec![vec![param], vec![]],
            labels: vec![],
        }],
        ..RunWorld::default()
    };
    let mut layouts = Layouts::new(types);
    let absent = layouts.option(&world, never).unwrap();
    let unit = layouts.option(&world, unit).unwrap();
    let int = layouts.option(&world, int).unwrap();
    assert!(layouts.define(&world, never).is_err());

    let data = Metadata::new(&layouts, &world, |_| unreachable!()).unwrap();
    let table = data.table();
    let tags = |id: wizexec::compiled::abi::LayoutId| {
        let row = table.layouts[id.0 as usize];
        assert_eq!(row.variants, 2);
        let first = row.first as usize;
        [table.payloads[first], table.payloads[first + 1]]
    };
    let header = size_of::<Header>() as u32;
    let [impossible, empty] = tags(absent);
    assert_eq!(impossible.bytes, Payload::UNINHABITED_BYTES);
    assert_eq!((impossible.pointers, impossible.slot_count), (0, 0));
    assert_eq!(empty.bytes, header);
    assert_eq!(empty.slot_count, 0);
    assert_eq!(layouts.layout(absent).object_size, header);

    for (id, size, repr) in [(unit, header, Repr::Unit), (int, header + 8, Repr::I64)] {
        let [present, empty] = tags(id);
        assert_eq!((present.bytes, present.slot_count), (size, 1));
        let slot = table.slots[present.slot_start as usize];
        assert_eq!((slot.repr, slot.offset), (repr, header));
        assert_eq!((empty.bytes, empty.slot_count), (header, 0));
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
    let source = std::fs::read_to_string(&path).expect("corpus source");
    let modules = vec![project::analyze_source("main", "main.wzi", source).expect("parses")];
    let modules = project::with_prelude(modules).expect("prelude");
    let checked = project::check_modules(&modules, 0).expect("checks");
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
    vm::compile_mono(&checked, &units).expect("mono image")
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
