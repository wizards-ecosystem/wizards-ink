use super::*;

/// What one loop header of a generated function carries across its back
/// edges: every block parameter, and those among them that are the same on
/// every back edge, the same constant on every edge, or never read inside
/// the loop.
#[derive(PartialEq, Eq, Debug)]
struct Carried {
    params: usize,
    invariant: usize,
    constant: usize,
    unread: usize,
}

fn loop_carried(function: &cranelift::codegen::ir::Function) -> Vec<Carried> {
    use cranelift::codegen::dominator_tree::DominatorTree;
    use cranelift::codegen::flowgraph::ControlFlowGraph;
    use cranelift::codegen::ir::{BlockArg, Inst, InstructionData, Opcode, ValueDef};

    let cfg = ControlFlowGraph::with_function(function);
    let domtree = DominatorTree::with_function(function, &cfg);
    let dfg = &function.dfg;
    let argument = |inst: Inst, target: Block, index: usize| {
        dfg.insts[inst]
            .branch_destination(&dfg.jump_tables, &dfg.exception_tables)
            .iter()
            .filter(|call| call.block(&dfg.value_lists) == target)
            .map(|call| match call.args(&dfg.value_lists).nth(index) {
                Some(BlockArg::Value(value)) => dfg.resolve_aliases(value),
                other => panic!("a back edge passes a plain value, not {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let constant = |value: Value| match dfg.value_def(value) {
        ValueDef::Result(inst, 0) => match dfg.insts[inst] {
            InstructionData::UnaryImm {
                opcode: Opcode::Iconst,
                imm,
            } => Some(imm.bits()),
            _ => None,
        },
        _ => None,
    };
    let mut carried = Vec::new();
    for header in function.layout.blocks() {
        let latches: Vec<_> = cfg
            .pred_iter(header)
            .filter(|pred| domtree.dominates(header, pred.block, &function.layout))
            .collect();
        if latches.is_empty() {
            continue;
        }
        let mut members = HashSet::from([header]);
        let mut work: Vec<_> = latches.iter().map(|latch| latch.block).collect();
        while let Some(block) = work.pop() {
            if members.insert(block) {
                work.extend(cfg.pred_iter(block).map(|pred| pred.block));
            }
        }
        let params = dfg.block_params(header);
        let mut summary = Carried {
            params: params.len(),
            invariant: 0,
            constant: 0,
            unread: 0,
        };
        for (index, param) in params.iter().copied().enumerate() {
            let back: Vec<_> = latches
                .iter()
                .flat_map(|latch| argument(latch.inst, header, index))
                .collect();
            if back.iter().all(|value| *value == param) {
                summary.invariant += 1;
            }
            let incoming: Vec<_> = cfg
                .pred_iter(header)
                .flat_map(|pred| argument(pred.inst, header, index))
                .map(constant)
                .collect();
            if incoming
                .iter()
                .all(|value| value.is_some() && *value == incoming[0])
            {
                summary.constant += 1;
            }
            let read = members.iter().any(|block| {
                function.layout.block_insts(*block).any(|inst| {
                    dfg.inst_args(inst)
                        .iter()
                        .any(|value| dfg.resolve_aliases(*value) == param)
                })
            });
            if !read {
                summary.unread += 1;
            }
        }
        carried.push(summary);
    }
    carried
}

fn retained_linear_caller(dictionary: bool) -> (Program, BodyId, usize) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/embedded/programs/guest_depth_vm/native-limit-handback-01.wzi");
    let mut program = compile_source(
        &path,
        include_str!(
            "../../../tests/fixtures/embedded/programs/guest_depth_vm/native-limit-handback-01.wzi"
        )
        .to_owned(),
    );
    let root = BodyId(
        program
            .bodies
            .iter()
            .position(|body| body.name == "main")
            .unwrap() as u32,
    );
    let (pc, function) = program
        .body(root)
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| {
            if let Op::Call(_, Callee::Fn(function), _, _, 0) = *op {
                Some((pc, function))
            } else {
                None
            }
        })
        .unwrap();
    if dictionary {
        let params = program.call_params(Callee::Fn(function)).unwrap().to_vec();
        let id = program.dictionary_calls.len() as u32;
        program
            .dictionary_calls
            .push(crate::vm::code::DictionaryCallDecl { function, params });
        let Op::Call(_, callee, _, _, _) = &mut program.bodies[root.0 as usize].code[pc] else {
            unreachable!()
        };
        *callee = Callee::Dictionary(id);
    }
    (program, root, pc)
}

fn borrowed_component(mode: OperandMode, dictionary: bool) -> Program {
    use crate::vm::code::{DictionaryCallDecl, OwnershipClass, ParamDecl, ParamMode};
    let param = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    let mut target = program(vec![Op::Return(0)], 1).bodies.remove(0);
    target.params.push(param);
    let mut caller = program(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode,
                },
            ),
            Op::Call(
                2,
                if dictionary {
                    Callee::Dictionary(0)
                } else {
                    Callee::Fn(FnId(0))
                },
                1,
                1,
                0,
            ),
            Op::Str(3, 0),
            Op::Return(3),
        ],
        4,
    )
    .bodies
    .remove(0);
    caller.params.push(param);
    for body in [&mut caller, &mut target] {
        body.scalar.fill(false);
        body.scalar_types.fill(None);
        body.scalar_results.fill(None);
        body.result_scalar = None;
    }
    Program {
        bodies: vec![caller, target],
        fns: vec![BodyId(1)],
        strings: vec!["boundary".into()],
        writebacks: vec![Vec::new()],
        dictionary_calls: if dictionary {
            vec![DictionaryCallDecl {
                function: FnId(0),
                params: vec![param],
            }]
        } else {
            Vec::new()
        },
        ..Program::default()
    }
}

fn parameter_boundary(params: Vec<crate::vm::code::ParamDecl>, dictionary: bool) -> Program {
    use crate::vm::code::{DictionaryCallDecl, OwnershipClass};
    let count = params.len() as u32;
    let returned = params
        .iter()
        .position(|param| param.ownership == OwnershipClass::Counted)
        .unwrap() as u32;
    let mut code: Vec<_> = (0..count)
        .filter(|&reg| reg != returned)
        .map(Op::Release)
        .collect();
    code.push(Op::Return(returned));
    let mut target = program(code, count).bodies.remove(0);
    target.params = params.clone();
    let mut caller = program(
        vec![
            Op::Call(
                count,
                if dictionary {
                    Callee::Dictionary(0)
                } else {
                    Callee::Fn(FnId(0))
                },
                0,
                count,
                0,
            ),
            Op::Str(count + 1, 0),
            Op::Return(count + 1),
        ],
        count + 2,
    )
    .bodies
    .remove(0);
    caller.params = params.clone();
    for body in [&mut caller, &mut target] {
        body.scalar.fill(false);
        body.scalar_types.fill(None);
        body.scalar_results.fill(None);
        body.result_scalar = None;
        for (reg, param) in body.params.iter().enumerate() {
            if param.ownership == OwnershipClass::None {
                body.scalar[reg] = true;
                body.scalar_types[reg] = Some(ScalarType::Int);
            }
        }
    }
    Program {
        bodies: vec![caller, target],
        fns: vec![BodyId(1)],
        strings: vec!["boundary".into()],
        writebacks: vec![Vec::new()],
        dictionary_calls: if dictionary {
            vec![DictionaryCallDecl {
                function: FnId(0),
                params,
            }]
        } else {
            Vec::new()
        },
        ..Program::default()
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_hot_native_loop_carries_only_what_it_uses() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/memory/a_hot_native_loop_carries_only_what_it_uses-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
        .expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let main = program
        .fn_body(session.checked.main_fn().expect("program main"))
        .expect("main body");
    let mut loops = None;
    NativeProgram::compile_observed(&program, &mut |body, function| {
        if body == main {
            loops = Some(loop_carried(function));
        }
    })
    .expect("program lowers natively");
    let loops = loops.expect("main compiles natively");
    assert!(loops.iter().any(|carried| carried.params > 0), "{loops:?}");
    for carried in &loops {
        assert_eq!(
            (carried.invariant, carried.constant, carried.unread),
            (0, 0, 0),
            "{loops:?}"
        );
    }
}

/// A body with 1,000 values live across its recursive call has a direct
/// frame of several KiB: the reserve covers it, and under a smaller frame
/// bound the body stops being direct instead.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_direct_frame_over_the_bound_leaves_its_body_indirect() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/native_direct_calls/deep_direct_recursion_with_large_frames_matches_the_vm-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
        .expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let deep = program
        .bodies
        .iter()
        .position(|body| body.name == "deep")
        .expect("fixture function");
    let native = NativeProgram::compile(&program).expect("program lowers natively");
    assert!(native.direct_bodies[deep]);
    assert!(
        native.stack_reserve >= NATIVE_STACK_GUARD + NATIVE_HELPER_HEADROOM + 8 * 1000,
        "{}",
        native.stack_reserve
    );
    let bounded = NativeProgram::compile_bounded(&program, &mut |_, _| {}, 4 * 1024)
        .expect("program lowers natively");
    assert!(!bounded.direct_bodies[deep]);
    assert!(bounded.stack_reserve <= NATIVE_STACK_GUARD + NATIVE_HELPER_HEADROOM + 4 * 1024);
}

/// A direct call reaches its callee by absolute address: the JIT puts each
/// function's code wherever it allocates memory, which can lie farther than
/// a near call's 2 GiB reach once a process has compiled many programs.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_calls_reach_their_callees_at_any_distance() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/native_direct_calls/depth_refusal_at_the_exact_limit_inside_a_nested_direct_call-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string())
        .expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&session.checked, &units).expect("program compiles");
    let mut references = 0;
    let native = NativeProgram::compile_observed(&program, &mut |_, function| {
        for (_, callee) in &function.dfg.ext_funcs {
            references += 1;
            assert!(
                !callee.colocated,
                "{:?} is called as a near function",
                callee.name
            );
        }
    })
    .expect("program lowers natively");
    assert!(native.direct_bodies.iter().any(|direct| *direct));
    assert!(references > 0);
}

/// The floor is the higher of the entry's budget and the thread's reserve;
/// a thread whose reserve does not fit below the entry, or whose bounds are
/// unknown, makes no direct call.
#[test]
fn the_direct_stack_floor_keeps_the_budget_and_the_thread_reserve() {
    let low = 0x10_0000;
    let reserve = 96 * 1024;
    let deep = low + 4 * 1024 * 1024;
    assert_eq!(
        direct_stack_floor(deep, Some(low), reserve),
        deep - NATIVE_STACK_BUDGET
    );
    let shallow = low + 160 * 1024;
    assert_eq!(
        direct_stack_floor(shallow, Some(low), reserve),
        low + reserve
    );
    let cramped = low + 64 * 1024;
    assert!(direct_stack_floor(cramped, Some(low), reserve) >= cramped);
    assert_eq!(direct_stack_floor(deep, None, reserve), usize::MAX);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_calls_reject_an_uninitialized_declared_result() {
    let target = program(vec![Op::Return(0)], 1)
        .bodies
        .pop()
        .expect("target body");
    let mut caller = program(
        vec![Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0), Op::Return(0)],
        1,
    )
    .bodies
    .pop()
    .expect("caller body");
    caller.name = "caller".to_string();
    let program = Program {
        bodies: vec![target, caller],
        fns: vec![BodyId(0)],
        ..Program::default()
    };

    let native = NativeProgram::compile(&program).expect("compile direct call");
    assert!(native.supports(BodyId(1)));
    assert_eq!(
        native.run_scalar(BodyId(1), &[]),
        Err("body 1 exited an allegedly complete native lowering".to_string())
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_helpers_return_without_replaying_the_parent_call() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut target = program(
        vec![
            Op::Assign(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(1),
        ],
        2,
    )
    .bodies
    .pop()
    .expect("target body");
    target.name = "target".to_string();
    target.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    target.scalar = vec![false, false];
    target.scalar_types = vec![None, None];
    target.scalar_results = vec![None; target.code.len()];
    target.result_scalar = None;

    let mut caller = program(
        vec![
            Op::Call(1, Callee::Fn(FnId(0)), 0, 1, 0),
            Op::Str(2, 0),
            Op::Return(2),
        ],
        3,
    )
    .bodies
    .pop()
    .expect("caller body");
    caller.name = "caller".to_string();
    caller.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    caller.scalar = vec![false, false, false];
    caller.scalar_types = vec![None, None, None];
    caller.scalar_results = vec![None; caller.code.len()];
    caller.result_scalar = None;

    let program = Program {
        bodies: vec![target, caller],
        fns: vec![BodyId(0)],
        strings: vec!["unused".to_string()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile fallback boundary");
    let mut state = native
        .start_region(BodyId(1))
        .expect("start fallback boundary");
    state.write_native_object(
        0,
        NativeObject::Guest(GuestValue::Struct {
            id: StructId(77),
            fields: Heap::from_values(std::iter::once(GuestValue::Int(9))),
        }),
    );

    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 17)
        .expect("run fallback boundary");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 16);
    assert_eq!(state.pc(), 1);
    assert_eq!(state.registers[1], SLOT_UNINIT);
    assert_eq!(depth.active(), 1);
    let owner = state
        .take_owned(1)
        .expect("the completed call delivers its returned owner");
    let GuestValue::Struct { id, fields } = owner else {
        panic!("the returned value is the struct")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(fields.as_slice(), [GuestValue::Int(9)]));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn direct_tree_parameters_guard_a_vm_imported_representation() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut target = program(vec![Op::Release(0), Op::Int(1, 7), Op::Return(1)], 2)
        .bodies
        .pop()
        .expect("target body");
    target.name = "target".to_string();
    target.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    target.scalar = vec![false, true];
    target.scalar_types = vec![None, Some(ScalarType::Int)];
    target.scalar_results = vec![None, Some(ScalarType::Int), Some(ScalarType::Int)];
    target.result_scalar = Some(ScalarType::Int);

    let mut caller = program(
        vec![
            Op::Int(0, 42),
            Op::Call(1, Callee::Struct(StructId(77)), 0, 1, 0),
            Op::Str(2, 0),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::Call(4, Callee::Fn(FnId(0)), 3, 1, 0),
            Op::Return(4),
        ],
        5,
    )
    .bodies
    .pop()
    .expect("caller body");
    caller.name = "caller".to_string();
    caller.scalar = vec![true, false, false, false, true];
    caller.scalar_types = vec![
        Some(ScalarType::Int),
        None,
        None,
        None,
        Some(ScalarType::Int),
    ];
    caller.scalar_results = vec![
        Some(ScalarType::Int),
        None,
        None,
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Int),
    ];
    caller.result_scalar = Some(ScalarType::Int);

    let program = Program {
        bodies: vec![target, caller],
        fns: vec![BodyId(0)],
        strings: vec!["boundary".to_string()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile tree guard");
    let mut state = native
        .start_region(BodyId(1))
        .expect("start tree guard region");
    state.set_pc(4);
    state.write_native_object(
        3,
        NativeObject::Guest(GuestValue::Struct {
            id: StructId(77),
            fields: Heap::from_values(std::iter::once(GuestValue::Int(42))),
        }),
    );

    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 17)
        .expect("run tree guard region");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 17);
    assert_eq!(state.pc(), 4);
    assert!(state.take_owned(3).is_some());

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_call_result_the_vm_delivered_is_checked_before_tree_construction() {
    let program = wrapped_call_result();
    let native = NativeProgram::compile(&program).expect("compile wrapped call");
    assert!(native.supports_region(BodyId(1), 1));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let callee = native.start_region(BodyId(0)).expect("callee region");
    let delivered = TreeAggregate::import_value(
        Rc::clone(&callee.tree_storage),
        Rc::clone(&callee.tree_schemas),
        Rc::clone(&callee.tree_schema_tags),
        GuestValue::Enum {
            id: EnumId(0),
            variant: 1,
            payload: Heap::from_values(std::iter::empty()),
        },
    )
    .expect("the callee's arena holds its result");
    let mut state = native.start_region(BodyId(1)).expect("caller region");
    state.set_pc(1);
    state.write_native_object(0, NativeObject::Tree(delivered));
    assert_eq!(state.registers[1], SLOT_OBJECT);
    state.tree_storage.borrow_mut().fields.reserve(4);
    state.refresh_tree_view();

    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("run the resumed caller");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 8);
    assert_eq!(state.pc(), 2);
    assert_eq!(state.tree_view.field_len, 0);
    assert!(matches!(
        state.take_owned(1),
        Some(GuestValue::Enum { variant: 1, .. })
    ));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_call_result_delivered_in_the_same_state_constructs_in_its_arena() {
    let program = wrapped_call_result();
    let native = NativeProgram::compile(&program).expect("compile wrapped call");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut state = native.start_region(BodyId(1)).expect("caller region");
    state.tree_storage.borrow_mut().fields.reserve(4);
    state.refresh_tree_view();

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .expect("run the caller");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.pc(), 3);
    assert_eq!(state.tree_view.field_len, 1);
    let Some(GuestValue::Struct { id, fields }) = state.take_owned(2) else {
        panic!("the caller constructs its struct natively")
    };
    assert_eq!(id, StructId(77));
    assert!(matches!(
        fields.as_slice(),
        [GuestValue::Enum { variant: 1, .. }]
    ));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_direct_scalar_relay_retains_call_fuel_and_trap_continuations() {
    let program = compile_file(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/embedded/programs/guest_depth_vm/native-trap-handback-02.wzi"),
    );
    let named = |name| {
        BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == name)
                .unwrap() as u32,
        )
    };
    let relay = named("relay");
    let divide = named("divide");
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.direct_bodies[relay.0 as usize]);
    assert!(native.direct_bodies[divide.0 as usize]);
    assert!(native.supports(relay) && native.supports(divide));
    let call_pc = program.body(relay).code.iter().position(|op| {
            matches!(*op, Op::Call(_, Callee::Fn(id), _, _, 0) if program.fns[id.0 as usize] == divide)
        }).unwrap();
    for fuel in [1, 4000] {
        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let mut state = native
            .start(relay, &[NativeValue::Int(7), NativeValue::Int(0)])
            .unwrap();
        let (mut chunk, left) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
            .unwrap();
        assert_eq!(left, fuel - 1);
        assert_eq!(depth.active(), 2);
        if fuel == 1 {
            assert!(matches!(chunk, NativeChunk::Yielded));
            assert_eq!(state.current(), (divide, 0));
            let (resumed, left) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
                .unwrap();
            assert_eq!(left, 4000);
            chunk = resumed;
        }
        let NativeChunk::Trapped(trap) = chunk else {
            panic!("the admitted relay traps")
        };
        assert_eq!(trap.kind, NativeTrapKind::DivByZero);
        assert_eq!(trap.body, divide);
        assert!(matches!(
            program.body(divide).code[trap.pc as usize],
            Op::DivInt(..)
        ));
        let mut frames = state.into_continuation().frames;
        assert_eq!(
            frames.iter().map(|frame| frame.body).collect::<Vec<_>>(),
            [relay, divide]
        );
        assert_eq!(frames[0].pc as usize, call_pc + 1);
        assert!(frames[0].caller.is_none() && frames[0].ownership.is_none());
        let child = frames.pop().unwrap();
        assert_eq!(child.pc, trap.pc);
        let caller = child.caller.unwrap();
        assert_eq!(caller.body, relay);
        assert_eq!(caller.call_pc as usize, call_pc);
        assert_eq!(caller.pc as usize, call_pc + 1);
        child.ownership.unwrap().retire(&mut depth);
        depth.retire(root);
        assert_eq!(depth.active(), 0);
    }
}

#[test]
fn retained_linear_call_entries_require_an_after_dispatch_owner() {
    use crate::vm::code::{CleanupDrop, OwnershipClass, PlanKind};
    for dictionary in [false, true] {
        let (mut program, root, pc) = retained_linear_caller(dictionary);
        let body = program.body(root);
        let mut classes = Vec::new();
        crate::vm::memory::OwnershipFlow::new(&program, body).walk(&program, body, |at, facts| {
            if at == pc {
                classes = facts.to_vec();
            }
        });
        assert!(call_retains_linear_cleanup(body, &program, pc, &classes));
        let pending = body.unwind[pc] as usize;
        let PlanKind::PendingCall { resume } = program.cleanups[pending].kind else {
            panic!("the compiled call names its after-dispatch scope")
        };
        let scope = resume as usize;
        let retained = program.cleanups[scope].entries.clone();
        assert_eq!(retained.len(), 1);
        let slot = retained[0].slot as usize;
        assert_eq!(classes[slot], OwnershipClass::Linear);
        for class in [OwnershipClass::None, OwnershipClass::Counted] {
            classes[slot] = class;
            assert!(!call_retains_linear_cleanup(
                program.body(root),
                &program,
                pc,
                &classes
            ));
        }
        classes[slot] = OwnershipClass::Linear;
        program.cleanups[scope].entries.clear();
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        let Op::Call(_, _, start, _, _) = program.body(root).code[pc] else {
            unreachable!()
        };
        classes[start as usize] = OwnershipClass::Linear;
        program.cleanups[scope].entries.push(CleanupDrop {
            slot: start,
            moved: Vec::new(),
        });
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        program.cleanups[scope].entries = retained;
        program.cleanups[pending].kind = PlanKind::PendingCall { resume: u32::MAX };
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        program.cleanups[pending].kind = PlanKind::PendingCall { resume };
        let original = program.body(root).code[pc];
        let Op::Call(dst, callee, start, count, _) = original else {
            unreachable!()
        };
        program.bodies[root.0 as usize].code[pc] = Op::Call(dst, callee, start, count, 1);
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
        program.bodies[root.0 as usize].code[pc] = Op::Int(dst, 0);
        assert!(!call_retains_linear_cleanup(
            program.body(root),
            &program,
            pc,
            &classes
        ));
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn retained_linear_calls_preserve_fuel_refusal_and_opaque_owners() {
    for dictionary in [false, true] {
        let (program, body, pc) = retained_linear_caller(dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        assert!(native.supports_region(body, pc));
        assert!(!native.supports_region(body, pc + 1));
        let Op::Call(dst, _, start, _, _) = program.body(body).code[pc] else {
            unreachable!()
        };
        for fuel in [0, 1, 20] {
            for max_call_depth in [1, 8] {
                let profile = crate::execution::ExecutionOptions { max_call_depth }
                    .validate()
                    .unwrap();
                let mut depth = CallDepth::new(profile);
                let root = depth.admit().unwrap();
                let mut state = native.start_region(body).unwrap();
                state.mark_opaque(0);
                state.write(start, NativeValue::Int(3));
                state.set_pc(pc);
                let (chunk, remaining) = native
                    .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                    .unwrap();
                if fuel == 0 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(state.current(), (body, pc as u32));
                    assert_eq!(remaining, 0);
                    assert_eq!(depth.active(), 1);
                } else if max_call_depth == 1 {
                    let NativeChunk::ResourceLimit(refusal) = chunk else {
                        panic!("the child admission refuses")
                    };
                    assert_eq!(refusal.attempted, 2);
                    assert_eq!(depth.active(), 1);
                } else if fuel == 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(remaining, 0);
                    assert_eq!(depth.active(), 2);
                } else {
                    assert!(matches!(chunk, NativeChunk::VmFallback));
                    assert_eq!(state.current(), (body, pc as u32 + 1));
                    assert_eq!(state.read(dst), Some(NativeValue::Int(7)));
                    assert_eq!(depth.active(), 1);
                }
                let frames = state.into_continuation().frames;
                assert!(matches!(frames[0].slots[0], NativeSlot::Opaque));
                for frame in frames.into_iter().rev() {
                    if let Some(ownership) = frame.ownership {
                        ownership.retire(&mut depth);
                    }
                }
                assert_eq!(depth.active(), 1);
                depth.retire(root);
                assert_eq!(depth.active(), 0);
            }
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn caller_regions_keep_native_callees_and_useful_continuations() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for (fixture, expected) in [
        (
            "a_tree_consumer_reads_field_kinds_from_the_schema-01.wzi",
            2000,
        ),
        (
            "a_tree_consumer_reads_field_kinds_from_the_schema-02.wzi",
            4000,
        ),
    ] {
        let program = compile_file(
            &root
                .join("tests/fixtures/embedded/programs/native_agreement")
                .join(fixture),
        );
        let named = |name| {
            BodyId(
                program
                    .bodies
                    .iter()
                    .position(|body| body.name == name)
                    .unwrap() as u32,
            )
        };
        let main = named("main");
        let total = named("total");
        let native = NativeProgram::compile(&program).unwrap();
        assert!(native.direct_bodies[total.0 as usize]);
        assert!(native.supports_region(total, 0));
        let caller = program.body(main);
        let call = caller
            .code
            .iter()
            .position(|op| {
                matches!(op, Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0)
                    if program.fns[program.function(*callee).unwrap().0 as usize] == total)
            })
            .unwrap();
        assert!(matches!(caller.code[call + 1], Op::Concat(..)));
        assert!(!native.supports_region(main, call));
        assert!(!native.supports_region(main, call + 1));
        let body = program.body(total);
        let calls: Vec<_> = body
                .code
                .iter()
                .enumerate()
                .filter_map(|(pc, op)| {
                    matches!(op,
                        Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, 0)
                        if program.fns[program.function(*callee).unwrap().0 as usize] == named("boxed"))
                    .then_some(pc)
                })
                .collect();
        assert_eq!(calls.len(), 1);
        for pc in calls {
            assert!(matches!(body.code[pc + 1], Op::Assign(..)));
            assert!(native.supports_region(total, pc));
            assert!(native.supports_region(total, pc + 1));
        }
        let profile = ExecutionProfile::default();
        let mut depth = CallDepth::new(profile);
        let permit = depth.admit().unwrap();
        let mut state = native.start_region(total).unwrap();
        state.write(0, NativeValue::Int(2000));
        let mut yields = 0;
        loop {
            match native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
                .unwrap()
                .0
            {
                NativeChunk::Returned(NativeValue::Int(value)) => {
                    assert_eq!(value, expected);
                    break;
                }
                NativeChunk::Yielded => {
                    yields += 1;
                    assert!(yields < 10);
                }
                _ => panic!("the schema loop must finish natively"),
            }
        }
        assert!(yields > 0);
        assert_eq!(depth.active(), 1);
        depth.retire(permit);
        assert_eq!(depth.active(), 0);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_acyclic_native_argument_region_retains_its_result_and_admission() {
    let program = compile_file(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
                "tests/fixtures/embedded/programs/native_agreement/a_match_passed_as_a_call_argument_keeps_its_arm-01.wzi",
            ),
        );
    let named = |name| {
        BodyId(
            program
                .bodies
                .iter()
                .position(|body| body.name == name)
                .unwrap() as u32,
        )
    };
    let main = named("main");
    let id = named("id");
    let body = program.body(main);
    let (call_pc, result) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Call(result, Callee::Fn(function), _, _, 0)
                if program.fns[function.0 as usize] == id =>
            {
                Some((pc, result))
            }
            _ => None,
        })
        .unwrap();
    assert!(matches!(body.code[call_pc + 1], Op::Concat(..)));
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.supports_region(main, 0));
    assert!(native.direct_bodies[id.0 as usize]);
    assert!(!native.supports_region(main, call_pc));
    assert!(!native.supports_region(main, call_pc + 1));
    for max_call_depth in [1, 2] {
        for fuel in [1, 4000] {
            let profile = crate::execution::ExecutionOptions { max_call_depth }
                .validate()
                .unwrap();
            let mut depth = CallDepth::new(profile);
            let root = depth.admit().unwrap();
            let mut state = native.start_region(main).unwrap();
            let (mut chunk, left) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                .unwrap();
            if max_call_depth == 1 {
                let NativeChunk::ResourceLimit(limit) = chunk else {
                    panic!("the new region must refuse its child at depth one")
                };
                assert_eq!(limit.limit, 1);
                assert_eq!(limit.attempted, 2);
                assert_eq!(
                    limit.site,
                    FailureSite::Source {
                        module: body.module,
                        span: body.spans[call_pc],
                    }
                );
                assert_eq!(limit.callee.name, "id");
                assert_eq!(state.current(), (id, 0));
                assert!(matches!(state.ownership, Some(CallOwnership::Refused)));
                assert_eq!(left, fuel);
            } else {
                assert_eq!(left, fuel - 1);
                if fuel == 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(state.current(), (id, 0));
                    assert_eq!(depth.active(), 2);
                    let (resumed, left) = native
                        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4000)
                        .unwrap();
                    assert_eq!(left, 4000);
                    chunk = resumed;
                }
                assert!(matches!(chunk, NativeChunk::VmFallback));
                assert_eq!(state.current(), (main, (call_pc + 1) as u32));
                assert_eq!(state.read(result), Some(NativeValue::Int(7)));
            }
            assert_eq!(depth.active(), 1);
            state.retire_calls(&mut depth);
            depth.retire(root);
            assert_eq!(depth.active(), 0);
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn borrowed_components_deliver_owners_without_fresh_call_admission() {
    for dictionary in [false, true] {
        let program = borrowed_component(OperandMode::Borrow, dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        assert!(native.supports_region(BodyId(0), 0));
        assert!(!native.supports_region(BodyId(0), 1));
        for start in [0, 1] {
            for fuel in [0, 1, 3] {
                let mut depth = CallDepth::new(ExecutionProfile::default());
                let root = depth.admit().unwrap();
                let mut state = native.start_region(BodyId(0)).unwrap();
                state.write_native_object(
                    0,
                    NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
                );
                if start == 1 {
                    assert!(state.write_borrowed(1, 0));
                    state.set_pc(1);
                }
                let (mut chunk, left) = native
                    .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                    .unwrap();
                if fuel == 0 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(left, 0);
                    assert_eq!(state.current(), (BodyId(0), start as u32));
                    assert_eq!(depth.active(), 1);
                } else {
                    assert_eq!(left, fuel - 1);
                }
                if fuel <= 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    let (resumed, left) = native
                        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4)
                        .unwrap();
                    assert_eq!(left, if fuel == 0 { 3 } else { 4 });
                    chunk = resumed;
                }
                assert!(matches!(chunk, NativeChunk::VmFallback));
                assert_eq!(state.current(), (BodyId(0), 2));
                assert_eq!(depth.active(), 1);
                let frames = state.into_continuation().frames;
                assert_eq!(frames.len(), 1);
                assert!(matches!(
                    frames[0].slots[0],
                    NativeSlot::Owned(NativeObject::Packed(_))
                ));
                assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
                assert!(matches!(
                    frames[0].slots[2],
                    NativeSlot::Owned(NativeObject::Packed(_))
                ));
                depth.retire(root);
            }
        }
        for mode in [OperandMode::Copy, OperandMode::Move] {
            let program = borrowed_component(mode, dictionary);
            let native = NativeProgram::compile(&program).unwrap();
            assert!(!native.supports_region(BodyId(0), 0));
            assert!(!native.supports_region(BodyId(0), 1));
            assert!(native.start_region(BodyId(0)).is_err());
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn internal_borrowed_calls_keep_refused_and_guarded_owners() {
    for dictionary in [false, true] {
        let program = borrowed_component(OperandMode::Borrow, dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        let profile = crate::execution::ExecutionOptions { max_call_depth: 1 }
            .validate()
            .unwrap();
        let mut depth = CallDepth::new(profile);
        let root = depth.admit().unwrap();
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        assert!(state.write_borrowed(1, 0));
        state.set_pc(1);
        let (chunk, left) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        let NativeChunk::ResourceLimit(limit) = chunk else {
            panic!("guest depth refusal")
        };
        assert_eq!(limit.attempted, 2);
        assert_eq!(left, 3);
        assert_eq!(depth.active(), 1);
        let mut frames = state.into_continuation().frames;
        assert_eq!(frames.len(), 2);
        assert!(matches!(
            frames[0].slots[0],
            NativeSlot::Owned(NativeObject::Packed(_))
        ));
        assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
        assert!(matches!(frames[0].slots[2], NativeSlot::Uninit));
        let child = frames.pop().unwrap();
        assert!(matches!(child.ownership, Some(CallOwnership::Refused)));
        assert_eq!(child.pc, 0);
        assert_eq!(child.caller.unwrap().call_pc, 1);
        child.ownership.unwrap().retire(&mut depth);
        depth.retire(root);

        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        state.mark_opaque(1);
        state.set_pc(1);
        let (chunk, left) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        assert!(matches!(chunk, NativeChunk::VmFallback));
        assert_eq!(left, 3);
        assert_eq!(state.current(), (BodyId(0), 1));
        assert_eq!(depth.active(), 1);
        let frames = state.into_continuation().frames;
        assert_eq!(frames.len(), 1);
        assert!(matches!(
            frames[0].slots[0],
            NativeSlot::Owned(NativeObject::Packed(_))
        ));
        assert!(matches!(frames[0].slots[1], NativeSlot::Opaque));
        assert!(matches!(frames[0].slots[2], NativeSlot::Uninit));
        depth.retire(root);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn component_entries_require_a_known_capture_preload_layout() {
    let mut program = program(
        vec![
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Capture(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Int(1, 2),
            Op::AddInt(2, 0, 1),
            Op::Str(3, 0),
            Op::Return(2),
        ],
        4,
    );
    program.strings.push("boundary".into());
    program.bodies[0].scalar[3] = false;
    program.bodies[0].scalar_types[3] = None;
    program.bodies[0].scalar_results[3] = None;
    assert_eq!(
        native_capture_preloads(&program.bodies[0]),
        Some(vec![(0, 0)])
    );
    let native = NativeProgram::compile(&program).unwrap();
    assert!(!native.supports_region(BodyId(0), 0));
    assert!(native.supports_region(BodyId(0), 1));
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write(0, NativeValue::Int(40));
    state.set_pc(1);
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, left) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(left, 3);
    assert_eq!(state.current(), (BodyId(0), 3));
    assert_eq!(state.read(2), Some(NativeValue::Int(42)));
    depth.retire(root);

    let program = compile_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "tests/fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-02.wzi",
        ));
    let native = NativeProgram::compile(&program).unwrap();
    let callback = program
        .bodies
        .iter()
        .position(|body| body.name == "fn(..)")
        .unwrap();
    assert!(native_capture_preloads(&program.bodies[callback]).is_none());
    assert!(
        !(0..program.bodies[callback].code.len())
            .any(|pc| native.supports_region(BodyId(callback as u32), pc))
    );
    let main = program
        .bodies
        .iter()
        .position(|body| body.name == "main")
        .unwrap();
    assert_eq!(
        native_capture_preloads(&program.bodies[main]),
        Some(Vec::new())
    );
    assert!(
        (0..program.bodies[main].code.len())
            .any(|pc| native.supports_region(BodyId(main as u32), pc))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn counted_parameter_boundaries_move_every_declared_owner() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let counted = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    let scalar = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    };
    for dictionary in [false, true] {
        for params in [
            vec![counted],
            vec![counted, scalar],
            vec![scalar, counted],
            vec![counted, counted],
        ] {
            let program = parameter_boundary(params.clone(), dictionary);
            let native = NativeProgram::compile(&program).unwrap();
            assert!(native.supports_region(BodyId(0), 0));
            for fuel in [0, 1, 3] {
                let mut state = native.start_region(BodyId(0)).unwrap();
                for (reg, param) in params.iter().enumerate() {
                    if param.ownership == OwnershipClass::Counted {
                        state.write_native_object(
                            reg as u32,
                            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(
                                StructId(77 + reg as u32),
                            ))),
                        );
                    } else {
                        state.write(reg as u32, NativeValue::Int(9));
                    }
                }
                let mut depth = CallDepth::new(ExecutionProfile::default());
                let root = depth.admit().unwrap();
                let (mut chunk, left) = native
                    .run_chunk(&mut state, &mut depth, TaskKey::ROOT, fuel)
                    .unwrap();
                assert_eq!(left, fuel.saturating_sub(1));
                if fuel <= 1 {
                    assert!(matches!(chunk, NativeChunk::Yielded));
                    assert_eq!(depth.active(), if fuel == 0 { 1 } else { 2 });
                    let (next, left) = native
                        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 4)
                        .unwrap();
                    assert_eq!(left, if fuel == 0 { 3 } else { 4 });
                    chunk = next;
                }
                assert!(matches!(chunk, NativeChunk::VmFallback));
                assert_eq!(state.current(), (BodyId(0), 1));
                assert_eq!(depth.active(), 1);
                let frames = state.into_continuation().frames;
                assert_eq!(frames.len(), 1);
                assert!(
                    frames[0].slots[..params.len()]
                        .iter()
                        .all(|slot| matches!(slot, NativeSlot::Uninit))
                );
                assert!(matches!(
                    frames[0].slots[params.len()],
                    NativeSlot::Owned(NativeObject::Packed(_))
                ));
                depth.retire(root);
            }
            let mut nonmatching = parameter_boundary(params.clone(), dictionary);
            let counted_at = params
                .iter()
                .rposition(|param| param.ownership == OwnershipClass::Counted)
                .unwrap();
            nonmatching.bodies[0].params[counted_at] = scalar;
            let native = NativeProgram::compile(&nonmatching).unwrap();
            assert!(!native.supports_region(BodyId(0), 0));
            assert!(native.start_region(BodyId(0)).is_err());
        }
        let mut local = parameter_boundary(vec![counted, counted], dictionary);
        local.bodies[0].params.pop();
        local.bodies[0].code.insert(
            0,
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
        );
        local.bodies[0].spans.insert(0, Span::new(0, 0));
        local.bodies[0].unwind.insert(0, 0);
        local.bodies[0]
            .result_ownership
            .insert(0, OwnershipClass::Counted);
        local.bodies[0].scalar_results.insert(0, None);
        let native = NativeProgram::compile(&local).unwrap();
        assert!(!(0..local.bodies[0].code.len()).any(|pc| native.supports_region(BodyId(0), pc)));
        assert!(native.start_region(BodyId(0)).is_err());
        let mut inout = parameter_boundary(vec![counted], dictionary);
        inout.bodies[0].params[0].mode = ParamMode::Inout;
        let native = NativeProgram::compile(&inout).unwrap();
        assert!(!native.supports_region(BodyId(0), 0));
        assert!(native.start_region(BodyId(0)).is_err());
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn counted_parameter_admission_never_proves_a_runtime_owner() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let counted = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    for dictionary in [false, true] {
        let program = parameter_boundary(vec![counted], dictionary);
        let native = NativeProgram::compile(&program).unwrap();
        for opaque in [false, true] {
            let mut state = native.start_region(BodyId(0)).unwrap();
            if opaque {
                state.mark_opaque(0);
            }
            let mut depth = CallDepth::new(ExecutionProfile::default());
            let root = depth.admit().unwrap();
            let (chunk, fuel) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
                .unwrap();
            assert!(matches!(chunk, NativeChunk::VmFallback));
            assert_eq!(fuel, 3);
            assert_eq!(depth.active(), 1);
            assert_eq!(state.current(), (BodyId(0), 0));
            let frames = state.into_continuation().frames;
            assert_eq!(frames.len(), 1);
            assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
            assert!(if opaque {
                matches!(frames[0].slots[0], NativeSlot::Opaque)
            } else {
                matches!(frames[0].slots[0], NativeSlot::Uninit)
            });
            depth.retire(root);
        }
        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        let moved = state.take_native_object(0).unwrap();
        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().unwrap();
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        assert!(matches!(chunk, NativeChunk::VmFallback));
        assert_eq!(fuel, 3);
        assert_eq!(depth.active(), 1);
        assert_eq!(state.registers[1], SLOT_UNINIT);
        assert!(matches!(moved, NativeObject::Packed(_)));
        depth.retire(root);

        let mut state = native.start_region(BodyId(0)).unwrap();
        state.write_native_object(
            0,
            NativeObject::Packed(PackedAggregate::new(PackedKind::Struct(StructId(77)))),
        );
        let mut depth = CallDepth::new(
            crate::execution::ExecutionOptions { max_call_depth: 1 }
                .validate()
                .unwrap(),
        );
        let root = depth.admit().unwrap();
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
            .unwrap();
        let NativeChunk::ResourceLimit(limit) = chunk else {
            panic!("counted call depth refusal")
        };
        assert_eq!((limit.limit, limit.attempted), (1, 2));
        assert_eq!(fuel, 3);
        assert_eq!(depth.active(), 1);
        let mut frames = state.into_continuation().frames;
        assert_eq!(frames.len(), 2);
        assert!(matches!(frames[0].slots[0], NativeSlot::Uninit));
        assert!(matches!(frames[0].slots[1], NativeSlot::Uninit));
        assert!(matches!(
            frames[1].slots[0],
            NativeSlot::Owned(NativeObject::Packed(_))
        ));
        let child = frames.pop().unwrap();
        assert!(matches!(child.ownership, Some(CallOwnership::Refused)));
        assert_eq!(child.caller.unwrap().call_pc, 0);
        child.ownership.unwrap().retire(&mut depth);
        depth.retire(root);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn counted_parameter_frontiers_use_original_dictionary_erasure() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let counted = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::Counted,
    };
    let scalar = ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    };
    let mut program = parameter_boundary(vec![counted], true);
    program.bodies[1].params[0] = scalar;
    program.bodies[1].scalar[0] = true;
    program.bodies[1].scalar_types[0] = Some(ScalarType::Int);
    program.bodies[1].scalar_results[0] = Some(ScalarType::Int);
    program.bodies[1].result_scalar = Some(ScalarType::Int);
    let native = NativeProgram::compile(&program).unwrap();
    assert!(native.supports_region(BodyId(0), 0));
    let mut state = native.start_region(BodyId(0)).unwrap();
    state.write(0, NativeValue::Int(17));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().unwrap();
    let (chunk, fuel) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 3)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(fuel, 2);
    assert_eq!(state.read(1), Some(NativeValue::Int(17)));
    assert_eq!(state.registers[1], SLOT_UNINIT);
    assert_eq!(depth.active(), 1);
    depth.retire(root);

    let mut erased = parameter_boundary(vec![counted], true);
    erased.dictionary_calls[0].params[0] = scalar;
    erased.bodies[0].code.insert(0, Op::Int(0, 17));
    erased.bodies[0].spans.insert(0, Span::new(0, 0));
    erased.bodies[0].unwind.insert(0, 0);
    erased.bodies[0]
        .result_ownership
        .insert(0, OwnershipClass::None);
    erased.bodies[0]
        .scalar_results
        .insert(0, Some(ScalarType::Int));
    let native = NativeProgram::compile(&erased).unwrap();
    assert!(!(0..erased.bodies[0].code.len()).any(|pc| native.supports_region(BodyId(0), pc)));
    assert!(native.start_region(BodyId(0)).is_err());

    let checked = compile_file(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi",
        ));
    assert!(checked.dictionary_calls.iter().any(|decl| {
        decl.params
            .iter()
            .zip(&checked.body(checked.fn_body(decl.function).unwrap()).params)
            .any(|(erased, concrete)| {
                erased.ownership == OwnershipClass::Counted
                    && concrete.ownership == OwnershipClass::None
            })
    }));
}
