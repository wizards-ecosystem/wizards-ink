use super::*;

#[test]
fn flat_moving_seating_preserves_self_owners_and_clears_distinct_sources() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    for (class, scalar) in [
        (OwnershipClass::None, true),
        (OwnershipClass::Counted, false),
        (OwnershipClass::Linear, false),
    ] {
        for dst in [0, 1] {
            let source = Operand::local(0, OperandMode::Move);
            for op in [
                Op::Assign(dst, source),
                Op::Load(dst, source),
                Op::Store(
                    Place {
                        root: Root::Local(dst),
                        path: 0,
                    },
                    source,
                ),
            ] {
                let mut program = program(vec![op, Op::Return(dst)], 2);
                let body = &mut program.bodies[0];
                body.params = vec![ParamDecl {
                    mode: ParamMode::ByValue,
                    ownership: class,
                }];
                body.scalar.fill(scalar);
                let body = &program.bodies[0];
                let states = preserved_registers(body, &program);
                let expected = if scalar {
                    [false, false]
                } else if dst == 0 {
                    [true, false]
                } else {
                    [false, true]
                };
                assert_eq!(states[1], expected, "{class:?}, {op:?}");
            }
        }
    }
}

#[test]
fn producer_results_are_seated_after_their_overlapping_inputs() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    for (op, other_kept) in [
        (Op::List(0, 0, 2), false),
        (Op::Tuple(0, 0, 2), false),
        (Op::MapLit(0, 0, 1, true), false),
        (Op::Some(0, Operand::local(0, OperandMode::Move)), true),
        (Op::Closure(0, BodyId(0), 0), true),
        (Op::Spawn(0, 0), true),
        (Op::Call(0, Callee::Fn(FnId(0)), 0, 2, 0), false),
    ] {
        let mut program = program(vec![op, Op::Return(0)], 2);
        program
            .captures
            .push(vec![CaptureSrc::Snapshot(Operand::local(
                0,
                OperandMode::Move,
            ))]);
        program.bodies[0].scalar.fill(false);
        program.bodies[0].params = vec![
            ParamDecl {
                mode: ParamMode::ByValue,
                ownership: OwnershipClass::Counted
            };
            2
        ];
        let states = preserved_registers(&program.bodies[0], &program);
        assert_eq!(states[1], [true, other_kept], "{op:?}");
    }
}

#[test]
fn copied_owners_and_borrowed_values_have_distinct_preservation() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    for (mode, expected) in [
        (OperandMode::Copy, [true, true]),
        (OperandMode::Move, [false, true]),
        (OperandMode::Borrow, [true, false]),
    ] {
        let mut program = program(vec![Op::Load(1, Operand::local(0, mode)), Op::Return(1)], 2);
        program.bodies[0].scalar.fill(false);
        program.bodies[0].params = vec![ParamDecl {
            mode: ParamMode::ByValue,
            ownership: OwnershipClass::Counted,
        }];
        let states = preserved_registers(&program.bodies[0], &program);
        assert_eq!(states[1], expected, "{mode:?}");
    }
}

#[test]
fn direct_scalar_borrows_refuse_opaque_and_cell_candidates() {
    use crate::vm::code::{OwnershipClass, ParamDecl, ParamMode};
    let mut candidate = program(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::NegInt(2, 1),
            Op::Return(2),
        ],
        3,
    );
    candidate.bodies[0].params = vec![ParamDecl {
        mode: ParamMode::ByValue,
        ownership: OwnershipClass::None,
    }];
    assert_eq!(direct_body_candidates(&candidate, &[false]), [true]);
    candidate.bodies[0].scalar[0] = false;
    candidate.bodies[0].scalar[1] = false;
    candidate.bodies[0].params[0].ownership = OwnershipClass::Counted;
    assert_eq!(direct_body_candidates(&candidate, &[false]), [false]);
    candidate.bodies[0].scalar.fill(true);
    candidate.bodies[0].params[0].ownership = OwnershipClass::None;
    candidate.bodies[0].cells.push(0);
    assert_eq!(direct_body_candidates(&candidate, &[false]), [false]);
}

#[test]
fn range_proofs_merge_every_control_flow_predecessor() {
    let program = program(
        vec![
            Op::Bool(1, true),
            Op::Int(0, -1),
            Op::JumpIfTrue(1, 5),
            Op::Int(0, 0),
            Op::Jump(5),
            Op::DivIntImm(2, 0, 2),
            Op::Return(2),
        ],
        3,
    );
    let facts = SignFacts::analyze(&program.bodies[0], &program);
    assert!(!facts.nonnegative_at(5, 0));
    assert_eq!(facts.upper_bound_at(5, 0), None);
}

#[test]
fn reaching_writes_include_loop_backedges_and_entry_paths() {
    let loop_program = program(
        vec![
            Op::Int(0, 0),
            Op::AddIntImm(1, 0, 1),
            Op::IncrementInt(0, 1),
            Op::Return(1),
        ],
        2,
    );
    let loop_body = &loop_program.bodies[0];
    let writes = reaching_writes(loop_body, &loop_program, 1, 0)
        .into_iter()
        .map(|(pc, _)| pc)
        .collect::<Vec<_>>();
    assert_eq!(writes, [0, 2]);
    let facts = SignFacts::analyze(loop_body, &loop_program);
    assert!(facts.nonnegative_at(1, 0));
    assert_eq!(facts.upper_bound_at(1, 0), None);

    let mut branch_program = program(vec![Op::JumpIfTrue(1, 2), Op::Int(0, 0), Op::Return(0)], 2);
    branch_program.bodies[0].params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        2
    ];
    let branch_body = &branch_program.bodies[0];
    assert!(entry_reaches_without_write(
        branch_body,
        &branch_program,
        2,
        0
    ));
    assert_eq!(
        unique_reaching_assignment(branch_body, &branch_program, 2, 0),
        None
    );

    let branch_body = &mut branch_program.bodies[0];
    branch_body.scalar_types[0] = None;
    branch_body.scalar_results[1] = Some(ScalarType::Float);
    branch_body.code[1] = Op::Float(0, 0.0);
    let branch_body = &branch_program.bodies[0];
    assert!(
        scalar_kind_at(
            branch_body,
            &branch_program,
            &register_kinds(branch_body, &branch_program),
            2,
            0
        )
        .is_none()
    );
}

#[test]
fn loop_derived_remainders_keep_finite_bounds() {
    let program = program(
        vec![
            Op::Int(0, 0),
            Op::RemIntImm(1, 0, 128),
            Op::AddIntImm(2, 1, 1),
            Op::IncrementInt(0, 1),
            Op::Return(2),
        ],
        3,
    );
    let facts = SignFacts::analyze(&program.bodies[0], &program);
    assert!(facts.nonnegative_at(1, 0));
    assert_eq!(facts.upper_bound_at(2, 1), Some(127));
}

#[test]
fn borrowed_list_origins_merge_control_flow_predecessors() {
    let program = program(
        vec![
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::JumpIfTrue(3, 4),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Jump(4),
            Op::Return(2),
        ],
        4,
    );
    assert_eq!(
        borrowed_list_origin(&program.bodies[0], &program, 4, 2),
        None
    );
}

#[test]
fn tree_field_cache_requires_transitive_read_only_calls() {
    let mut recursive = program(
        vec![Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0), Op::Return(0)],
        1,
    )
    .bodies
    .pop()
    .expect("body");
    recursive.name = "recursive".to_string();
    let mut mutating = program(vec![Op::VariantRef(0, EnumId(0), 0), Op::Return(0)], 1)
        .bodies
        .pop()
        .expect("body");
    mutating.name = "mutating".to_string();
    let mut caller = program(
        vec![Op::Call(0, Callee::Fn(FnId(1)), 0, 0, 0), Op::Return(0)],
        1,
    )
    .bodies
    .pop()
    .expect("body");
    caller.name = "caller".to_string();
    let program = Program {
        bodies: vec![recursive, mutating, caller],
        fns: vec![BodyId(0), BodyId(1)],
        enum_variant_arities: vec![vec![0]],
        ..Program::default()
    };
    assert_eq!(
        direct_tree_read_only(&program, &[true, true, true]),
        vec![true, false, false]
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn rejects_a_body_with_heap_operations() {
    let mut program = program(vec![Op::Str(0, 0), Op::Return(0)], 1);
    program.strings.push("value".to_string());
    let native = NativeProgram::compile(&program).expect("build native program");
    assert!(!native.supports(BodyId(0)));
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn rejects_a_generic_operation_inside_a_hot_loop() {
    let mut program = program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 2),
            Op::JumpIfIntGe(0, 1, 6),
            Op::Str(2, 0),
            Op::Release(2),
            Op::IncrementInt(0, 2),
            Op::Unit(2),
            Op::Return(2),
        ],
        3,
    );
    program.strings.push("value".to_string());
    program.bodies[0].scalar[2] = false;
    program.bodies[0].scalar_types[2] = None;
    let native = NativeProgram::compile(&program).expect("build native program");
    assert_eq!(
        native.require_native_hot_paths(&program, BodyId(0)),
        Err("test has a loop with a generic VM operation".to_string())
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn rejects_generic_recursive_execution() {
    let mut program = program(
        vec![
            Op::Str(0, 0),
            Op::Call(0, Callee::Fn(FnId(0)), 0, 0, 0),
            Op::Return(0),
        ],
        1,
    );
    program.strings.push("value".to_string());
    program.fns.push(BodyId(0));
    program.bodies[0].scalar[0] = false;
    program.bodies[0].scalar_types[0] = None;
    let native = NativeProgram::compile(&program).expect("build native program");
    assert_eq!(
        native.require_native_hot_paths(&program, BodyId(0)),
        Err("test has recursion without complete direct native lowering".to_string())
    );
}

fn list_guards_of(program: &Program, index: usize) -> ListGuards {
    let body = &program.bodies[index];
    let native = native_instructions(program, index);
    native_list_guards(body, program, &native, &SignFacts::analyze(body, program))
}

/// The native list reads and writes through an index inside a loop.
fn loop_list_accesses(program: &Program, index: usize, guards: &ListGuards) -> Vec<usize> {
    let body = &program.bodies[index];
    let native = native_instructions(program, index);
    body.code
        .iter()
        .enumerate()
        .filter(|(pc, op)| {
            let path = match **op {
                Op::ReadPath(
                    _,
                    Operand {
                        place:
                            Place {
                                root: Root::Local(_),
                                path,
                            },
                        mode: OperandMode::Copy,
                    },
                )
                | Op::WritePath(
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                    Operand {
                        place:
                            Place {
                                root: Root::Local(_),
                                path: 0,
                            },
                        mode: OperandMode::Move,
                    },
                ) => path,
                _ => return false,
            };
            native[*pc]
                && list_index(program, path).is_some()
                && guards
                    .regions
                    .iter()
                    .filter(|region| **region == guards.regions[*pc])
                    .count()
                    > 1
        })
        .map(|(pc, _)| pc)
        .collect()
}

/// Follows every native path from a resume point, tracking whether the
/// access's guard has run since the owner was last invalidated, and returns
/// an unchecked access some path reaches without it.
fn unguarded_access(program: &Program, compiled: &NativeProgram, index: usize) -> Option<usize> {
    let body = &program.bodies[index];
    let entries = &compiled.bodies[index].as_ref()?.entries;
    let native = native_instructions(program, index);
    let sign = SignFacts::analyze(body, program);
    let guards = native_list_guards(body, program, &native, &sign);
    let resumable = native_resume_points(body, &native, entries);
    let guarded = guarded_loop_entries(body, &native, &resumable, &guards);
    for (access, owner) in guards
        .lists
        .iter()
        .enumerate()
        .filter_map(|(pc, owner)| owner.map(|owner| (pc, owner)))
    {
        let (Op::ReadPath(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path,
                    },
                mode: OperandMode::Copy,
            },
        )
        | Op::WritePath(
            Place { root: _, path },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        )) = body.code[access]
        else {
            return Some(access);
        };
        let needed = list_index(program, path)
            .and_then(|index| sign.upper_bound_at(access, index))
            .and_then(|maximum| maximum.checked_add(1))
            .expect("an unchecked access has a bounded index");
        let runs_guard = |pc: usize| {
            guarded[pc]
                && guards.guards[guards.regions[pc]]
                    .iter()
                    .any(|guard| guard.owner == owner && guard.minimum_len >= needed)
        };
        let mut seen = vec![[false; 2]; body.code.len()];
        let mut work: Vec<_> = (0..body.code.len())
            .filter(|pc| resumable[*pc])
            .map(|pc| (pc, runs_guard(pc)))
            .collect();
        while let Some((pc, holds)) = work.pop() {
            if std::mem::replace(&mut seen[pc][usize::from(holds)], true) {
                continue;
            }
            if pc == access && !holds {
                return Some(access);
            }
            if !native[pc]
                || matches!(
                    body.code[pc],
                    Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) | Op::Spawn(..)
                )
            {
                continue;
            }
            let holds = holds && !invalidates_list_root(body.code[pc], owner, program);
            for next in op_successors(body, pc)
                .into_iter()
                .filter(|next| *next < body.code.len())
            {
                let entered = guards.regions[next] != guards.regions[pc] && runs_guard(next);
                work.push((next, holds || entered));
            }
        }
    }
    None
}

#[test]
fn loop_regions_are_the_strongly_connected_components() {
    let program = program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 10),
            Op::JumpIfIntGe(0, 1, 9),
            Op::Int(2, 0),
            Op::JumpIfIntGe(2, 1, 7),
            Op::JumpIfTrue(3, 8),
            Op::IncrementInt(2, 4),
            Op::IncrementInt(0, 2),
            Op::Jump(6),
            Op::JumpIfIntGe(2, 1, 11),
            Op::IncrementInt(2, 9),
            Op::Return(0),
        ],
        4,
    );
    let regions = loop_regions(&program.bodies[0]);
    assert!((2..=8).all(|pc| regions[pc] == regions[2]));
    assert_eq!(regions[9], regions[10]);
    let mut distinct = vec![regions[0], regions[1], regions[2], regions[9], regions[11]];
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), 5);
}

#[test]
fn only_borrows_place_checks_and_element_stores_keep_a_list_guard() {
    let mut program = program(Vec::new(), 4);
    program.paths = vec![Vec::new(), vec![Proj::Index(1)], vec![Proj::Index(0)]];
    program.captures = vec![vec![CaptureSrc::Snapshot(Operand {
        place: Place {
            root: Root::Local(0),
            path: 0,
        },
        mode: OperandMode::Copy,
    })]];
    program.writebacks = vec![Vec::new()];
    let kept = [
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Borrow,
            },
        ),
        Op::CheckPlace(Root::Local(0), 1),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 1,
            },
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Borrow,
            },
        ),
        Op::AddInt(1, 2, 3),
        Op::ReadPath(
            1,
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 1,
                },
                mode: OperandMode::Copy,
            },
        ),
    ];
    for op in kept {
        assert!(!invalidates_list_root(op, 0, &program), "{op:?}");
    }
    let ended = [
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
        Op::Store(
            Place {
                root: Root::Local(1),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Copy,
            },
        ),
        Op::Closure(1, BodyId(0), 0),
        Op::Assign(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Assign(
            0,
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Load(
            0,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Borrow,
            },
        ),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::Store(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::List(0, 1, 0),
        Op::Release(0),
        Op::Load(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 1,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            Operand {
                place: Place {
                    root: Root::Local(2),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 2,
            },
            Operand {
                place: Place {
                    root: Root::Local(1),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 1,
            },
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: OperandMode::Move,
            },
        ),
        Op::IterLen(1, 0),
        Op::Call(1, Callee::Struct(StructId(0)), 0, 1, 0),
        Op::Call(0, Callee::Fn(FnId(0)), 1, 0, 0),
    ];
    for op in ended {
        assert!(invalidates_list_root(op, 0, &program), "{op:?}");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot open files under its isolation")]
fn loops_keep_their_unchecked_list_accesses() {
    use crate::native::guards::tests::{
        CONTINUATION, IN_BOUNDS, NESTED, SEQUENTIAL, SHARED, SHARED_WITH_BRANCH, SHORT,
        SHORT_WITH_BRANCH, SUMMED, SUMMED_WITH_BRANCH, compile,
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let existing = ELIDING_PROGRAMS.map(|path| compile_file(&root.join(path)));
    let fixtures = [
        SHORT,
        SHARED,
        SUMMED,
        SHORT_WITH_BRANCH,
        SHARED_WITH_BRANCH,
        SUMMED_WITH_BRANCH,
        NESTED,
        SEQUENTIAL,
        IN_BOUNDS,
        CONTINUATION,
    ]
    .map(|source| compile(source).1);
    for (case, program) in existing.iter().chain(&fixtures).enumerate() {
        let module = program
            .bodies
            .iter()
            .find(|body| body.name == "main")
            .expect("main body")
            .module;
        let mut accesses = 0;
        for index in
            (0..program.bodies.len()).filter(|index| program.bodies[*index].module == module)
        {
            let guards = list_guards_of(program, index);
            for pc in loop_list_accesses(program, index, &guards) {
                accesses += 1;
                assert!(
                    guards.lists[pc].is_some(),
                    "case {case}: the access at {pc} of {} keeps its checks:\n{:?}",
                    program.bodies[index].name,
                    program.bodies[index].code
                );
            }
        }
        assert!(accesses > 0, "case {case} has a loop access");
    }
    let workload = &existing[0];
    let cow_unique = workload
        .bodies
        .iter()
        .position(|body| body.name == "main")
        .expect("main body");
    let guards = list_guards_of(workload, cow_unique);
    assert_eq!(guards.lists.iter().flatten().count(), 3);
    assert_eq!(
        guards.guards.iter().flatten().copied().collect::<Vec<_>>(),
        [ListGuard {
            owner: 0,
            minimum_len: 4096
        }]
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn every_native_path_to_an_unchecked_access_runs_its_guard() {
    use crate::native::guards::tests::{
        CONTINUATION, IN_BOUNDS, NESTED, SEQUENTIAL, SHARED, SHARED_WITH_BRANCH, SHORT,
        SHORT_WITH_BRANCH, SUMMED, SUMMED_WITH_BRANCH, compile,
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut programs: Vec<_> = [
        SHORT,
        SHARED,
        SUMMED,
        SHORT_WITH_BRANCH,
        SHARED_WITH_BRANCH,
        SUMMED_WITH_BRANCH,
        NESTED,
        SEQUENTIAL,
        IN_BOUNDS,
        CONTINUATION,
    ]
    .into_iter()
    .map(|source| compile(source).1)
    .collect();
    programs.extend(
        ELIDING_PROGRAMS[1..]
            .iter()
            .map(|path| compile_file(&root.join(path))),
    );
    for directory in ["../../benchmarks/memory", "../../examples/v0.1"] {
        let mut paths: Vec<_> = std::fs::read_dir(root.join(directory))
            .expect("program directory")
            .map(|entry| entry.expect("directory entry").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "wzi"))
            .collect();
        paths.sort();
        programs.extend(paths.iter().map(|path| compile_file(path)));
    }
    let mut unchecked = 0;
    for program in &programs {
        let compiled = NativeProgram::compile(program).expect("program lowers natively");
        for index in 0..program.bodies.len() {
            assert_eq!(unguarded_access(program, &compiled, index), None);
            unchecked += list_guards_of(program, index)
                .lists
                .iter()
                .flatten()
                .count();
        }
    }
    assert_eq!(unchecked, 20, "unchecked accesses across the programs");
}
