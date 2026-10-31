use super::*;
use crate::interp::ModuleUnit;
use crate::project;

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
                "../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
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
                "../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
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
                "../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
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
    let mut metadata = super::super::code::FailureMetadata {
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
                "../../../tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi"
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

#[test]
fn fresh_terminal_projections_transfer_their_result_without_a_retain() {
    let modules = project::with_prelude(vec![project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi").to_string(),
        ).unwrap()]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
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
    let base = vm.regs.len();
    vm.regs.extend([
        Slot::Int(7),
        Slot::Int(8),
        Slot::Int(0),
        Slot::Int(9),
        Slot::Direct(Value::Struct {
            id: checked.world.range,
            fields: Heap::new(vec![Value::Int(0), Value::Int(1), Value::Bool(false)]),
        }),
    ]);
    let mut map = WzMap::default();
    map.insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(42));
    let map = Value::Map(Heap::new(map));
    for (key, variant) in [(0, 0), (1, 1)] {
        crate::memory::reset_runtime_counters();
        let result = vm
            .project_ref(&map, &[Proj::Key(key)], base, site, false)
            .unwrap();
        assert_eq!(crate::memory::runtime_counters().retains, 0);
        assert!(matches!(result, Value::Enum { variant: actual, .. } if actual == variant));
    }
    assert!(
        matches!(&map, Value::Map(map) if matches!(map.get(&MapKey::of(&Value::Int(7)).unwrap()), Some(Value::Int(42))))
    );

    let list = Value::List(WzList::new(vec![Value::Int(42), Value::Int(43)]));
    let alias = list.clone();
    crate::memory::reset_runtime_counters();
    let sliced = vm
        .project_ref(&list, &[Proj::Slice(4)], base, site, false)
        .unwrap();
    assert_eq!(crate::memory::runtime_counters().retains, 2);
    assert!(
        matches!(&sliced, Value::List(items) if items.len() == 1 && matches!(items[0], Value::Int(42)))
    );
    assert!(values_equal(&list, &alias));
    drop(sliced);
    crate::memory::reset_runtime_counters();
    let selected = vm
        .project_ref(&list, &[Proj::Slice(4), Proj::Index(2)], base, site, false)
        .unwrap();
    assert!(matches!(selected, Value::Int(42)));
    assert_eq!(crate::memory::runtime_counters().retains, 2);
    let before = crate::memory::runtime_counters();
    assert!(
        vm.project_ref(&list, &[Proj::Slice(4), Proj::Index(3)], base, site, false)
            .is_err()
    );
    let after = crate::memory::runtime_counters();
    assert_eq!(after.retains - before.retains, 2);
    assert_eq!(
        after.allocations - before.allocations,
        after.logical_frees - before.logical_frees
    );
    assert!(values_equal(&list, &alias));

    let mut map = WzMap::default();
    map.insert(MapKey::of(&Value::Int(7)).unwrap(), list);
    let map = Value::Map(Heap::new(map));
    crate::memory::reset_runtime_counters();
    let result = vm
        .project_ref(
            &map,
            &[Proj::Key(0), Proj::Field(0), Proj::Index(2)],
            base,
            site,
            false,
        )
        .unwrap();
    assert!(matches!(result, Value::Int(42)));
    assert_eq!(crate::memory::runtime_counters().retains, 1);
    let before = crate::memory::runtime_counters();
    let failed = vm.project_ref(
        &map,
        &[Proj::Key(0), Proj::Field(0), Proj::Index(3)],
        base,
        site,
        false,
    );
    assert!(failed.is_err());
    let after = crate::memory::runtime_counters();
    assert_eq!(after.retains - before.retains, 1);
    assert_eq!(
        after.allocations - before.allocations,
        after.logical_frees - before.logical_frees
    );
    assert!(
        matches!(&map, Value::Map(map) if values_equal(map.get(&MapKey::of(&Value::Int(7)).unwrap()).unwrap(), &alias))
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn native_projection_fallback_materializes_the_actual_owner_without_copying() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi"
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
    let modules = project::with_prelude(vec![project::analyze_source("main", "main.wzi", include_str!("../../../tests/fixtures/embedded/programs/vm/native_tree_fallback_preserves_nested_unsupported_fields-01.wzi").to_string()).unwrap()]).unwrap();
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
            include_str!("../../../../../benchmarks/memory/list_map_churn.wzi").to_string(),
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

fn cleanup_transfer_boundary(abnormal: Option<bool>, cell_owner: bool) {
    let modules = project::with_prelude(vec![project::analyze_source(
                "main",
                "main.wzi",
                include_str!("../../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi").to_string(),
            ).unwrap()]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let run = program
        .bodies
        .iter()
        .position(|body| body.name == "run")
        .unwrap();
    let ledger = checked
        .world
        .structs
        .iter()
        .position(|info| info.name == "Ledger")
        .unwrap() as u32;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();

    crate::memory::reset_runtime_counters();
    if abnormal.is_none() {
        for cell in [false, true] {
            let value = Value::Tuple(Heap::new(vec![Value::Int(7)]));
            let Value::Tuple(fields) = &value else {
                unreachable!()
            };
            let identity = &**fields as *const Vec<Value>;
            let at = vm.regs.len();
            vm.regs.push(if cell {
                Slot::Cell(Heap::new(RefCell::new(value)))
            } else {
                Slot::Direct(value)
            });
            let before = crate::memory::runtime_counters().retains;
            let copied = vm.read_reg(0, at as Reg);
            assert_eq!(crate::memory::runtime_counters().retains - before, 1);
            match &vm.regs[at] {
                Slot::Cell(cell) => assert!(
                    matches!(&*cell.borrow(), Value::Tuple(fields) if std::ptr::eq(&**fields, identity))
                ),
                Slot::Direct(Value::Tuple(fields)) => {
                    assert_eq!(&**fields as *const Vec<Value>, identity)
                }
                _ => panic!("read emptied its source"),
            }
            drop(copied);
            let before = crate::memory::runtime_counters().retains;
            let taken = vm.take_cleanup_reg(0, at as Reg);
            assert_eq!(crate::memory::runtime_counters().retains - before, 0);
            let Value::Tuple(fields) = taken else {
                unreachable!()
            };
            assert_eq!(&*fields as *const Vec<Value>, identity);
            match &vm.regs[at] {
                Slot::Cell(cell) => assert!(matches!(*cell.borrow(), Value::Unit)),
                slot => assert!(matches!(slot, Slot::Uninit)),
            }
            vm.regs.pop();
        }
        return;
    }
    let abnormal = abnormal.unwrap();

    let body = BodyId(run as u32);
    let info = program.body(body);
    let site = Site {
        module: info.module,
        span: info.span,
    };
    vm.push_frame(
        body,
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
    let mut steps = 0;
    let slot = loop {
        steps += 1;
        assert!(steps < 10_000, "canonical cleanup must be reached");
        let frame = vm.frames.last().unwrap();
        if frame.body == body
                && let Op::Cleanup(_, plan) = info.code[frame.pc]
                && let Some(drop) = program.cleanups[plan as usize].entries.iter().find(|drop| matches!(&vm.regs[frame.base + drop.slot as usize], Slot::Direct(Value::Struct { id, .. }) if id.0 == ledger))
            {
                break drop.slot;
            }
        vm.step_instruction().unwrap();
    };
    let owner = vm.frames.len() - 1;
    let at = vm.frames[owner].base + slot as usize;
    let Slot::Direct(Value::Struct { fields, .. }) = &vm.regs[at] else {
        unreachable!()
    };
    let identity = &**fields as *const Vec<Value>;
    if cell_owner {
        let Slot::Direct(value) = std::mem::replace(&mut vm.regs[at], Slot::Uninit) else {
            unreachable!()
        };
        vm.regs[at] = Slot::Cell(Heap::new(RefCell::new(value)));
    }
    let before = crate::memory::runtime_counters().retains;
    if abnormal {
        vm.frames[owner].plan = info.unwind[vm.frames[owner].pc];
        let failure = vm.raise(
            site.module,
            site.span,
            "cleanup boundary failure".to_string(),
        );
        vm.begin_unwind(failure);
        vm.drive_unwind().unwrap();
    } else {
        vm.step_instruction().unwrap();
    }
    assert_eq!(crate::memory::runtime_counters().retains - before, 0);
    match &vm.regs[at] {
        Slot::Cell(cell) if cell_owner => assert!(matches!(*cell.borrow(), Value::Unit)),
        slot => assert!(matches!(slot, Slot::Uninit)),
    }
    assert_eq!(vm.frames.len(), owner + 2);
    let close = vm.frames.last().unwrap();
    assert_eq!(program.body(close.body).name, "close");
    assert_eq!(close.pc, 0);
    let Slot::Direct(Value::Struct { fields, .. }) = &vm.regs[close.base] else {
        unreachable!()
    };
    assert_eq!(&**fields as *const Vec<Value>, identity);
    let result = vm.run_scheduled(site);
    if abnormal {
        assert_eq!(result.unwrap_err().message, "cleanup boundary failure");
    } else {
        result.unwrap();
    }
    drop(vm);
    drop(driver);
    assert_eq!(String::from_utf8(stderr).unwrap(), "ledger/4");
}

#[test]
fn cleanup_helper_moves_direct_and_cell_payloads_while_reads_copy() {
    cleanup_transfer_boundary(None, false);
}

#[test]
fn normal_cleanup_takes_the_original_owner_before_close() {
    for cell_owner in [false, true] {
        cleanup_transfer_boundary(Some(false), cell_owner);
    }
}

#[test]
fn abnormal_cleanup_takes_the_original_owner_before_close() {
    for cell_owner in [false, true] {
        cleanup_transfer_boundary(Some(true), cell_owner);
    }
}

#[test]
fn entry_cleanup_tracks_ownership_in_reverse_parameter_order() {
    for owned in 0..256u32 {
        let args: Vec<_> = (0..8)
            .map(|slot| {
                if owned & (1 << slot) == 0 {
                    Slot::Borrowed(slot)
                } else if slot % 2 == 0 {
                    Slot::Direct(Value::List(WzList::from_values(
                        [Value::Int(slot as i64)].into_iter(),
                    )))
                } else {
                    Slot::Cell(Heap::new(RefCell::new(Value::Int(slot as i64))))
                }
            })
            .collect();
        let drops = parameter_drops(&args);
        let expected: Vec<_> = (0..8)
            .rev()
            .filter(|slot| owned & (1 << slot) != 0)
            .collect();
        assert_eq!(
            drops.iter().map(|drop| drop.slot).collect::<Vec<_>>(),
            expected
        );
        assert!(drops.iter().all(|drop| drop.moved.is_empty()));
    }
}

#[test]
fn slot_reads_and_entry_cleanup_preserve_the_owning_storage() {
    std::thread::spawn(|| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", "fn main() {}\n".to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).expect("valid program");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let mut vm = Vm::new(&program, &checked, &mut driver).expect("matching program");
        vm.regs.push(Slot::Int(42));
        for previous in 0..20_000 {
            vm.regs.push(Slot::Borrowed(previous));
        }
        let last = vm.regs.len() - 1;
        assert_eq!(vm.read_absolute_int(last), 42);
        assert!(matches!(vm.read_absolute(last), Value::Int(42)));
        assert!(matches!(vm.clone_absolute_slot(last), Slot::Int(42)));
        vm.regs[0] = Slot::Float(1.5);
        assert_eq!(vm.read_absolute_float(last), 1.5);
        vm.regs[0] = Slot::Bool(true);
        assert!(vm.read_absolute_bool(last));

        vm.regs.truncate(1);
        let cell = Heap::new(RefCell::new(Value::Int(7)));
        vm.regs.push(Slot::Borrowed(0));
        vm.regs.push(Slot::Cell(cell.clone()));
        let drops = parameter_drops(&vm.regs[1..]);
        assert_eq!(drops.len(), 1);
        let value = vm.take_cleanup_reg(1, drops[0].slot);
        assert!(matches!(value, Value::Int(7)));
        assert!(matches!(*cell.borrow(), Value::Unit));
        assert!(vm.read_absolute_bool(0));
        assert!(vm.read_absolute_bool(1));

        *cell.borrow_mut() = Value::Int(9);
        assert!(matches!(vm.read_reg(0, 2), Value::Int(9)));
        assert!(matches!(*cell.borrow(), Value::Int(9)));
        let moved = vm.move_reg(0, 2);
        assert!(matches!(moved, Slot::Int(9)));
        assert!(matches!(*cell.borrow(), Value::Unit));
        assert!(matches!(vm.regs[2], Slot::Cell(_)));
        vm.write_slot_slot(0, 2, Slot::Int(11));
        assert!(matches!(vm.read_reg(0, 2), Value::Int(11)));
    })
    .join()
    .expect("slot traversal fits the ordinary thread stack");
}

/// Runs a program and reports how many scheduler slots it ever needed.
fn slots(source: &str) -> (usize, usize) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables[0].diagnostics
    );
    let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let mut out = Vec::new();
    let main = match checked.world.module(checked.entry).values.get("main") {
        Some(def) if def.sole_fn().is_some() => def.sole_fn().expect("checked"),
        _ => unreachable!("a main"),
    };
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut out,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");
    assert!(vm.call_named_fn(main).is_ok(), "the program panicked");
    (vm.tasks.len(), vm.scopes.len())
}

/// The native path is entered per region, and an aggregate register is
/// opaque to it, so a root that is copied, forwarded, stored in a struct
/// and read back out is the case that would break if the fallback lost it.
#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_execution_carries_the_root_capability() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/capabilities/native_execution_carries_the_root_capability-01.wzi"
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
    let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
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

#[test]
fn a_retired_thread_gives_its_slot_back() {
    // Two hundred spawns, one at a time: `main` plus one child is all the
    // scheduler should ever have needed.
    let (tasks, scopes) = slots(
        "fn main() {\n    var total = 0\n    for i in 1..=200 {\n        scope {\n            let t = spawn i\n            total += t.join()\n        }\n    }\n}\n",
    );
    assert_eq!(tasks, 2);
    assert_eq!(scopes, 1);
}

#[test]
fn a_ledger_with_holes_still_finds_its_threads() {
    // A thread that retires mid-scope leaves a hole in its scope's ledger,
    // and the spawn after it lands past that hole. Compaction moves the
    // survivors, so their recorded places have to move with them.
    let (tasks, scopes) = slots(
        "fn main() {
    scope {
        let a = spawn 1
        let b = spawn 2
        let _ = a.join()
        let c = spawn 3
        let _ = b.join() + c.join()
    }
}
",
    );
    assert_eq!(scopes, 1);
    assert!(tasks <= 4, "{tasks} slots for at most three live threads");
}

#[test]
fn concurrent_threads_get_their_own_slots() {
    let (tasks, _) = slots(
        "fn main() {\n    scope {\n        let a = spawn 1\n        let b = spawn 2\n        let c = spawn 3\n        let _ = a.join() + b.join() + c.join()\n    }\n}\n",
    );
    assert_eq!(tasks, 4);
}

#[test]
fn deep_task_trees_cancel_without_host_recursion() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.module_tables[0].diagnostics.is_empty());
    let units: Vec<ModuleUnit> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let mut out = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut out,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");

    const DEPTH: usize = 20_000;
    vm.task_mut(0).open.push(0);
    for owner in 0..DEPTH {
        let child = owner + 1;
        let owner_key = TaskKey {
            slot: owner as u32,
            generation: 0,
        };
        let child_key = TaskKey {
            slot: child as u32,
            generation: 0,
        };
        vm.scopes.push(Some(Scope {
            owner: owner_key,
            frame: None,
            entry: Vec::new(),
            children: vec![Some(child_key)],
            retired: 0,
            live: 1,
            failure: None,
            results: Vec::new(),
            settled_at: 0,
        }));
        vm.tasks.push(Some(Task {
            key: child_key,
            depth: CallDepth::new(ExecutionProfile::default()),
            entry: None,
            heap: None,
            state: TaskState::Running,
            scope: Some(owner),
            open: (child < DEPTH).then_some(child).into_iter().collect(),
            joiners: VecDeque::new(),
            child_slot: 0,
            resume: None,
            observation_wait: 0,
            handle: SchedulerTaskHandle::Heap(Heap::new(RefCell::new(TaskResult::Running(
                child_key,
            )))),
            cancelling: false,
            global_cancel: false,
            deadlocked: false,
        }));
        vm.task_generations.push(0);
        vm.ready_queued.push(false);
    }

    vm.cancel_task(TaskKey {
        slot: 1,
        generation: 0,
    });
    assert!(
        vm.tasks[1..]
            .iter()
            .all(|task| task.as_ref().is_some_and(|task| task.cancelling))
    );
}

#[test]
fn a_deep_chain_of_stuck_owners_reports_one_deadlock() {
    let source = "resource Waiter {
    ch: Channel<Int>
}

fn close(w: Waiter) {
    match w {
        Waiter(ch: ch) => {
            let _ = ch.receive()
        }
    }
}

fn chain(n: Int, ch: Channel<Int>, ready: Channel<Int>) -> Int {
    if n == 0 {
        ready.send(1)
        let _w = Waiter(ch: ch)
        0
    } else {
        scope {
            let t = spawn chain(n - 1, ch, ready)
            t.join()
        }
    }
}

fn fails(ready: Channel<Int>) -> Int {
    let _ = ready.receive()
    panic(\"boom\")
}

fn main() {
    let ch: Channel<Int> = channel(0)
    let ready: Channel<Int> = channel(1)
    scope {
        let _c = spawn chain(1000, ch, ready)
        let _f = spawn fails(ready)
    }
}
";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables[0].diagnostics
    );
    let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let main = checked
        .world
        .module(checked.entry)
        .values
        .get("main")
        .and_then(|def| def.sole_fn())
        .expect("a main");
    let mut out = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut out,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");
    let failure = vm.call_named_fn(main).expect_err("the root deadlocks");
    assert_eq!(
        failure.message,
        "every task is blocked: the program cannot make progress"
    );
    let suppressed: Vec<&str> = failure
        .suppressed
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(suppressed, ["boom"]);
}

#[test]
fn cancellation_aborts_call_consultations_without_panic_credit() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../tests/fixtures/embedded/programs/coverage/depth_limit.wzi")
                .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let recurse = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.module == checked.entry && info.name == "recurse")
            .unwrap() as u32,
    );
    let recursive_body = program.fns[recurse.0 as usize];
    let call = program
        .body(recursive_body)
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == recurse))
        .unwrap();
    let mut executions = Vec::new();
    for observed in [false, true] {
        let mut driver = crate::runtime::SimulationDriver::new(41);
        let failure = {
            let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
            if observed {
                vm.enable_coverage().unwrap();
            }
            let root = program.tests[0];
            let site = Site {
                module: program.body(root).module,
                span: program.body(root).span,
            };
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
            for _ in 0..100 {
                if vm
                    .frames
                    .last()
                    .is_some_and(|frame| frame.body == recursive_body && frame.pc == call)
                {
                    break;
                }
                vm.step().unwrap();
            }
            assert_eq!(vm.frames.len(), 2);
            assert_eq!(vm.frames[1].pc, call);
            vm.cancel_task(TaskKey::ROOT);
            vm.fuel = 0;
            let failure = vm
                .run_scheduled(site)
                .expect_err("the actual checkpoint cancels");
            assert_eq!(failure.cause, FailureCause::Cancellation);
            assert!(failure.suppressed.is_empty());
            if observed {
                let report = vm.take_coverage(&units).unwrap().unwrap();
                assert!(report.cleanup_complete && report.origin_errors.is_empty());
                assert!(
                    report
                        .failure_kinds
                        .iter()
                        .filter(|summary| matches!(summary.kind.as_str(), "panic" | "assertion"))
                        .all(|summary| summary.failed == 0)
                );
                assert!(
                    report
                        .failure_kinds
                        .iter()
                        .any(|summary| summary.kind == "cancellation" && summary.failed > 0)
                );
                assert!(
                    report
                        .observations
                        .iter()
                        .any(|event| event.outcome == "aborted"
                            && event.failure_kind == Some("cancellation"))
                );
                assert!(report.cleanups.iter().all(|cleanup| cleanup.entered
                    && cleanup.completed
                    && cleanup.failed.is_none()));
            }
            failure.to_json()
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        assert_eq!(driver.stdout, "closed depth 3\n");
        executions.push((failure, driver.stdout.clone(), driver.recording()));
    }
    assert_eq!(executions[0], executions[1]);
}

#[test]
fn cleanup_helper_panics_keep_their_cause_under_abnormal_primary_failures() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_failure.wzi")
                .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let close = checked
        .world
        .structs
        .iter()
        .find(|info| info.module == checked.entry && info.name == "Fragile")
        .unwrap()
        .close
        .unwrap();
    let helper = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.module == checked.entry && info.name == "fail_cleanup")
            .unwrap() as u32,
    );
    let close_body = program.fns[close.0 as usize];
    let call_pc = program
        .body(close_body)
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == helper))
        .unwrap() as u32;
    for cancellation in [false, true] {
        let mut executions = Vec::new();
        for observed in [false, true] {
            let profile = crate::execution::ExecutionOptions { max_call_depth: 3 }
                .validate()
                .unwrap();
            let mut driver = crate::runtime::SimulationDriver::with_profile(41, profile);
            let failure = {
                let mut vm =
                    Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let failure = if cancellation {
                    let root = program.tests[0];
                    let body = program.body(root);
                    let loop_pc = body
                        .code
                        .iter()
                        .enumerate()
                        .find_map(|(pc, op)| match op {
                            Op::Jump(target) if *target as usize <= pc => Some(pc),
                            _ => None,
                        })
                        .unwrap();
                    let site = Site {
                        module: body.module,
                        span: body.span,
                    };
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
                    for _ in 0..100 {
                        if vm
                            .frames
                            .last()
                            .is_some_and(|frame| frame.body == root && frame.pc == loop_pc)
                        {
                            break;
                        }
                        vm.step().unwrap();
                    }
                    assert_eq!(vm.frames.last().unwrap().pc, loop_pc);
                    vm.cancel_task(TaskKey::ROOT);
                    vm.fuel = 0;
                    vm.run_scheduled(site).unwrap_err()
                } else {
                    vm.call_test(3).unwrap_err()
                };
                if cancellation {
                    assert_eq!(failure.cause, FailureCause::Cancellation);
                } else {
                    assert!(matches!(failure.cause, FailureCause::ResourceLimit(_)));
                }
                assert_eq!(failure.suppressed.len(), 1);
                assert_eq!(failure.suppressed[0].cause, FailureCause::Panic);
                assert_eq!(failure.suppressed[0].message, "cleanup failed");
                if observed {
                    let report = vm.take_coverage(&units).unwrap().unwrap();
                    assert!(report.cleanup_complete && report.origin_errors.is_empty());
                    let helper_call = report
                        .failures
                        .iter()
                        .find(|site| {
                            site.body == close_body.0
                                && site.kind == "panic"
                                && site.bindings.contains(&Some(call_pc))
                        })
                        .unwrap();
                    assert_eq!(helper_call.counts.consultations, 1);
                    assert_eq!(helper_call.counts.failed_boundaries, 1);
                    assert!(report.observations.iter().any(|event| event.anchor.body
                        == close_body.0
                        && event.site == helper_call.site
                        && event.outcome == "failed"
                        && event.failure_kind == Some("panic")));
                    assert!(report.cleanups.iter().any(|cleanup| cleanup.entered
                        && !cleanup.completed
                        && cleanup.failed.as_deref() == Some("cleanup failed")));
                    if !cancellation {
                        assert!(
                            report
                                .observations
                                .iter()
                                .any(|event| event.outcome == "aborted"
                                    && event.failure_kind == Some("resource-limit"))
                        );
                    }
                }
                failure.to_json()
            };
            crate::runtime::RuntimeDriver::finish(&mut driver);
            assert_eq!(
                driver.stdout,
                if cancellation {
                    "closed loop\n"
                } else {
                    "closed depth\n"
                }
            );
            executions.push((failure, driver.stdout.clone(), driver.recording()));
        }
        assert_eq!(executions[0], executions[1]);
    }
}

#[test]
fn raw_linear_host_entry_reports_real_cleanup_without_a_source_pc() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi")
                .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let marker = crate::check::types::StructId(
        checked
            .world
            .structs
            .iter()
            .position(|info| info.module == checked.entry && info.name == "Tracked")
            .unwrap() as u32,
    );
    let close = checked.world.structs[marker.0 as usize].close.unwrap();
    let body = program.fns[close.0 as usize];
    for limit in [0, 1] {
        let mut executions = Vec::new();
        for observed in [false, true] {
            let profile = crate::execution::ExecutionOptions {
                max_call_depth: limit,
            }
            .validate()
            .unwrap();
            let mut driver = crate::runtime::SimulationDriver::with_profile(41, profile);
            let failure = {
                let mut vm =
                    Vm::new_with_profile(&program, &checked, &mut driver, profile).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let result = vm.call_named_fn_with(
                    close,
                    vec![Value::Struct {
                        id: marker,
                        fields: Heap::new(vec![Value::str("entry")]),
                    }],
                );
                if limit == 0 {
                    assert!(matches!(
                        result.as_ref().unwrap_err().cause,
                        FailureCause::ResourceLimit(_)
                    ));
                } else {
                    assert!(result.is_ok());
                }
                assert_eq!(vm.task(0).depth.active(), 0);
                let report = vm.take_coverage(&units).unwrap();
                if observed {
                    let report = report.unwrap();
                    assert!(
                        report.origin_errors.is_empty(),
                        "{:?}",
                        report.origin_errors
                    );
                    assert!(report.cleanup_complete);
                    let entry = report
                        .failures
                        .iter()
                        .find(|site| {
                            site.body == body.0 && site.kind == "cleanup" && site.bindings == [None]
                        })
                        .unwrap();
                    assert_eq!(entry.module, None);
                    assert_eq!(entry.span, None);
                    assert_eq!(entry.counts.consultations, u64::from(limit == 0));
                    let cleanups: Vec<_> = report
                        .cleanups
                        .iter()
                        .filter(|cleanup| {
                            cleanup.anchor.body == body.0 && cleanup.anchor.pc.is_none()
                        })
                        .collect();
                    assert_eq!(cleanups.len(), usize::from(limit == 0));
                    for cleanup in cleanups {
                        assert_eq!(cleanup.mode, super::super::coverage::CleanupMode::Unwind);
                        assert!(cleanup.entered && cleanup.completed && cleanup.failed.is_none());
                    }
                    assert!(report.observations.iter().any(|event| {
                        event.anchor.body == body.0
                            && event.anchor.pc.is_none()
                            && event.outcome == if limit == 0 { "failed" } else { "clear" }
                    }));
                } else {
                    assert!(report.is_none());
                }
                result.err().map(|failure| failure.to_json())
            };
            crate::runtime::RuntimeDriver::finish(&mut driver);
            assert_eq!(driver.stdout, "closed entry\n");
            executions.push((failure, driver.stdout.clone(), driver.recording()));
        }
        assert_eq!(executions[0], executions[1]);
    }
}

#[test]
fn coverage_sessions_require_quiescence_and_allow_completed_session_reuse() {
    for unfinished in [false, true] {
        let source = if unfinished {
            include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_failure.wzi")
        } else {
            include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi")
        };
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let mut driver = crate::runtime::SimulationDriver::new(41);
        let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
        if unfinished {
            vm.bound_matrix(super::super::fault_matrix::MatrixOptions {
                steps_per_phase: 200,
                ..Default::default()
            })
            .unwrap();
            vm.enable_coverage().unwrap();
            vm.call_test(1)
                .expect_err("the looping cleanup cannot finish");
            let report = vm.take_coverage(&units).unwrap().unwrap();
            assert!(!report.cleanup_complete);
            assert!(!report.unfinished_bodies.is_empty());
            assert!(vm.enable_coverage().unwrap_err().contains("quiescent"));
            assert!(vm.coverage.is_none());
        } else {
            for _ in 0..2 {
                vm.enable_coverage().unwrap();
                vm.call_test(0).unwrap();
                assert!(vm.take_coverage(&units).unwrap().unwrap().cleanup_complete);
            }
        }
    }
}

#[test]
fn repeated_return_delivery_uses_the_actual_owner_activation() {
    let source =
        include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi");
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    assert_eq!(crate::vm::verify::verify(&program), Ok(()));
    let transfer = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "transfer_marker")
            .unwrap() as u32,
    );
    let recursive = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.name == "recursive_return")
            .unwrap() as u32,
    );
    let recursive_body = program.fns[recursive.0 as usize];
    let (pc, list_slot) = program
        .body(recursive_body)
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| {
            if let Op::Call(_, Callee::Fn(id), _, _, table) = *op
                && id == transfer
            {
                let Root::Local(slot) = program.writebacks[table as usize][0].source.place.root
                else {
                    panic!("local list owns the writeback");
                };
                return Some((pc, slot));
            }
            None
        })
        .unwrap();
    for test in [5, 6] {
        let mut records = Vec::new();
        for observed in [false, true] {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut driver =
                crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
            let (failure, report) = {
                let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
                if observed {
                    vm.enable_coverage().unwrap();
                }
                let body = program.tests[test];
                let info = program.body(body);
                let site = Site {
                    module: info.module,
                    span: info.spans[0],
                };
                vm.push_frame(
                    body,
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
                let mut invalidations = 0;
                let failure = loop {
                    if vm.frames.last().is_some_and(|frame| {
                        frame.body == program.fns[transfer.0 as usize]
                            && frame.entry_params.is_some()
                    }) {
                        let caller = vm.frames.len() - 2;
                        assert_eq!(vm.frames[caller].body, recursive_body);
                        let base = vm.frames[caller].base;
                        vm.set_reg(
                            base,
                            list_slot,
                            Value::List(WzList::from_values(std::iter::empty())),
                        );
                        invalidations += 1;
                    }
                    match vm.step() {
                        Ok(Some(value)) if vm.frames.is_empty() && vm.current != 0 => {
                            vm.finish_task(value, site).unwrap();
                        }
                        Ok(_) => {}
                        Err(failure) => break failure,
                    }
                };
                assert_eq!(invalidations, 4);
                assert!(failure.message.contains("out of bounds"), "{failure:?}");
                let report = vm.take_coverage(&units).unwrap();
                (failure.to_json(), report)
            };
            driver.finish();
            let recording = driver.effect_trace().to_vec();
            drop(driver);
            records.push((failure, stdout, recording));
            if let Some(report) = report {
                assert!(
                    report.origin_errors.is_empty(),
                    "{:?}",
                    report.origin_errors
                );
                assert!(report.cleanup_complete, "{:?}", report.cleanups);
                let call = report
                    .failures
                    .iter()
                    .find(|site| {
                        site.body == recursive_body.0
                            && site.kind == "panic"
                            && site.bindings.contains(&Some(pc as u32))
                    })
                    .unwrap();
                assert_eq!(call.counts.consultations, 4);
                assert_eq!(call.counts.failed_boundaries, 4);
                let propagation = report
                    .failures
                    .iter()
                    .find(|site| {
                        site.body == program.fns[transfer.0 as usize].0
                            && site.kind == "tryPropagation"
                            && site.counts.attempts > 0
                    })
                    .unwrap();
                assert_eq!(propagation.counts.attempts, 4);
                assert_eq!(propagation.counts.signals, 0);
            }
        }
        assert_eq!(records[0], records[1]);
    }
}
