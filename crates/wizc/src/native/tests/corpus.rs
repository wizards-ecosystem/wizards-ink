use super::*;

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
#[allow(
    clippy::print_stdout,
    reason = "the compile timings are this test's report under --nocapture"
)]
fn memory_workloads_compile_natively_with_hot_paths() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/memory");
    let repetitions = if cfg!(debug_assertions) { 1 } else { 5 };
    for case in [
        "alloc_churn",
        "cow_unique",
        "cow_shared",
        "green_fanout",
        "deep_drop",
        "frame_reuse",
        "list_map_churn",
    ] {
        let path = root.join(format!("{case}.wzi"));
        let source = std::fs::read_to_string(&path).expect("workload source");
        let module = crate::project::analyze_source("main", &path.to_string_lossy(), source)
            .expect("workload analyzes");
        let session = crate::api::Session::from_modules(vec![module], 0).expect("workload session");
        assert!(
            session.diagnostics().expect("diagnostics").is_empty(),
            "{case} checks"
        );
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&session.checked, &units).expect("workload compiles");
        let mut samples = Vec::new();
        let mut native = None;
        for _ in 0..repetitions {
            let started = std::time::Instant::now();
            let compiled = NativeProgram::compile(&program).expect("workload lowers natively");
            samples.push(started.elapsed());
            native = Some(compiled);
        }
        samples.sort();
        let main = session.checked.main_fn().expect("workload main");
        let main_body = program.fn_body(main).expect("workload main body");
        native
            .expect("at least one compile")
            .require_native_hot_paths(&program, main_body)
            .unwrap_or_else(|error| panic!("{case}: {error}"));
        println!(
            "{case}: NativeProgram::compile median {:?} over {repetitions} runs",
            samples[samples.len() / 2]
        );
    }
}

/// The module function index of every helper call on a cycle of `function`.
fn helper_calls_in_loops(function: &cranelift::codegen::ir::Function) -> Vec<u32> {
    use cranelift::codegen::flowgraph::ControlFlowGraph;
    use cranelift::codegen::ir::{ExternalName, InstructionData};

    let cfg = ControlFlowGraph::with_function(function);
    let dfg = &function.dfg;
    let on_cycle = |block: Block| {
        let mut seen = HashSet::new();
        let mut work: Vec<_> = cfg.succ_iter(block).collect();
        while let Some(next) = work.pop() {
            if next == block {
                return true;
            }
            if seen.insert(next) {
                work.extend(cfg.succ_iter(next));
            }
        }
        false
    };
    function
        .layout
        .blocks()
        .filter(|block| on_cycle(*block))
        .flat_map(|block| function.layout.block_insts(block))
        .filter_map(|inst| match dfg.insts[inst] {
            InstructionData::Call { func_ref, .. } => match dfg.ext_funcs[func_ref].name {
                ExternalName::User(name) => Some(function.params.user_named_funcs()[name].index),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn memory_workload_loops_call_only_the_helpers_their_operations_need() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benchmarks/memory");
    let mut helper_module = JITModule::new(JITBuilder::with_isa(
        native_isa().expect("native isa"),
        default_libcall_names(),
    ));
    let helpers = declare_helpers(&mut helper_module).expect("declare helpers");
    for case in ["frame_reuse", "cow_unique"] {
        let path = root.join(format!("{case}.wzi"));
        let source = std::fs::read_to_string(&path).expect("workload source");
        let module = crate::project::analyze_source("main", &path.to_string_lossy(), source)
            .expect("workload analyzes");
        let session = crate::api::Session::from_modules(vec![module], 0).expect("workload session");
        let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&session.checked, &units).expect("workload compiles");
        let main = program
            .fn_body(session.checked.main_fn().expect("workload main"))
            .expect("workload main body");
        let mut calls = None;
        NativeProgram::compile_observed(&program, &mut |body, function| {
            if body == main {
                calls = Some(helper_calls_in_loops(function));
            }
        })
        .expect("workload lowers natively");
        let calls = calls.expect("main compiles natively");
        assert!(
            !calls.contains(&helpers.release.as_u32()),
            "{case}: {calls:?}"
        );
        if case == "frame_reuse" {
            assert_eq!(calls, [helpers.construct_project.as_u32()], "{case}");
        } else {
            for helper in [helpers.list_push, helpers.list_write] {
                assert!(calls.contains(&helper.as_u32()), "{case}: {calls:?}");
            }
        }
    }
}

fn assert_native_fixture(relative: &str, expected: &str) {
    let source =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative))
            .expect("checked fixture source");
    let module = crate::project::analyze_source("main", "main.wzi", source).unwrap();
    let session = crate::api::Session::from_modules(vec![module], 0).unwrap();
    assert!(session.diagnostics().unwrap().is_empty());
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).unwrap();
    let native = NativeProgram::compile(&program).unwrap();
    if relative.ends_with("inout_writes_back_on_every_way_out-01.wzi") {
        let (id, body) = program
            .bodies
            .iter()
            .enumerate()
            .find(|(_, body)| body.name == "errs")
            .unwrap();
        let id = BodyId(id as u32);
        assert!(
            body.code
                .iter()
                .enumerate()
                .any(|(pc, op)| matches!(op, Op::IsVariant(..)) && native.supports_region(id, pc))
        );
        assert!(
            body.code
                .iter()
                .enumerate()
                .any(|(pc, op)| matches!(op, Op::Return(..)) && !native.supports_region(id, pc))
        );
    }
    let launch = crate::authority::Launch::unflagged(&session.checked);
    let mut observations = Vec::new();
    for enabled in [false, true] {
        let mut driver = crate::runtime::SimulationDriver::new(crate::interp::eval::TEST_SEED);
        driver.strategy = crate::runtime::ScheduleStrategy::Fifo;
        let tier = enabled.then_some(crate::vm::NativeTier {
            program: &program,
            native: &native,
        });
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::vm::run_main_on(
                &session.checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
                tier,
            )
        }))
        .map_err(|panic| {
            panic
                .downcast_ref::<&str>()
                .map(|text| text.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default()
        });
        observations.push((driver.stdout.clone(), driver.stderr.clone(), outcome));
    }
    assert_eq!(observations[0].0, expected);
    assert_eq!(observations[0].1, "");
    let outcome = observations[0]
        .2
        .as_ref()
        .expect("plain VM never panics the host");
    assert_eq!((outcome.code, &outcome.failure), (0, &None));
    assert_eq!(observations[1], observations[0], "{relative}");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn inout_parameters_survive_an_aggregate_return_fallback() {
    assert_native_fixture(
        "tests/fixtures/embedded/programs/run/inout_writes_back_on_every_way_out-01.wzi",
        "1 Err(\"no\") 2 7 3\n",
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_enum_references_preserve_values_and_callable_constructors() {
    assert_native_fixture(
        "tests/fixtures/embedded/programs/check/bare_variants_are_local_values_and_constructors-01.wzi",
        "",
    );
    assert_native_fixture(
        "tests/fixtures/embedded/programs/vm/function_values_agree-01.wzi",
        "20\n14\n[Wrap(value: 1), Wrap(value: 2)]\n[Some(1), Some(2)]\n",
    );
    assert_native_fixture(
        "tests/fixtures/embedded/programs/vm/sort_by_key_and_desc_agree-01.wzi",
        "key Ada\nkey Lin\nkey Bea\n[Player(name: \"Lin\", score: 12), Player(name: \"Bea\", score: 12), Player(name: \"Ada\", score: 9)]\n[Player(name: \"Bea\", score: 12), Player(name: \"Lin\", score: 12), Player(name: \"Ada\", score: 9)]\n[\"c\", \"b\", \"a\"]\n[(1, 3), (1, 2), (0, 9)]\n[1, 2, 3]\nordinary enum\none\nnegative\npositive\n[1, 2]\n",
    );
    assert_native_fixture(
        "tests/fixtures/embedded/programs/vm/typed_empty_collection_constructors_agree-01.wzi",
        "",
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_enum_references_require_a_known_nullary_value() {
    let mut program = program(vec![Op::VariantRef(0, EnumId(0), 0), Op::Return(0)], 1);
    let body = &mut program.bodies[0];
    body.scalar.fill(false);
    body.scalar_types.fill(None);
    body.scalar_results.fill(None);
    body.result_scalar = None;
    body.result_ownership[0] = crate::vm::code::OwnershipClass::Counted;
    for declaration in [Vec::new(), vec![vec![1]]] {
        program.enum_variant_arities = declaration;
        let native = NativeProgram::compile(&program).unwrap();
        assert!(!native.supports(BodyId(0)));
        assert!(!native.supports_region(BodyId(0), 0));
    }
    program.enum_variant_arities = vec![vec![0]];
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.supports_region(BodyId(0), 0));
    let mut state = native.start_region(BodyId(0)).unwrap();
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    let GuestValue::Enum {
        id,
        variant,
        payload,
    } = state.take_owned(0).unwrap()
    else {
        panic!("nullary enum value")
    };
    assert_eq!(id, EnumId(0));
    assert_eq!(variant, 0);
    assert!(payload.is_empty());
    depth.retire(root);
    program.enum_variant_arities = vec![Vec::new()];
    assert!(NativeProgram::compile(&program).is_err());
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn inout_publication_separates_resumption_from_terminal_traps() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let mut program = program(
        vec![
            Op::Int(0, -9),
            Op::NegInt(0, 0),
            Op::Call(2, Callee::Fn(FnId(0)), 4, 0, 0),
            Op::Str(3, 0),
            Op::Return(2),
        ],
        4,
    );
    let body = &mut program.bodies[0];
    body.params = vec![
        ParamDecl {
            mode: ParamMode::Inout,
            ownership: OwnershipClass::None,
        },
        ParamDecl {
            mode: ParamMode::Inout,
            ownership: OwnershipClass::Counted,
        },
    ];
    body.scalar[1] = false;
    body.scalar_types[1] = None;
    body.scalar[3] = false;
    body.scalar_types[3] = None;
    body.scalar_results[3..].fill(None);
    body.result_ownership[3] = OwnershipClass::Counted;
    program.strings.push("stop".into());
    let child = self::program(vec![Op::Int(0, 17), Op::Return(0)], 1)
        .bodies
        .pop()
        .unwrap();
    program.bodies.push(child);
    program.fns.push(BodyId(1));
    let native = NativeProgram::compile(&program).unwrap();
    for limit in [1, 2] {
        let profile = crate::execution::ExecutionOptions {
            max_call_depth: limit,
        }
        .validate()
        .unwrap();
        let mut depth = CallDepth::new(profile);
        let root = depth.admit().unwrap();
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write(0, NativeValue::Int(5));
        state.write_native_object(
            1,
            NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Int(11)]))),
        );
        state.write(3, NativeValue::Int(99));
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
            .unwrap();
        if limit == 1 {
            assert!(matches!(chunk, NativeChunk::ResourceLimit(_)));
            assert_eq!(fuel, 1);
            assert_eq!(depth.active(), 1);
            assert_eq!(state.current(), (BodyId(1), 0));
            let mut frames = state.into_continuation().frames;
            assert_eq!(frames.len(), 2);
            let child = frames.pop().unwrap();
            assert!(matches!(child.ownership, Some(CallOwnership::Refused)));
            assert!(matches!(child.slots[0], NativeSlot::Uninit));
            assert_eq!(child.caller.as_ref().unwrap().call_pc, 2);
            let parent = frames.pop().unwrap();
            assert!(matches!(
                parent.slots[0],
                NativeSlot::Scalar(NativeValue::Int(9))
            ));
            let NativeSlot::Owned(NativeObject::Guest(GuestValue::List(owner))) = &parent.slots[1]
            else {
                panic!("refusal retains caller cleanup owner")
            };
            assert!(matches!(owner.as_slice(), [GuestValue::Int(11)]));
            child.ownership.unwrap().retire(&mut depth);
            depth.retire(root);
            continue;
        } else {
            assert!(matches!(chunk, NativeChunk::Yielded));
            assert_eq!(fuel, 0);
            assert_eq!(depth.active(), 2);
            let caller = &state.call_frames[0];
            assert_eq!(&caller.registers[..2], &[9, SLOT_INT]);
            assert_eq!(caller.registers[7], SLOT_UNINIT);
            let (chunk, _) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
                .unwrap();
            assert!(matches!(chunk, NativeChunk::VmFallback));
            assert_eq!(state.current(), (BodyId(0), 3));
            assert_eq!(state.read(2), Some(NativeValue::Int(17)));
            assert_eq!(state.read(0), Some(NativeValue::Int(9)));
            assert_eq!(depth.active(), 1);
        }
        let GuestValue::List(owner) = state.take_owned(1).unwrap() else {
            panic!("inout owner retained")
        };
        assert!(matches!(owner.as_slice(), [GuestValue::Int(11)]));
        depth.retire(root);
    }
    let body = &mut program.bodies[0];
    body.code = vec![
        Op::Int(0, 9),
        Op::Int(2, 7),
        Op::DivIntImm(3, 2, 0),
        Op::Str(3, 0),
        Op::Return(3),
    ];
    body.scalar_results = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        None,
    ];
    body.result_ownership = vec![OwnershipClass::None; 5];
    body.result_ownership[3] = OwnershipClass::Counted;
    body.unwind = vec![0; 5];
    body.spans = vec![Span::new(0, 0); 5];
    let native = NativeProgram::compile(&program).unwrap();
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write_native_object(
        1,
        NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Int(11)]))),
    );
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(
        chunk,
        NativeChunk::Trapped(NativeTrap {
            kind: NativeTrapKind::DivByZero,
            body: BodyId(0),
            pc: 2
        })
    ));
    let frame = state.into_continuation().frames.pop().unwrap();
    assert!(matches!(frame.slots[0], NativeSlot::Uninit));
    let NativeSlot::Owned(NativeObject::Guest(GuestValue::List(owner))) = &frame.slots[1] else {
        panic!("trap retains owner for cleanup")
    };
    assert!(matches!(owner.as_slice(), [GuestValue::Int(11)]));
    assert!(frame.caller.is_none());
    depth.retire(root);
    let body = &mut program.bodies[0];
    body.code = vec![
        Op::Int(0, 9),
        Op::NegInt(2, 0),
        Op::Assign(2, Operand::local(0, OperandMode::Move)),
        Op::Str(3, 0),
        Op::Panic(3),
    ];
    body.scalar[3] = false;
    body.scalar_types[3] = None;
    body.scalar_results = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        None,
    ];
    body.result_ownership = vec![OwnershipClass::None; 5];
    body.result_ownership[3] = OwnershipClass::Counted;
    body.unwind = vec![0; 5];
    body.spans = vec![Span::new(0, 0); 5];
    let native = NativeProgram::compile(&program).unwrap();
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write_native_object(
        1,
        NativeObject::Guest(GuestValue::List(WzList::new(vec![GuestValue::Int(11)]))),
    );
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 3);
    assert_eq!(state.read(0), None);
    assert_eq!(state.registers[1], SLOT_UNINIT);
    depth.retire(root);
}

fn remaining_fixture(
    relative: &str,
    stdout: &str,
    failure: Option<&str>,
) -> (Program, NativeProgram) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let source = std::fs::read_to_string(path).unwrap();
    let module = crate::project::analyze_source("main", "main.wzi", source).unwrap();
    let session = crate::api::Session::from_modules(vec![module], 0).unwrap();
    assert!(session.diagnostics().unwrap().is_empty());
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).unwrap();
    let native = NativeProgram::compile(&program).unwrap();
    let launch = crate::authority::Launch::unflagged(&session.checked);
    let mut observations = Vec::new();
    for enabled in [false, true] {
        let mut driver = crate::runtime::SimulationDriver::new(crate::interp::eval::TEST_SEED);
        driver.strategy = crate::runtime::ScheduleStrategy::Fifo;
        reset_transitions();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::vm::run_main_on(
                &session.checked,
                &units,
                &launch,
                &mut driver,
                ExecutionProfile::default(),
                enabled.then_some(crate::vm::NativeTier {
                    program: &program,
                    native: &native,
                }),
            )
        }));
        let outcome = outcome.expect("neither backend panics the host");
        assert_eq!(driver.stdout, stdout);
        assert_eq!(driver.stderr, "");
        match failure {
            Some(message) => {
                assert_eq!(outcome.code, 1);
                assert!(outcome.failure.as_ref().unwrap().contains(message));
            }
            None => assert_eq!((outcome.code, &outcome.failure), (0, &None)),
        }
        if enabled {
            assert!(transitions().region_starts > 0);
        }
        observations.push(outcome);
    }
    assert_eq!(observations[0], observations[1]);
    (program, native)
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
#[allow(
    clippy::print_stderr,
    reason = "the actual trap and export bind the regression receipt"
)]
fn remaining_corpus_mutating_trap_keeps_its_vacancy_position() {
    let (program, native) = remaining_fixture(
        "tests/fixtures/embedded/programs/wirm_ownership/failed_mutating_turn_closes_its_linear_binder_before_the_collection-01.wzi",
        "closed 1\nclosed 2\n",
        Some("division by zero"),
    );
    let (id, body) = program
        .bodies
        .iter()
        .enumerate()
        .find(|(_, body)| body.name == "main")
        .unwrap();
    let id = BodyId(id as u32);
    let pc = body
        .code
        .iter()
        .position(|op| matches!(op, Op::DivInt(..) | Op::DivIntImm(_, _, 0)))
        .unwrap();
    let plan = body.unwind[pc];
    let vacancies = &program.cleanups[plan as usize].vacancies;
    assert_eq!(vacancies.len(), 1);
    let path = &program.paths[vacancies[0].path as usize];
    let [Proj::Index(index)] = path.as_slice() else {
        panic!("the actual vacancy has an index")
    };
    let owners = preserved_registers(body, &program);
    let initialized = initialized_registers(body, &program);
    let mask = abnormal_cleanup_publication(body, &program, &owners, &initialized).unwrap();
    assert!(!owners[pc][*index as usize]);
    assert!(mask[pc][*index as usize]);
    let entry = (0..=pc)
        .rfind(|&entry| native.supports_region(id, entry))
        .unwrap();
    let mut state = native.start_region(id).unwrap();
    for (reg, kind) in body.scalar_types.iter().enumerate() {
        if *kind == Some(ScalarType::Int) {
            state.write(reg as Reg, NativeValue::Int(0));
        }
        if owners[entry][reg] {
            state.registers[reg * 2 + 1] = SLOT_OPAQUE;
        }
    }
    state.write(*index, NativeValue::Int(0));
    state.set_pc(entry);
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
        .unwrap();
    let NativeChunk::Trapped(trap) = chunk else {
        panic!("actual fixture region traps")
    };
    assert_eq!(
        (trap.body, trap.pc, trap.kind),
        (id, pc as u32, NativeTrapKind::DivByZero)
    );
    let frame = state.into_continuation().frames.pop().unwrap();
    assert!(matches!(
        frame.slots[*index as usize],
        NativeSlot::Scalar(NativeValue::Int(0))
    ));
    eprintln!(
        "fixture trap body={id:?} pc={pc} entry={entry} plan={plan} vacancy={:?} path={path:?} exportedIndex={index}:Int(0)",
        vacancies[0]
    );
    depth.retire(root);
}

#[test]
fn remaining_corpus_cleanup_masks_walk_mixed_paths_and_refuse_dead_operands() {
    use crate::vm::code::{CleanupPlan, PlanKind};
    let mut program = program(
        vec![
            Op::Int(0, 7),
            Op::Int(1, 8),
            Op::Int(2, 9),
            Op::Int(3, 99),
            Op::Return(0),
        ],
        5,
    );
    program.paths.push(vec![
        Proj::Field(0),
        Proj::Key(0),
        Proj::Slice(1),
        Proj::Index(2),
    ]);
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: vec![Place {
            root: Root::Local(4),
            path: 1,
        }],
        entries: Vec::new(),
        kind: PlanKind::Scope,
    });
    program.bodies[0].unwind[4] = 1;
    let owners = preserved_registers(&program.bodies[0], &program);
    let initialized = initialized_registers(&program.bodies[0], &program);
    let mask =
        abnormal_cleanup_publication(&program.bodies[0], &program, &owners, &initialized).unwrap();
    assert_eq!(mask[4], [true, true, true, false, false]);
    assert!(initialized[4].as_ref().unwrap()[3]);
    for (operand, at) in [(0, 0), (1, 1), (2, 2)] {
        let mut bad = program;
        bad.bodies[0].unwind[4] = 0;
        bad.bodies[0].unwind[at] = 1;
        let owners = preserved_registers(&bad.bodies[0], &bad);
        let initialized = initialized_registers(&bad.bodies[0], &bad);
        assert!(
            abnormal_cleanup_publication(&bad.bodies[0], &bad, &owners, &initialized)
                .unwrap_err()
                .contains("not initialized")
        );
        bad.bodies[0].unwind[at] = 0;
        bad.bodies[0].unwind[4] = 1;
        program = bad;
        assert!(!initialized[at].as_ref().unwrap()[operand]);
    }
    program.paths[1] = vec![Proj::Field(0), Proj::Index(5)];
    let owners = preserved_registers(&program.bodies[0], &program);
    let initialized = initialized_registers(&program.bodies[0], &program);
    assert!(
        abnormal_cleanup_publication(&program.bodies[0], &program, &owners, &initialized)
            .unwrap_err()
            .contains("operand 5")
    );
    program.paths[1] = vec![Proj::Index(1)];
    program.bodies[0].code[2] = Op::Assign(2, Operand::local(1, OperandMode::Move));
    let initialized = initialized_registers(&program.bodies[0], &program);
    assert!(
        abnormal_cleanup_publication(&program.bodies[0], &program, &owners, &initialized).is_err()
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn remaining_corpus_task_result_premises_choose_both_publication_paths() {
    use crate::ast::ItemId;
    let program = program(vec![Op::Int(0, 1), Op::Return(0)], 3);
    let native = NativeProgram::compile(&program).unwrap();
    for result_scalar in [
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Float),
        Some(ScalarType::Bool),
        Some(ScalarType::Unit),
    ] {
        for materialized in [false, true] {
            for direct in [false, true] {
                let mut state = native.start_region(BodyId(0)).unwrap();
                state.closure_plans = Rc::new(HashMap::from([(
                    (1, 0),
                    Rc::new(ScalarClosurePlan {
                        body: BodyId(1),
                        module: ModuleId(0),
                        site: ClosureId::new(ItemId::Main, 0),
                        copy: false,
                        captures: vec![(2, false, ScalarKind::Int)],
                        result_scalar,
                    }),
                )]));
                state.write(2, NativeValue::Int(7));
                state.write_native_object(
                    1,
                    NativeObject::ScalarClosure(NativeScalarClosure {
                        plan: Rc::clone(&state.closure_plans[&(1, 0)]),
                        captures: vec![NativeValue::Int(7)],
                        materialized: None,
                    }),
                );
                state.materialize_elided_allocations = materialized;
                let handle = if direct {
                    assert_eq!(state.start_task(0, 1, 9), HELPER_SUCCESS);
                    let mut tasks = state.take_started_tasks();
                    assert_eq!(tasks.len(), 1);
                    let mut task = tasks.pop().unwrap();
                    assert_eq!(task.captures, [NativeValue::Int(7)]);
                    assert_eq!(task.depth.active(), 1);
                    task.ownership.retire(&mut task.depth);
                    assert_eq!(task.depth.active(), 0);
                    task.handle
                } else {
                    let mut depth = CallDepth::new(ExecutionProfile::default());
                    let root = depth.admit().unwrap();
                    let spawn = state.take_spawn(0, 1).unwrap();
                    assert_eq!(spawn.dst.result_scalar, result_scalar);
                    let handle = state.publish_spawn(spawn.dst);
                    depth.retire(root);
                    handle
                };
                assert_eq!(state.registers[3], SLOT_UNINIT);
                match handle {
                    NativePendingHandle::Compact(task) => {
                        assert!(!materialized && result_scalar.is_some());
                        let value = match result_scalar.unwrap() {
                            ScalarType::Int => NativeValue::Int(17),
                            ScalarType::Float => NativeValue::Float(2.5),
                            ScalarType::Bool => NativeValue::Bool(true),
                            ScalarType::Unit => NativeValue::Unit,
                            ScalarType::Fixed(_) | ScalarType::Raw(_) => {
                                unreachable!("the fixture spawns only the four primitives")
                            }
                        };
                        task.set_done(value);
                        assert!(
                            matches!(task.status(), NativeTaskStatus::Done(actual) if actual == value)
                        );
                    }
                    NativePendingHandle::Heap(task) => {
                        assert!(materialized || result_scalar.is_none());
                        *task.borrow_mut() = TaskResult::Done(GuestValue::str("non-scalar"));
                        assert!(
                            matches!(&*task.borrow(), TaskResult::Done(GuestValue::Str(text)) if &**text == "non-scalar")
                        );
                    }
                }
            }
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn remaining_corpus_unknown_task_refusal_keeps_the_closure_unpublished() {
    use crate::ast::ItemId;
    let program = program(vec![Op::Int(0, 1), Op::Return(0)], 3);
    let native = NativeProgram::compile(&program).unwrap();
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write_native_object(
        1,
        NativeObject::ScalarClosure(NativeScalarClosure {
            plan: Rc::new(ScalarClosurePlan {
                body: BodyId(1),
                module: ModuleId(0),
                site: ClosureId::new(ItemId::Main, 0),
                copy: false,
                captures: vec![(2, false, ScalarKind::Int)],
                result_scalar: None,
            }),
            captures: vec![NativeValue::Int(7)],
            materialized: None,
        }),
    );
    state.task_profile = crate::execution::ExecutionOptions { max_call_depth: 0 }
        .validate()
        .unwrap();
    let before = state.registers.clone();
    assert_eq!(state.start_task(0, 1, 9), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
    assert!(!state.started_tasks());
    let handle = state.object_handle(1).unwrap();
    let Some(NativeObject::ScalarClosure(closure)) = &state.objects[handle] else {
        panic!("refusal keeps the captured owner")
    };
    assert_eq!(closure.captures, [NativeValue::Int(7)]);
    state.task_profile = crate::execution::ExecutionOptions { max_call_depth: 1 }
        .validate()
        .unwrap();
    assert_eq!(state.start_task(0, 1, 9), HELPER_SUCCESS);
    let mut tasks = state.take_started_tasks();
    let mut task = tasks.pop().unwrap();
    assert!(tasks.is_empty());
    let NativePendingHandle::Heap(handle) = task.handle else {
        panic!("unknown result has a heap handle")
    };
    *handle.borrow_mut() = TaskResult::Cancelled;
    task.ownership.retire(&mut task.depth);
    assert_eq!(task.depth.active(), 0);
    assert!(matches!(&*handle.borrow(), TaskResult::Cancelled));
    assert_eq!(state.registers[3], SLOT_UNINIT);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn remaining_corpus_concurrency_keeps_non_scalar_results_and_scalar_tasks() {
    let (program, native) = remaining_fixture(
        "../../examples/v0.2/concurrency.wzi",
        "user-4 12 11\n[1, 4, 9, 16]\n55\nA finished round 1\nB finished round 1\nA finished round 2\nB finished round 2\n",
        None,
    );
    assert!(
        native
            .closure_plans
            .values()
            .any(|plan| plan.result_scalar.is_none())
    );
    assert!(
        native
            .closure_plans
            .values()
            .any(|plan| plan.result_scalar == Some(ScalarType::Int))
    );
    for plan in native.closure_plans.values() {
        assert_eq!(plan.result_scalar, program.body(plan.body).result_scalar);
    }
    assert!(
        transitions().spawn_exits > 0 || transitions().closure_starts > 0,
        "{:?}",
        transitions()
    );
}
