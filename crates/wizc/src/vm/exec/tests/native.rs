use super::*;

#[cfg(not(target_family = "wasm"))]
fn step_checked_iterator(vm: &mut Vm<'_>, pc: usize) -> crate::memory::RuntimeCounters {
    let frame = vm.frames.last_mut().unwrap();
    assert!(frame.native.is_none());
    frame.pc = pc;
    frame.native_suppressed_pc = Some(pc);
    crate::memory::reset_runtime_counters();
    vm.fuel = 1;
    assert!(vm.step_instruction().unwrap().is_none());
    assert_eq!(vm.frames.last().unwrap().pc, pc + 1);
    let counters = crate::memory::runtime_counters();
    crate::memory::stop_runtime_counters();
    counters
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_readonly_iteration_preserves_absolute_borrows_and_current_mutations() {
    use crate::interp::value::{NativeIntList, ValueProjection};
    use crate::native::NativeObject;
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "../../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
            )
            .to_owned(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let root = program.fns[checked.main_fn().unwrap().0 as usize];
    let body = BodyId(
        program
            .bodies
            .iter()
            .position(|body| body.name == "distinct")
            .unwrap() as u32,
    );
    let info = program.body(body);
    let (len_pc, len_dst, len_src) = info
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::IterLen(dst, src) => Some((pc, dst, src)),
            _ => None,
        })
        .unwrap();
    let (copy_pc, copy_dst, copy_src, at) = info
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
                at,
            ) => Some((pc, dst, src, at)),
            _ => None,
        })
        .unwrap();
    assert_eq!(len_src, copy_src);
    let src = copy_src;
    let chain = (0..info.registers)
        .find(|reg| ![src, len_dst, copy_dst, at].contains(reg))
        .unwrap();
    let site = Site {
        module: info.module,
        span: info.span,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
    vm.push_frame(
        root,
        Vec::new(),
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    vm.push_frame(
        body,
        vec![Value::List(WzList::new(Vec::new()))],
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: vm.frames[0].base,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    let base = vm.frames[1].base;
    let outer = vm.frames[0].base;
    assert!(base > 0 && outer + 1 < base);
    for borrowed in [false, true] {
        let owner = if borrowed { outer } else { base + src as usize };
        vm.regs[owner] = Slot::Native(NativeObject::IntList(
            NativeIntList::from_list(WzList::new(vec![
                Value::Int(11),
                Value::Int(22),
                Value::Int(33),
            ]))
            .unwrap(),
        ));
        if borrowed {
            vm.regs[outer + 1] = Slot::Borrowed(owner);
            vm.regs[base + chain as usize] = Slot::Borrowed(outer + 1);
            vm.regs[base + src as usize] = Slot::Borrowed(base + chain as usize);
        }
        let counts = step_checked_iterator(&mut vm, len_pc);
        assert_eq!(vm.read_int(base, len_dst), 3);
        assert_eq!(
            (counts.cow_clones, counts.retains, counts.allocations),
            (0, 0, 0)
        );
        vm.set_int(base, at, 2);
        let counts = step_checked_iterator(&mut vm, copy_pc);
        assert_eq!(vm.read_int(base, copy_dst), 33);
        assert_eq!(
            (counts.cow_clones, counts.retains, counts.allocations),
            (0, 0, 0)
        );
        assert!(
            matches!(&vm.regs[owner], Slot::Native(NativeObject::IntList(list)) if list.values() == [11, 22, 33])
        );
        if borrowed {
            assert!(matches!(vm.regs[outer + 1], Slot::Borrowed(value) if value == owner));
            assert!(
                matches!(vm.regs[base + chain as usize], Slot::Borrowed(value) if value == outer + 1)
            );
            assert!(
                matches!(vm.regs[base + src as usize], Slot::Borrowed(value) if value == base + chain as usize)
            );
        }
        vm.regs[owner] = Slot::Native(NativeObject::IntList(NativeIntList::new()));
        let counts = step_checked_iterator(&mut vm, len_pc);
        assert_eq!(vm.read_int(base, len_dst), 0);
        assert_eq!(
            (counts.cow_clones, counts.retains, counts.allocations),
            (0, 0, 0)
        );
    }
    for shared in [false, true] {
        let mut list = NativeIntList::from_list(WzList::new(vec![
            Value::Int(11),
            Value::Int(22),
            Value::Int(33),
        ]))
        .unwrap();
        crate::memory::reset_runtime_counters();
        assert!(list.write(2, 99));
        assert_eq!(crate::memory::runtime_counters().cow_clones, 0);
        crate::memory::stop_runtime_counters();
        let alias = shared.then(|| list.clone());
        vm.regs[base + src as usize] = Slot::Native(NativeObject::IntList(list));
        vm.set_int(base, at, 2);
        let counts = step_checked_iterator(&mut vm, copy_pc);
        let read = vm.read_int(base, copy_dst);
        assert_eq!(read, 99);
        assert_eq!(
            (counts.cow_clones, counts.retains, counts.allocations),
            (0, 0, 0)
        );
        crate::memory::reset_runtime_counters();
        let Slot::Native(NativeObject::IntList(list)) = &mut vm.regs[base + src as usize] else {
            unreachable!()
        };
        assert!(list.write(2, 123));
        assert_eq!(
            crate::memory::runtime_counters().cow_clones,
            u64::from(shared)
        );
        crate::memory::stop_runtime_counters();
        assert_eq!(list.values(), [11, 22, 123]);
        assert_eq!(read, 99);
        if let Some(alias) = alias {
            assert_eq!(alias.values(), [11, 22, 99]);
            assert!(matches!(
                alias.into_list().as_slice(),
                [Value::Int(11), Value::Int(22), Value::Int(99)]
            ));
        }
        let counts = step_checked_iterator(&mut vm, copy_pc);
        assert_eq!(vm.read_int(base, copy_dst), 123);
        assert_eq!(
            (counts.cow_clones, counts.retains, counts.allocations),
            (0, 0, 0)
        );
    }
    vm.regs[outer] = Slot::Native(NativeObject::Guest(Value::Tuple(Heap::new(vec![
        Value::List(WzList::new(vec![
            Value::Int(41),
            Value::Int(42),
            Value::Int(43),
        ])),
    ]))));
    vm.regs[base + src as usize] = Slot::BorrowedPlace {
        owner: outer,
        path: vec![ValueProjection::Field(0)],
    };
    let counts = step_checked_iterator(&mut vm, len_pc);
    assert_eq!(vm.read_int(base, len_dst), 3);
    assert_eq!(counts.cow_clones, 0);
    assert!(counts.retains > 0);
    vm.set_int(base, at, 2);
    let counts = step_checked_iterator(&mut vm, copy_pc);
    assert_eq!(vm.read_int(base, copy_dst), 43);
    assert_eq!(counts.cow_clones, 0);
    assert!(counts.retains > 0);
    assert!(
        matches!(&vm.regs[base + src as usize], Slot::BorrowedPlace { owner, path } if *owner == outer && matches!(path.as_slice(), [ValueProjection::Field(0)]))
    );
    assert!(matches!(
        vm.regs[outer],
        Slot::Native(NativeObject::Guest(Value::Tuple(_)))
    ));
    drop(vm);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_readonly_iteration_keeps_out_of_frame_import_probe_separate() {
    use crate::interp::value::NativeIntList;
    use crate::native::NativeObject;
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "../../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
            )
            .to_owned(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let root = program.fns[checked.main_fn().unwrap().0 as usize];
    let body = BodyId(
        program
            .bodies
            .iter()
            .position(|body| body.name == "distinct")
            .unwrap() as u32,
    );
    let site = Site {
        module: program.body(body).module,
        span: program.body(body).span,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
    vm.push_frame(
        root,
        Vec::new(),
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    vm.push_frame(
        body,
        vec![Value::List(WzList::new(Vec::new()))],
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: vm.frames[0].base,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    let outer = vm.frames[0].base;
    let base = vm.frames[1].base;
    assert!(base > 0 && outer < base);
    vm.regs[outer] = Slot::Native(NativeObject::IntList(
        NativeIntList::from_list(WzList::new(vec![Value::Int(11), Value::Int(22)])).unwrap(),
    ));
    vm.regs[base] = Slot::Borrowed(outer);
    crate::memory::reset_runtime_counters();
    vm.import_native(1);
    let counts = crate::memory::runtime_counters();
    crate::memory::stop_runtime_counters();
    assert_eq!(
        (counts.cow_clones, counts.retains, counts.allocations),
        (1, 1, 1)
    );
    assert!(!vm.frames[1].native.as_ref().unwrap().borrowed(0));
    assert!(!vm.frames[1].native.as_ref().unwrap().owned(0));
    assert!(matches!(vm.regs[base], Slot::Borrowed(owner) if owner == outer));
    assert!(
        matches!(&vm.regs[outer], Slot::Native(NativeObject::IntList(list)) if list.values() == [11, 22])
    );
    vm.export_native(1);
    assert!(matches!(vm.regs[base], Slot::Borrowed(owner) if owner == outer));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_readonly_iteration_keeps_consuming_materialization_and_holes() {
    use crate::interp::value::NativeIntList;
    use crate::native::NativeObject;
    use crate::vm::code::{OwnershipClass, ScalarType};
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "../../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
            )
            .to_owned(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = crate::vm::compile(&checked, &units).unwrap();
    let root = program.fns[checked.main_fn().unwrap().0 as usize];
    let info = &mut program.bodies[root.0 as usize];
    info.code = vec![
        Op::Int(0, 11),
        Op::Int(1, 22),
        Op::Int(2, 33),
        Op::List(3, 0, 3),
        Op::Int(4, 1),
        Op::IterElem(5, Operand::local(3, OperandMode::Move), 4),
        Op::Release(3),
        Op::Unit(6),
        Op::Return(6),
    ];
    info.registers = 7;
    info.scalar = vec![true, true, true, false, true, true, true];
    info.scalar_types = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Unit),
    ];
    info.scalar_results = vec![
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Int),
        Some(ScalarType::Int),
        None,
        Some(ScalarType::Unit),
        None,
    ];
    info.result_ownership = vec![OwnershipClass::None; info.code.len()];
    info.result_ownership[3] = OwnershipClass::Counted;
    info.unwind = vec![0; info.code.len()];
    info.spans = vec![info.span; info.code.len()];
    info.reuse_capacity = 0;
    info.cells.clear();
    info.failure_metadata = None;
    let mut metadata = super::super::super::code::FailureMetadata {
        instructions: vec![Vec::new(); program.body(root).code.len()],
        ..Default::default()
    };
    metadata.complete(&program, program.body(root));
    program.bodies[root.0 as usize].failure_metadata = Some(metadata);
    crate::vm::verify::verify(&program).unwrap();
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let (pc, dst, src, at) = (5, 5, 3, 4);
    let site = Site {
        module: program.body(root).module,
        span: program.body(root).span,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
    for _ in 0..2 {
        vm.push_frame(
            root,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .unwrap();
    }
    let base = vm.frames[1].base;
    assert!(base > 0);
    for shared in [false, true] {
        let list = NativeIntList::from_list(WzList::new(vec![
            Value::Int(11),
            Value::Int(22),
            Value::Int(33),
        ]))
        .unwrap();
        let alias = shared.then(|| list.clone());
        vm.regs[base + src as usize] = Slot::Native(NativeObject::IntList(list));
        vm.set_int(base, at, 1);
        let counts = step_checked_iterator(&mut vm, pc);
        assert_eq!(vm.read_int(base, dst), 22);
        assert_eq!(counts.cow_clones, u64::from(shared));
        assert_eq!(counts.allocations, u64::from(shared));
        assert_eq!(counts.retains, 0);
        assert!(
            matches!(&vm.regs[base + src as usize], Slot::Direct(Value::List(list)) if matches!(list.as_slice(), [Value::Int(11), Value::Unit, Value::Int(33)]))
        );
        if let Some(alias) = alias {
            assert_eq!(alias.values(), [11, 22, 33]);
            assert!(matches!(
                alias.into_list().as_slice(),
                [Value::Int(11), Value::Int(22), Value::Int(33)]
            ));
        }
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_readonly_iteration_attributes_actual_fallback_operands() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!(
                "../../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
            )
            .to_owned(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let root = program.fns[checked.main_fn().unwrap().0 as usize];
    let distinct = BodyId(
        program
            .bodies
            .iter()
            .position(|body| body.name == "distinct")
            .unwrap() as u32,
    );
    assert!(
        !program
            .body(distinct)
            .code
            .iter()
            .any(|op| matches!(op, Op::IterAdvance(..)))
    );
    let site = Site {
        module: program.body(root).module,
        span: program.body(root).span,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
    vm.push_frame(
        root,
        Vec::new(),
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    crate::memory::reset_runtime_counters();
    let mut copies = Vec::new();
    let mut lengths = Vec::new();
    let mut complete = false;
    for _ in 0..50000 {
        let frame = vm.frames.last().unwrap();
        let (body, base, pc) = (frame.body, frame.base, frame.pc);
        let operand = match program.body(body).code.get(pc) {
            Some(Op::IterLen(dst, src)) => Some(("len", *dst, *src, None)),
            Some(Op::IterElem(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(src),
                            path: 0,
                        },
                    mode: OperandMode::Copy,
                },
                at,
            )) => Some(("copy", *dst, *src, Some(*at))),
            _ => None,
        };
        if body == distinct
            && frame.native.is_none()
            && let Some((operation, dst, src, at)) = operand
        {
            assert!(!native.supports_region(body, pc) || frame.native_suppressed_pc == Some(pc));
            assert!(base > 0);
            let Slot::Native(crate::native::NativeObject::IntList(list)) =
                vm.resolved_slot(base + src as usize)
            else {
                panic!("native fallback retains its actual IntList owner");
            };
            assert_eq!(list.values(), &(0..32).collect::<Vec<_>>());
            let expected = at.map_or(32, |at| vm.read_int(base, at));
            crate::memory::reset_runtime_counters();
            vm.fuel = 1;
            vm.step_instruction().unwrap();
            let counters = crate::memory::runtime_counters();
            assert_eq!(vm.frames.last().unwrap().pc, pc + 1);
            assert_eq!(vm.read_int(base, dst), expected);
            assert!(
                matches!(vm.resolved_slot(base + src as usize), Slot::Native(crate::native::NativeObject::IntList(list)) if list.values() == (0..32).collect::<Vec<_>>())
            );
            if operation == "len" {
                lengths.push(counters);
            } else {
                copies.push(counters);
            }
        } else {
            vm.fuel = 1;
            vm.step_instruction().unwrap();
            if vm.frames.is_empty() {
                complete = true;
                break;
            }
        }
    }
    assert!(complete);
    assert_eq!(lengths.len(), 1);
    assert_eq!(copies.len(), 32);
    drop(vm);
    crate::memory::stop_runtime_counters();
    assert_eq!(stdout, b"32\n");
    assert!(stderr.is_empty());
    for counters in lengths.into_iter().chain(copies) {
        assert_eq!(
            (counters.cow_clones, counters.retains, counters.allocations),
            (0, 0, 0),
            "{counters:?}"
        );
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_projection_fallback_materializes_the_actual_owner_without_copying() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let root = program.fns[checked.main_fn().unwrap().0 as usize];
    let info = program.body(root);
    let (pc, source, _path, dst) = info
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Load(
                dst,
                Operand {
                    place:
                        Place {
                            root: Root::Local(source),
                            path,
                        },
                    mode: OperandMode::Copy,
                },
            ) if path != 0 => Some((pc, source, path, dst)),
            _ => None,
        })
        .unwrap();
    let site = Site {
        module: info.module,
        span: info.spans[pc],
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
    vm.push_frame(
        root,
        Vec::new(),
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    let mut reached = false;
    let predecessor = pc.checked_sub(1).expect("the Copy follows owner seating");
    assert!(matches!(
        info.code[predecessor],
        Op::Store(
            Place { root: Root::Local(owner), path: 0 },
            Operand { place: Place { root: Root::Local(_), path: 0 }, mode: OperandMode::Move }
        ) if owner == source
    ));
    for _ in 0..2000 {
        if vm.frames.len() == 1 && vm.frames[0].pc == predecessor && vm.frames[0].native.is_none() {
            vm.frames[0].native_suppressed_pc = Some(predecessor);
        }
        if let Some(state) = &vm.frames.last().unwrap().native
            && state.current() == (root, pc as u32)
        {
            let frame = vm.frames.len() - 1;
            vm.export_native(frame);
        }
        if vm.frames.len() == 1 && vm.frames[0].pc == pc && vm.frames[0].native.is_none() {
            reached = true;
            break;
        }
        vm.fuel = 1;
        vm.step_instruction().unwrap();
        assert!(!vm.frames.is_empty());
    }
    assert!(
        reached,
        "staged native execution reaches the unchanged collection Copy projection"
    );
    let base = vm.frames[0].base;
    assert!(matches!(
        vm.regs[base + source as usize],
        Slot::Native(crate::native::NativeObject::Guest(Value::Struct { .. }))
    ));
    crate::memory::reset_runtime_counters();
    vm.frames[0].native_suppressed_pc = Some(pc);
    assert!(vm.step_instruction().unwrap().is_none());
    assert_eq!(vm.frames[0].pc, pc + 1);
    let counters = crate::memory::runtime_counters();
    assert_eq!(
        counters.retains, 1,
        "only the selected List Copy retains its backing"
    );
    assert_eq!(counters.cow_clones, 0);
    assert!(
        matches!(&vm.regs[base + dst as usize], Slot::Direct(Value::List(items)) if items.len() == 64)
    );
    assert!(matches!(
        &vm.regs[base + source as usize],
        Slot::Direct(Value::Struct { .. })
    ));
    drop(vm);
    crate::memory::stop_runtime_counters();
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_projection_preserves_borrowed_paths_and_opaque_owners() {
    use crate::interp::value::ValueProjection;
    let modules = project::with_prelude(vec![project::analyze_source("main", "main.wzi", include_str!("../../../../tests/fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi").to_string()).unwrap()]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = crate::vm::compile(&checked, &units).unwrap();
    let field = program.paths.len() as u32;
    program.paths.push(vec![Proj::Field(0)]);
    let index = program.paths.len() as u32;
    program.paths.push(vec![Proj::Index(4)]);
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let root = BodyId(
        program
            .bodies
            .iter()
            .position(|body| body.name == "build")
            .unwrap() as u32,
    );
    let info = program.body(root);
    let site = Site {
        module: info.module,
        span: info.span,
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new_native(&program, &checked, &mut driver, &native).unwrap();
    vm.push_frame(
        root,
        vec![Value::Int(64)],
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: false,
            cache_const: None,
        },
        site,
        CallAdmission::Guest,
    )
    .unwrap();
    let base = vm.frames[0].base;
    vm.regs[base] = Slot::Native(crate::native::NativeObject::Guest(Value::Tuple(Heap::new(
        vec![Value::Tuple(Heap::new(vec![Value::List(WzList::new(
            vec![Value::Int(7), Value::Int(8)],
        ))]))],
    ))));
    vm.regs[base + 1] = Slot::Borrowed(base);
    vm.regs[base + 2] = Slot::Borrowed(base + 1);
    vm.regs[base + 3] = Slot::BorrowedPlace {
        owner: base + 2,
        path: vec![ValueProjection::Field(0)],
    };
    vm.regs[base + 4] = Slot::Int(0);
    vm.regs[base + 5] = Slot::Int(9);
    crate::memory::reset_runtime_counters();
    assert!(
        vm.resolve_projection_slot(base + 2, &[], &[], base, site)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(vm.regs[base], Slot::Native(_)));
    assert!(matches!(
        vm.resolve_projection_slot(base + 3, &[], &[], base, site)
            .unwrap()
            .as_slice(),
        [ValueProjection::Field(0)]
    ));
    assert!(matches!(vm.regs[base], Slot::Direct(Value::Tuple(_))));
    assert_eq!(crate::memory::runtime_counters().retains, 0);
    assert!(matches!(
        vm.resolve_projection_slot(base + 3, &[], &[Proj::Field(0), Proj::Index(4)], base, site)
            .unwrap()
            .as_slice(),
        [
            ValueProjection::Field(0),
            ValueProjection::Field(0),
            ValueProjection::Index(0)
        ]
    ));
    let failure = vm
        .resolve_projection_slot(base + 3, &[], &[Proj::Field(0), Proj::Index(5)], base, site)
        .err()
        .unwrap();
    assert!(
        failure
            .message
            .contains("index 9 is out of bounds (length 2)")
    );
    assert!(matches!(vm.regs[base + 1], Slot::Borrowed(owner) if owner == base));
    assert!(matches!(vm.regs[base + 2], Slot::Borrowed(owner) if owner == base + 1));
    vm.borrow_place(base, 6, 3, field, site).unwrap();
    assert!(
        matches!(&vm.regs[base + 6], Slot::BorrowedPlace { owner, path } if *owner == base && matches!(path.as_slice(), [ValueProjection::Field(0), ValueProjection::Field(0)]))
    );
    assert!(
        matches!(vm.read_borrowed_place(base, &[ValueProjection::Field(0), ValueProjection::Field(0)]), Value::List(items) if items.len() == 2)
    );
    vm.regs[base + 1] = Slot::Native(crate::native::NativeObject::Guest(Value::List(
        WzList::new(vec![Value::Int(7), Value::Int(8)]),
    )));
    for at in [2, 3, 6] {
        vm.regs[base + at] = Slot::Uninit;
    }
    vm.regs[base] = Slot::Int(64);
    vm.borrow_place(base, 6, 1, index, site).unwrap();
    assert!(
        matches!(&vm.regs[base + 6], Slot::BorrowedPlace { owner, path } if *owner == base + 1 && matches!(path.as_slice(), [ValueProjection::Index(0)]))
    );
    assert!(
        matches!(&vm.regs[base + 1], Slot::Direct(value) if crate::native::NativeState::can_own(value))
    );
    vm.import_native(0);
    assert!(!vm.frames[0].native.as_ref().unwrap().owned(1));
    assert!(matches!(vm.regs[base + 1], Slot::Direct(Value::List(_))));
    vm.export_native(0);
    assert!(matches!(
        vm.read_borrowed_place(base + 1, &[ValueProjection::Index(0)]),
        Value::Int(7)
    ));
    drop(vm);
    crate::memory::stop_runtime_counters();
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_map_projection_preserves_real_aliases_and_failed_temporaries() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../../../../benchmarks/memory/list_map_churn.wzi").to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut program = crate::vm::compile(&checked, &units).unwrap();
    let key = program.paths.len() as u32;
    program.paths.push(vec![Proj::Key(1)]);
    let failed = program.paths.len() as u32;
    program
        .paths
        .push(vec![Proj::Key(1), Proj::Field(0), Proj::Index(2)]);
    let native = crate::native::NativeProgram::compile(&program).unwrap();
    let root = program.fns[checked.main_fn().unwrap().0 as usize];
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
    let site = Site {
        module: program.bodies[0].module,
        span: program.bodies[0].span,
    };
    vm.regs.extend([Slot::Uninit, Slot::Int(7), Slot::Int(9)]);
    for shared in [false, true] {
        crate::memory::reset_runtime_counters();
        let initial_live = crate::memory::runtime_counters().live;
        let mut staged = Vm::new_native(&program, &checked, &mut vm.driver, &native).unwrap();
        staged
            .push_frame(
                root,
                Vec::new(),
                Vec::new(),
                Ret {
                    dst: 0,
                    caller_base: usize::MAX,
                    writebacks: 0,
                    named: false,
                    cache_const: None,
                },
                site,
                CallAdmission::Guest,
            )
            .unwrap();
        let mut selected = None;
        for _ in 0..10000 {
            staged.fuel = 1;
            staged.step_instruction().unwrap();
            assert!(!staged.frames.is_empty());
            if staged.frames.last().unwrap().native.is_some() {
                let frame = staged.frames.len() - 1;
                staged.export_native(frame);
            }
            for slot in &mut staged.regs {
                if let Slot::Native(map @ crate::native::NativeObject::IntMap(_)) = slot {
                    let Value::Map(probe) = map.clone().into_value() else {
                        unreachable!()
                    };
                    let ready = matches!(
                        probe.get(&MapKey::of(&Value::Int(7)).unwrap()),
                        Some(Value::Int(7))
                    );
                    drop(probe);
                    if ready {
                        let Slot::Native(map) = std::mem::replace(slot, Slot::Uninit) else {
                            unreachable!()
                        };
                        selected = Some(map);
                        break;
                    }
                }
            }
            if selected.is_some() {
                break;
            }
        }
        let map = selected.expect("native execution did not export its populated compact map");
        assert!(matches!(map, crate::native::NativeObject::IntMap(_)));
        drop(staged);
        let alias = shared.then(|| map.clone());
        vm.regs[0] = Slot::Native(map);
        let before = crate::memory::runtime_counters();
        let found = vm.project_slot(0, key, 0, site, false).unwrap();
        assert!(
            matches!(&found, Value::Enum { variant: 0, payload, .. } if matches!(payload[0], Value::Int(7)))
        );
        let after = crate::memory::runtime_counters();
        assert_eq!(after.retains - before.retains, 0);
        assert_eq!(after.cow_clones - before.cow_clones, u64::from(shared));
        drop(found);
        vm.regs[1] = Slot::Int(8);
        let before = crate::memory::runtime_counters();
        let missing = vm.project_slot(0, key, 0, site, false).unwrap();
        assert!(matches!(&missing, Value::Enum { variant: 1, .. }));
        assert_eq!(
            crate::memory::runtime_counters().retains - before.retains,
            0
        );
        assert_eq!(
            crate::memory::runtime_counters().cow_clones,
            after.cow_clones
        );
        drop(missing);
        if let Some(alias) = alias {
            assert!(matches!(alias, crate::native::NativeObject::IntMap(_)));
            let Slot::Direct(Value::Map(map)) = &mut vm.regs[0] else {
                unreachable!()
            };
            map.make_mut()
                .insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(43));
            let Value::Map(alias) = alias.into_value() else {
                unreachable!()
            };
            assert!(matches!(
                alias.get(&MapKey::of(&Value::Int(7)).unwrap()),
                Some(Value::Int(7))
            ));
            assert!(matches!(
                map.get(&MapKey::of(&Value::Int(7)).unwrap()),
                Some(Value::Int(43))
            ));
            drop(alias);
        }
        vm.regs[0] = Slot::Uninit;
        let retired = crate::memory::runtime_counters();
        assert_eq!(retired.allocations, retired.logical_frees);
        assert_eq!(retired.live, initial_live);
        vm.regs[1] = Slot::Int(7);
        crate::memory::stop_runtime_counters();
    }
    for shared in [false, true] {
        let mut map = WzMap::default();
        map.insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(42));
        let map = Heap::new(map);
        let identity = &*map as *const WzMap;
        let alias = shared.then(|| map.clone());
        vm.regs[0] = Slot::Native(crate::native::NativeObject::Guest(Value::Map(map)));
        crate::memory::reset_runtime_counters();
        let found = vm.project_slot(0, key, 0, site, false).unwrap();
        assert!(
            matches!(found, Value::Enum { variant: 0, ref payload, .. } if matches!(payload[0], Value::Int(42)))
        );
        drop(found);
        vm.regs[1] = Slot::Int(8);
        let missing = vm.project_slot(0, key, 0, site, false).unwrap();
        assert!(matches!(missing, Value::Enum { variant: 1, .. }));
        drop(missing);
        let counters = crate::memory::runtime_counters();
        assert_eq!(counters.retains, 0);
        assert_eq!(counters.cow_clones, 0);
        assert_eq!(counters.allocations, counters.logical_frees);
        assert!(
            matches!(&vm.regs[0], Slot::Direct(Value::Map(map)) if std::ptr::eq(&**map, identity))
        );
        if let Some(alias) = alias {
            vm.regs[1] = Slot::Int(7);
            let Slot::Direct(Value::Map(map)) = &mut vm.regs[0] else {
                unreachable!()
            };
            map.make_mut()
                .insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(43));
            assert!(matches!(
                alias.get(&MapKey::of(&Value::Int(7)).unwrap()),
                Some(Value::Int(42))
            ));
            assert_eq!(crate::memory::runtime_counters().cow_clones, 1);
        }
        vm.regs[1] = Slot::Int(7);
    }
    let mut map = WzMap::default();
    map.insert(
        MapKey::of(&Value::Int(7)).unwrap(),
        Value::List(WzList::new(vec![Value::Int(42)])),
    );
    vm.regs[0] = Slot::Native(crate::native::NativeObject::Guest(Value::Map(Heap::new(
        map,
    ))));
    crate::memory::reset_runtime_counters();
    let failure = vm.project_slot(0, failed, 0, site, false).unwrap_err();
    assert!(
        failure
            .message
            .contains("index 9 is out of bounds (length 1)")
    );
    let counters = crate::memory::runtime_counters();
    assert_eq!(
        counters.retains, 1,
        "only the selected List payload is copied"
    );
    assert_eq!(counters.cow_clones, 0);
    assert_eq!(counters.allocations, counters.logical_frees);
    assert!(
        matches!(&vm.regs[0], Slot::Direct(Value::Map(map)) if matches!(map.get(&MapKey::of(&Value::Int(7)).unwrap()), Some(Value::List(items)) if matches!(items[0], Value::Int(42))))
    );
    drop(vm);
    crate::memory::stop_runtime_counters();
}

/// The native path is entered per region, and an aggregate register is
/// opaque to it, so a root that is copied, forwarded, stored in a struct
/// and read back out is the case that would break if the fallback lost it.
#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_execution_carries_the_root_capability() {
    let source = include_str!(
        "../../../../tests/fixtures/embedded/programs/capabilities/native_execution_carries_the_root_capability-01.wzi"
    );
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "fixture must check"
    );
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let native = crate::native::NativeProgram::compile(&program).expect("native program");
    let entry = checked.main_entry().expect("a capability entry");
    let launch = crate::authority::Launch::unflagged(&checked);

    let mut outputs = Vec::new();
    for use_native in [false, true] {
        let mut out = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut out,
            &mut stderr,
        );
        let args = crate::interp::entry_args(&checked, entry, &launch);
        let result = {
            let mut vm = if use_native {
                Vm::new_native(&program, &checked, &mut driver, &native)
                    .expect("native program matches its bytecode")
            } else {
                Vm::new(&program, &checked, &mut driver).expect("program matches its check")
            };
            vm.call_named_fn_with(entry.function, args)
        };
        assert!(result.is_ok(), "native = {use_native}");
        drop(driver);
        outputs.push(String::from_utf8(out).expect("guest stdout is UTF-8"));
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[0], "3\n");
}
