use super::*;

use cranelift::codegen::control::ControlPlane;

use crate::native::guarded_returns::{DirectConstant, DirectGuardedReturn, direct_guarded_returns};
use crate::numeric::{IntKind, NumKind, NumOp};
use crate::vm::code::Numeric;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shuffle {
    Absent,
    Unrelated,
    Construct,
}

impl Shuffle {
    fn destination(self) -> Reg {
        if self == Self::Construct { 1 } else { 5 }
    }
}

/// The explicit residue retirement ends immediately before a jump target.
fn fused_projection_before_a_jump_target(shuffle: Shuffle, cell_source: bool) -> (Program, usize) {
    let mut code = vec![
        Op::JumpIfIntGe(9, 10, 0),
        Op::Bool(8, false),
        Op::JumpIfTrue(8, 0),
        Op::Int(0, 41),
        Op::Int(6, 1),
    ];
    if shuffle == Shuffle::Absent {
        code.push(Op::Int(5, 1));
    }
    let construct = code.len();
    code.extend([
        Op::Call(1, Callee::Struct(StructId(77)), 0, 1, 0),
        Op::Store(
            Place {
                root: Root::Local(2),
                path: 0,
            },
            Operand::local(1, OperandMode::Move),
        ),
    ]);
    if shuffle != Shuffle::Absent {
        code.push(Op::Assign(
            shuffle.destination(),
            Operand::local(6, OperandMode::Move),
        ));
    }
    code.extend([
        Op::Load(4, Operand::at(Root::Local(2), 1, OperandMode::Move)),
        Op::Release(2),
    ]);
    let after = code.len();
    code.extend([
        Op::AddInt(7, 4, shuffle.destination()),
        Op::IncrementInt(9, 0),
        Op::Return(7),
        Op::List(11, 0, 0),
        Op::Return(7),
    ]);
    code[0] = Op::JumpIfIntGe(9, 10, after as u32 + 2);
    code[2] = Op::JumpIfTrue(8, after as u32);
    let mut program = program(code, 12);
    program.paths.push(vec![Proj::Field(0)]);
    let body = &mut program.bodies[0];
    body.scalar = (0..12).map(|reg| ![1, 2, 3, 11].contains(&reg)).collect();
    body.scalar_types = (0..12)
        .map(|reg| match reg {
            1..=3 | 11 => None,
            8 => Some(ScalarType::Bool),
            _ => Some(ScalarType::Int),
        })
        .collect();
    body.scalar_results = body
        .code
        .iter()
        .map(|op| match op {
            Op::Bool(..) => Some(ScalarType::Bool),
            Op::Call(..)
            | Op::Store(
                _,
                Operand {
                    mode: OperandMode::Move,
                    ..
                },
            )
            | Op::Load(
                _,
                Operand {
                    mode: OperandMode::Move,
                    ..
                },
            )
            | Op::List(..) => None,
            _ => Some(ScalarType::Int),
        })
        .collect();
    body.result_scalar = Some(ScalarType::Int);
    if cell_source {
        body.cells.push(6);
    }
    (program, construct)
}

fn fused_projections(program: &Program) -> (NativeProgram, Vec<Option<FusedStruct>>, Vec<bool>) {
    let body = &program.bodies[0];
    let direct = direct_body_candidates(program, &vec![false; program.bodies.len()]);
    assert!(!direct[0], "the body is one the VM runs");
    let native = NativeProgram::compile(program).expect("compile the fused projection");
    let kinds = region_register_kinds(body, program);
    let ownership = crate::vm::memory::OwnershipFlow::new(program, body);
    let supported: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .map(|(pc, _)| {
            op_is_native(
                pc,
                body,
                &kinds,
                program,
                &direct,
                false,
                &ownership.state_before(program, body, pc),
            )
        })
        .collect();
    let entries = &native.bodies[0].as_ref().expect("compiled body").entries;
    let mut covered = vec![false; body.code.len()];
    let run = FusionRun {
        body,
        native: &supported,
        entries,
    };
    let (fused, skipped) = fused_struct_projects(run, program, &kinds, &mut covered);
    (native, fused, skipped)
}

#[test]
fn the_native_target_verifies_what_it_compiles_and_refuses_malformed_code() {
    let isa = native_isa().expect("the host is a native target");
    assert!(isa.flags().enable_verifier());
    let compile = |value| {
        let mut context = cranelift::codegen::Context::for_function(returning(value, &*isa));
        context
            .compile(&*isa, &mut ControlPlane::default())
            .map(|_| ())
            .map_err(|error| error.inner)
    };
    compile(types::I64).expect("a well-typed return compiles");
    let refused = compile(types::I32).expect_err("an I32 returned as I64 is malformed");
    assert!(
        matches!(refused, cranelift::codegen::CodegenError::Verifier(_)),
        "{refused:?}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn fused_packed_wrappers_preserve_an_interior_logical_root() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let code = vec![
        Op::Call(1, Callee::Struct(StructId(12)), 0, 1, 0),
        Op::Assign(2, Operand::local(1, OperandMode::Move)),
        Op::Call(3, Callee::Struct(StructId(13)), 2, 1, 0),
        Op::JumpIfTrue(4, 5),
        Op::Jump(0),
        Op::Str(5, 0),
    ];
    let program = Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "interior_packed_root".to_string(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers: 6,
            scalar: vec![false, false, false, false, true, false],
            scalar_types: vec![None, None, None, None, Some(ScalarType::Bool), None],
            scalar_results: vec![None; code.len()],
            result_ownership: code
                .iter()
                .map(|op| {
                    if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                        crate::vm::code::OwnershipClass::Counted
                    } else {
                        crate::vm::code::OwnershipClass::None
                    }
                })
                .collect(),
            result_scalar: None,

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        strings: vec!["fallback boundary".to_string()],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile fused packed wrappers");
    let mut state = native
        .start_region(BodyId(0))
        .expect("start fused packed region");

    let projected = PackedAggregate::new(PackedKind::Struct(StructId(10)))
        .wrap(PackedKind::Struct(StructId(11)))
        .expect("outer wrapper fits")
        .take_field(0)
        .expect("project the original leaf");
    assert_eq!(projected.root, 0);
    assert_eq!(projected.nodes().len(), 2);
    state.write_object(0, NativeObject::Packed(projected));
    state.write(4, NativeValue::Bool(true));

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("run fused packed wrappers");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    let value = state
        .take_native_object(3)
        .expect("fused result remains materialized")
        .into_value();
    let mut ids = Vec::new();
    let mut cursor = value;
    loop {
        let GuestValue::Struct { id, fields } = cursor else {
            panic!("packed chain contains only structs")
        };
        ids.push(id);
        if fields.is_empty() {
            break;
        }
        let mut fields = match fields.try_unwrap() {
            Ok(fields) => fields,
            Err(fields) => fields.to_vec(),
        };
        assert_eq!(fields.len(), 1);
        cursor = fields.pop().expect("one packed child");
    }
    assert_eq!(
        ids,
        [StructId(13), StructId(12), StructId(10)],
        "the discarded StructId(11) wrapper must stay unreachable"
    );

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn aggregate_equality_never_compares_native_handles() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let code = vec![
        Op::Int(0, 7),
        Op::Call(1, Callee::Struct(StructId(77)), 0, 1, 0),
        Op::Int(2, 7),
        Op::Call(3, Callee::Struct(StructId(77)), 2, 1, 0),
        Op::Eq(4, 1, 3),
        Op::Return(4),
    ];
    let program = Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "aggregate_equality".to_string(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers: 5,
            scalar: vec![true, false, true, false, true],
            scalar_types: vec![
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Bool),
            ],
            scalar_results: vec![
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Int),
                None,
                Some(ScalarType::Bool),
                Some(ScalarType::Bool),
            ],
            result_ownership: vec![crate::vm::code::OwnershipClass::None; code.len()],
            result_scalar: Some(ScalarType::Bool),

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        ..Program::default()
    };
    let native = NativeProgram::compile(&program).expect("compile aggregate equality");
    let mut state = native
        .start_region(BodyId(0))
        .expect("start aggregate equality");

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("run aggregate equality");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.root_pc(), 4);

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
#[expect(
    clippy::float_cmp,
    reason = "a fallback hands back the exact float it was given"
)]
fn atomic_list_push_uses_the_writeback_root_and_preserves_fallback_inputs() {
    let mut program = program(
        vec![
            Op::Call(
                3,
                Callee::Builtin(crate::check::types::BuiltinId(0)),
                1,
                2,
                1,
            ),
            Op::JumpIfTrue(4, 0),
            Op::IterLen(5, 0),
            Op::Return(5),
        ],
        6,
    );
    let body = &mut program.bodies[0];
    body.scalar = vec![false, false, false, true, true, true];
    body.scalar_types = vec![
        None,
        None,
        None,
        Some(ScalarType::Unit),
        Some(ScalarType::Bool),
        Some(ScalarType::Int),
    ];
    body.scalar_results = vec![Some(ScalarType::Unit), None, Some(ScalarType::Int), None];
    program.builtins.push(crate::vm::code::BuiltinDeclaration {
        kind: Builtin::ListPush,
        first_inout: true,
        first_read: false,
    });
    program.paths.push(Vec::new());
    program.writebacks = vec![
        Vec::new(),
        vec![crate::vm::code::Writeback {
            param: 0,
            ownership: crate::vm::code::OwnershipClass::Counted,
            source: crate::vm::code::Operand::local(0, crate::vm::code::Mode::Move),
            span: Span::new(0, 0),
            return_plan: 0,
        }],
    ];
    assert_eq!(native_regs(program.bodies[0].code[0], &program), [3, 2, 0]);
    let native = NativeProgram::compile(&program).expect("compile atomic list push");
    native
        .require_native_hot_paths(&program, BodyId(0))
        .expect("the list push and its loop branch stay native");
    for capacity in [1, 8] {
        for shared in [false, true] {
            let mut values = Vec::with_capacity(capacity);
            values.push(GuestValue::Int(3));
            let values = WzList::new(values);
            let alias = shared.then(|| values.clone());
            let mut state = native.start_region(BodyId(0)).expect("native push region");
            state.write_guest(0, GuestValue::List(values));
            state.write(2, NativeValue::Int(7));
            state.write(4, NativeValue::Bool(false));
            let mut depth = CallDepth::new(ExecutionProfile::default());
            let root = depth.admit().expect("root admission");
            let (chunk, _) = native
                .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
                .expect("native append completes");
            assert!(
                if shared {
                    matches!(chunk, NativeChunk::VmFallback)
                } else {
                    matches!(chunk, NativeChunk::Returned(NativeValue::Int(2)))
                },
                "chunk={}, pc={}, capacity={capacity}, shared={shared}",
                match &chunk {
                    NativeChunk::Returned(value) => format!("Returned({value:?})"),
                    NativeChunk::Trapped(_) => "Trapped".to_owned(),
                    NativeChunk::ResourceLimit(_) => "ResourceLimit".to_owned(),
                    NativeChunk::Yielded => "Yielded".to_owned(),
                    NativeChunk::VmFallback => "VmFallback".to_owned(),
                    NativeChunk::GuardFailed => "GuardFailed".to_owned(),
                    NativeChunk::Spawn { .. } => "Spawn".to_owned(),
                },
                state.root_pc(),
            );
            assert_eq!(state.registers[3], SLOT_UNINIT);
            let GuestValue::List(values) = state.take_owned(0).expect("updated root") else {
                panic!("push preserves the list root")
            };
            if shared {
                assert_eq!(state.root_pc(), 0);
                assert_eq!(state.read(2), Some(NativeValue::Int(7)));
                assert!(matches!(values.as_slice(), [GuestValue::Int(3)]));
            } else {
                assert!(matches!(
                    values.as_slice(),
                    [GuestValue::Int(3), GuestValue::Int(7)]
                ));
            }
            if let Some(alias) = alias {
                assert!(matches!(alias.as_slice(), [GuestValue::Int(3)]));
            }
            depth.retire(root);
        }
    }

    let mut state = native.start_region(BodyId(0)).expect("native push region");
    state.materialize_elided_allocations = false;
    state.write_guest(0, GuestValue::List(WzList::new(Vec::new())));
    let task = NativeScalarTask::new(state.task_arena());
    task.set_done(NativeValue::Int(9));
    state.write_object(2, NativeObject::ScalarTask(task));
    state.write(4, NativeValue::Bool(false));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("native task-list append completes");
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(1))));
    assert_eq!(state.registers[3], SLOT_UNINIT);
    let NativeObject::TaskList(tasks) = state.take_native_object(0).expect("native task list")
    else {
        panic!("the compact task-list representation is retained")
    };
    let tasks = tasks.into_list();
    let GuestValue::Task(task) = &tasks.as_slice()[0] else {
        panic!("the list owns the completed task")
    };
    assert!(matches!(
        &*task.borrow(),
        TaskResult::Done(GuestValue::Int(9))
    ));
    depth.retire(root);

    let mut state = native.start_region(BodyId(0)).expect("native push region");
    state.write_guest(
        0,
        GuestValue::List(WzList::new(vec![GuestValue::Float(1.5)])),
    );
    state.write(2, NativeValue::Float(2.5));
    state.write(4, NativeValue::Bool(false));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .expect("unsupported native list shape returns to the VM");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.root_pc(), 0);
    assert_eq!(state.registers[3], SLOT_UNINIT);
    assert_eq!(state.read(2), Some(NativeValue::Float(2.5)));
    let GuestValue::List(values) = state.take_owned(0).expect("fallback retains the root") else {
        panic!("fallback preserves the list root")
    };
    assert!(matches!(values.as_slice(), [GuestValue::Float(value)] if *value == 1.5));
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_components_ignore_an_unreachable_terminal_fallthrough() {
    let mut program = program(
        vec![
            Op::Int(0, 7),
            Op::NegInt(1, 0),
            Op::Return(1),
            Op::Str(2, 0),
        ],
        3,
    );
    program.strings.push("unreached".into());
    program.bodies[0].scalar[2] = false;
    program.bodies[0].scalar_types[2] = None;
    program.bodies[0].scalar_results =
        vec![Some(ScalarType::Int), Some(ScalarType::Int), None, None];
    program.bodies[0].result_ownership[3] = crate::vm::code::OwnershipClass::Counted;
    let native = NativeProgram::compile(&program).expect("compile an unreachable tail");
    let mut state = native
        .start_region(BodyId(0))
        .expect("actual computation entry");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 8)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(-7))));
    assert_eq!(state.read(2), None);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn list_push_transfers_an_owned_tree_after_an_atomic_fallback() {
    let mut program = program(
        vec![
            Op::Int(5, 3),
            Op::Call(2, Callee::Variant(EnumId(0), 0), 5, 1, 0),
            Op::Call(
                3,
                Callee::Builtin(crate::check::types::BuiltinId(0)),
                1,
                2,
                1,
            ),
            Op::JumpIfTrue(4, 2),
            Op::IterLen(5, 0),
            Op::Return(5),
        ],
        6,
    );
    let body = &mut program.bodies[0];
    body.scalar = vec![false, false, false, true, true, true];
    body.scalar_types = vec![
        None,
        None,
        None,
        Some(ScalarType::Unit),
        Some(ScalarType::Bool),
        Some(ScalarType::Int),
    ];
    body.scalar_results = vec![
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Unit),
        None,
        Some(ScalarType::Int),
        None,
    ];
    body.result_ownership[1] = crate::vm::code::OwnershipClass::Counted;
    program.enum_variant_arities = vec![vec![1, 0]];
    program.builtins.push(crate::vm::code::BuiltinDeclaration {
        kind: Builtin::ListPush,
        first_inout: true,
        first_read: false,
    });
    program.writebacks.push(vec![crate::vm::code::Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: Operand::local(0, OperandMode::Move),
        span: Span::new(0, 0),
        return_plan: 0,
    }]);
    let native = NativeProgram::compile(&program).expect("compile owned tree append");
    let mut state = native
        .start_region(BodyId(0))
        .expect("native tree construction");
    state.write_guest(0, GuestValue::List(WzList::new(vec![GuestValue::Int(9)])));
    state.write(4, NativeValue::Bool(false));
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.root_pc(), 2);
    assert!(state.owned(2));
    assert_eq!(state.object_handle(2), None);
    assert_eq!(state.registers[2 * 2 + 1], SLOT_TREE_OBJECT);
    let GuestValue::List(retained) = state.take_owned(0).expect("fallback retains list") else {
        panic!("list root")
    };
    assert!(matches!(retained.as_slice(), [GuestValue::Int(9)]));
    state.write_guest(0, GuestValue::List(WzList::new(Vec::new())));
    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 32)
        .unwrap();
    assert!(matches!(chunk, NativeChunk::Returned(NativeValue::Int(1))));
    assert_eq!(state.registers[2 * 2 + 1], SLOT_UNINIT);
    let GuestValue::List(values) = state.take_owned(0).expect("appended list") else {
        panic!("list root")
    };
    let [
        GuestValue::Enum {
            id,
            variant,
            payload,
        },
    ] = values.as_slice()
    else {
        panic!("the tree became one enum value")
    };
    assert_eq!(*id, EnumId(0));
    assert_eq!(*variant, 0);
    assert!(matches!(payload.as_slice(), [GuestValue::Int(3)]));
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn compiles_an_integer_loop() {
    let program = program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 0),
            Op::Int(2, 10),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddInt(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
    );
    let native = NativeProgram::compile(&program).expect("compile native body");
    assert!(native.supports(BodyId(0)));
    assert_eq!(native.require_native_hot_paths(&program, BodyId(0)), Ok(()));
    assert_eq!(
        native.run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(45)))
    );
}

/// `node` projects a tree field into a register last assigned an `Int`; the projection has no scalar result.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_projection_is_tagged_by_what_it_produces_not_by_its_destination() {
    let mut program = wrapped_call_result();
    let path = program.paths.len() as u32;
    program.paths.push(vec![Proj::Field(0)]);
    let node = &mut program.bodies[1];
    node.code = vec![
        Op::Call(0, Callee::Fn(FnId(0)), 1, 0, 0),
        Op::Assign(1, Operand::local(0, OperandMode::Move)),
        Op::Call(3, Callee::Struct(StructId(77)), 1, 1, 0),
        Op::Int(2, 7),
        Op::Load(2, Operand::at(Root::Local(3), path, OperandMode::Move)),
        Op::Return(2),
    ];
    node.registers = 4;
    node.scalar = vec![false; 4];
    node.scalar_types = vec![None; 4];
    node.scalar_results = vec![None, None, None, Some(ScalarType::Int), None, None];
    node.result_ownership = vec![crate::vm::code::OwnershipClass::Counted; 6];
    node.unwind = vec![0; 6];
    node.spans = vec![Span::new(0, 0); 6];
    let node = &program.bodies[1];
    assert_eq!(
        scalar_kind_at(node, &program, &register_kinds(node, &program), 4, 2),
        Some(ScalarType::Int)
    );

    let native = NativeProgram::compile(&program).expect("compile projection");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut state = native.start_region(BodyId(1)).expect("caller region");
    state.tree_arena.storage.borrow_mut().fields.reserve(4);
    state.refresh_tree_view();

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 16)
        .expect("run the projection");
    assert!(matches!(chunk, NativeChunk::VmFallback));
    assert_eq!(state.root_pc(), 5);
    assert_eq!(state.registers[2 * 2 + 1], SLOT_TREE_OBJECT);
    assert!(matches!(
        state.take_owned(2),
        Some(GuestValue::Enum { variant: 1, .. })
    ));

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn tree_proofs_stop_at_native_region_entries() {
    let mut constructed = program(
        vec![
            Op::VariantRef(0, EnumId(0), 1),
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Call(2, Callee::Struct(StructId(77)), 1, 1, 0),
            Op::Return(2),
        ],
        3,
    );
    constructed.writebacks.push(Vec::new());
    constructed.enum_variant_arities = vec![vec![1, 0]];
    let body = &constructed.bodies[0];
    let proof = |entries: &[bool]| guaranteed_tree_value(body, &constructed, entries, 2, 1);
    assert!(proof(&[true, false, false, false]));
    assert!(!proof(&[true, true, false, false]));
    assert!(!proof(&[true, false, true, false]));

    let called = wrapped_call_result();
    let native = NativeProgram::compile(&called).expect("compile wrapped call");
    let entries = &native.bodies[1].as_ref().expect("compiled caller").entries;
    assert_eq!(entries.as_slice(), [true, true, false, false]);
    assert!(!guaranteed_tree_value(
        &called.bodies[1],
        &called,
        entries,
        2,
        1
    ));
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_fused_struct_projection_continues_at_a_jump_target_after_its_shuffle() {
    for shuffle in [Shuffle::Construct, Shuffle::Unrelated, Shuffle::Absent] {
        let (program, construct) = fused_projection_before_a_jump_target(shuffle, false);
        let (native, fused, skipped) = fused_projections(&program);
        let fused = fused[construct].expect("compilation fuses the construction");
        let shuffled = shuffle != Shuffle::Absent;
        let after = construct + if shuffled { 5 } else { 4 };
        assert_eq!(fused.shuffle, shuffled.then_some(construct + 2));
        assert_eq!(fused.next, after);
        assert!(skipped[construct + 1..after].iter().all(|skipped| *skipped));

        let mut depth = CallDepth::new(ExecutionProfile::default());
        let root = depth.admit().expect("root admission");
        let mut state = native.start_region(BodyId(0)).expect("loop region");
        state.write(9, NativeValue::Int(0));
        state.write(10, NativeValue::Int(3));
        state.write(7, NativeValue::Int(0));
        let (chunk, _) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1_000)
            .expect("run the loop");
        assert!(
            matches!(chunk, NativeChunk::Returned(NativeValue::Int(42))),
            "shuffle {shuffled}"
        );
        state.retire_calls(&mut depth);
        depth.retire(root);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_struct_projection_does_not_fuse_a_shuffle_from_a_captured_slot() {
    let (program, construct) = fused_projection_before_a_jump_target(Shuffle::Unrelated, true);
    let (_, fused, _) = fused_projections(&program);
    assert!(fused[construct].is_none());
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn yields_and_resumes_an_integer_loop_at_exact_backedge_budgets() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let program = program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 0),
            Op::Int(2, 10),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddInt(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
    );
    let native = NativeProgram::compile(&program).expect("compile native body");
    let mut state = native.start(BodyId(0), &[]).expect("start native body");
    let mut yields = 0;
    loop {
        let (chunk, fuel) = native
            .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 2)
            .expect("run native chunk");
        match chunk {
            NativeChunk::Yielded => {
                yields += 1;
                assert_eq!(fuel, 0);
                assert_eq!(state.root_pc(), 3);
            }
            NativeChunk::Returned(value) => {
                assert_eq!(value, NativeValue::Int(45));
                assert_eq!(fuel, 2);
                break;
            }
            NativeChunk::Trapped(trap) => panic!("unexpected native trap: {trap:?}"),
            NativeChunk::VmFallback | NativeChunk::GuardFailed => {
                panic!("a complete scalar loop cannot fall back")
            }
            NativeChunk::ResourceLimit(limit) => panic!("unexpected limit: {limit:?}"),
            NativeChunk::Spawn { .. } => panic!("a scalar loop cannot spawn"),
        }
    }
    assert_eq!(yields, 5);

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn integer_remainder_wrap_case_agrees_with_wizzy() {
    let program = program(
        vec![Op::Int(0, i64::MIN), Op::RemIntImm(1, 0, -1), Op::Return(1)],
        2,
    );
    let native = NativeProgram::compile(&program).expect("compile native body");
    assert_eq!(
        native.run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(0)))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn power_of_two_immediate_remainders_preserve_signed_semantics() {
    for divisor in [1, -1, 2, -2, 4096, -4096, i64::MIN] {
        for value in [i64::MIN, -4097, -1, 0, 1, 4097, i64::MAX] {
            let program = program(
                vec![
                    Op::Int(0, value),
                    Op::RemIntImm(1, 0, divisor),
                    Op::Return(1),
                ],
                2,
            );
            let native = NativeProgram::compile(&program).expect("compile native body");
            assert_eq!(
                native.run_scalar(BodyId(0), &[]),
                Ok(NativeOutcome::Returned(NativeValue::Int(
                    value.wrapping_rem(divisor)
                )))
            );
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn rejects_an_invalid_resume_pc() {
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let program = program(vec![Op::Int(0, 1), Op::Return(0)], 1);
    let native = NativeProgram::compile(&program).expect("compile native body");
    let mut state = native.start(BodyId(0), &[]).expect("start native body");
    state.pc = 99;
    match native.run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1) {
        Err(error) => {
            assert_eq!(error, "body 0 resumed at invalid native instruction 99");
        }
        Ok(_) => panic!("an invalid native PC must not run"),
    }

    state.retire_calls(&mut depth);
    depth.retire(root);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn reports_the_exact_overflow_site() {
    let program = program(
        vec![Op::Int(0, i64::MAX), Op::AddIntImm(0, 0, 1), Op::Return(0)],
        1,
    );
    let native = NativeProgram::compile(&program).expect("compile native body");
    assert_eq!(
        native.run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Trapped(NativeTrap {
            body: BodyId(0),
            pc: 1,
            kind: NativeTrapKind::AddOverflow,
        }))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_64_bit_negation_or_signed_quotient_stays_on_the_vm() {
    let wide = |code: Vec<Op>, numeric: Numeric| {
        let stored = ScalarType::of(numeric.kind).expect("a slot representation");
        let len = code.len();
        let mut program = program(code, 3);
        program.bodies[0].scalar_types = vec![Some(stored); 3];
        program.bodies[0].scalar_results = vec![Some(stored); len];
        program.bodies[0].result_scalar = Some(stored);
        NativeProgram::compile(&program).expect("compile native body")
    };
    for kind in [IntKind::I64, IntKind::U64] {
        let numeric = Numeric {
            op: NumOp::Neg,
            kind: NumKind::Int(kind),
        };
        let native = wide(
            vec![
                Op::Int(0, i64::MIN),
                Op::NumericUnary(1, 0, numeric),
                Op::Return(1),
            ],
            numeric,
        );
        assert!(!native.supports(BodyId(0)));
    }
    let binary = |op, left, right| {
        let numeric = Numeric {
            op,
            kind: NumKind::Int(IntKind::I64),
        };
        wide(
            vec![
                Op::Int(0, left),
                Op::Int(1, right),
                Op::Numeric(2, 0, 1, numeric),
                Op::Return(2),
            ],
            numeric,
        )
    };
    assert!(!binary(NumOp::Div, i64::MIN, -1).supports(BodyId(0)));
    assert_eq!(
        binary(NumOp::Rem, i64::MIN, -1).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(0)))
    );
}

#[test]
fn a_guarded_return_reads_one_register_file() {
    let local = |reg| Place {
        root: Root::Local(reg),
        path: 0,
    };
    let copied = |reg| Operand::local(reg, OperandMode::Copy);
    for code in [
        vec![
            Op::Int(0, 1),
            Op::Int(1, 2),
            Op::Store(local(0), copied(1)),
            Op::Return(0),
        ],
        vec![
            Op::Int(1, 1),
            Op::Store(local(0), copied(1)),
            Op::Int(0, 2),
            Op::Load(1, copied(0)),
            Op::Return(1),
        ],
    ] {
        let program = program(code, 2);
        let returns = direct_guarded_returns(&program.bodies[0], &program, &[], &[]);
        assert!(matches!(
            returns.as_slice(),
            [DirectGuardedReturn {
                result: DirectConstant::Scalar(NativeValue::Int(2)),
                ..
            }]
        ));
    }
}
