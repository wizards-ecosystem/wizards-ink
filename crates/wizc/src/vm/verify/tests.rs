mod failure;

use super::*;

use crate::ast::{ClosureId, ItemId};
use crate::check::types::{BuiltinId, ModuleId, StructId};
use crate::check::world::Builtin;
use crate::project;
use crate::span::Span;
use crate::vm::code::{CleanupDrop, Mode, Operand, Place, Writeback};

const COPY_PLANS: &str = "fn pick<T>(xs: List<T>, extra: T? = None) -> Int {\n\
     let count = fn(ys: List<T>) -> Int { ys.len() }\n\
     count(xs)\n\
     }\n\
     fn wrap<U>(xs: List<U>) -> Int {\n pick(xs)\n}\n\
     fn main() {\n let _ = pick([1])\n let _ = wrap([2])\n}\n";

fn program(code: Vec<Op>) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "main".into(),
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
            registers: 1,
            scalar: vec![false],
            scalar_types: vec![None],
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
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

fn compile_source(source: &str) -> Program {
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    crate::vm::compile(&checked, &units).expect("checked source has structural bytecode")
}

fn verify_program(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

fn scope_plan(slot: Reg) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    }
}

fn pending_plan(resume: u32) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: Vec::new(),
        kind: PlanKind::PendingCall { resume },
    }
}

/// The smallest program with a return plan: one builtin call writing parameter zero back to local zero.
fn writeback_program() -> Program {
    let mut program = program(vec![
        Op::Call(1, Callee::Builtin(BuiltinId(0)), 1, 1, 1),
        Op::Return(1),
    ]);
    let body = &mut program.bodies[0];
    body.params = vec![
        crate::vm::code::ParamDecl {
            mode: crate::vm::code::ParamMode::ByValue,
            ownership: crate::vm::code::OwnershipClass::Counted
        };
        1
    ];
    body.registers = 2;
    body.scalar = vec![false; 2];
    body.scalar_types = vec![None; 2];
    body.unwind[0] = 1;
    program.cleanups.push(pending_plan(0));
    program.builtins.push(crate::vm::code::BuiltinDeclaration {
        kind: Builtin::ListPush,
        first_inout: true,
        first_read: false,
    });
    program.paths.push(Vec::new());
    program.writebacks.push(vec![Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(0),
                path: 0,
            },
            mode: crate::vm::code::Mode::Move,
        },
        span: Span::new(0, 0),
        return_plan: 0,
    }]);
    program
}

fn refused(program: &Program) -> &'static str {
    match verify_program(program) {
        Err(ExecutionError::InvalidBytecode { invariant, .. }) => invariant,
        other => panic!("{other:?}"),
    }
}

/// The closure instruction of `body`, with its pc and target.
fn closure_op(program: &Program, body: BodyId) -> (usize, BodyId) {
    program
        .body(body)
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Closure(_, target, _) => Some((pc, target)),
            _ => None,
        })
        .expect("the body creates a closure")
}

/// The general body of `name` and its first default fill, with its pc.
fn general_default(program: &Program, name: &str) -> (BodyId, usize, Reg, BodyId) {
    (0..program.bodies().len())
        .map(|index| BodyId(index as u32))
        .filter(|body| program.body(*body).name == name && !program.copy_of.contains_key(body))
        .find_map(|body| {
            program
                .body(body)
                .code
                .iter()
                .enumerate()
                .find_map(|(pc, op)| match *op {
                    Op::CallDefault(dst, default) => Some((body, pc, dst, default)),
                    _ => None,
                })
        })
        .expect("the general body fills a default")
}

pub(super) fn fixture_body(name: &str, registers: u32, params: u32, code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: name.into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            params as usize
        ],
        captures: Vec::new(),
        registers,
        scalar: vec![false; registers as usize],
        scalar_types: vec![None; registers as usize],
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
    }
}

#[test]
fn accepts_body_end_empty_windows_and_compact_masks() {
    let program = program(vec![
        Op::List(0, 1, 0),
        Op::Tuple(0, 1, 0),
        Op::MapLit(0, 1, 0, false),
        Op::Concat(0, 1, 0),
        Op::Return(0),
        Op::Jump(6),
    ]);
    assert_eq!(verify_program(&program), Ok(()));
}

#[test]
fn unreachable_branches_accept_only_the_body_end_sentinel() {
    let mut program = program(vec![Op::Unit(0), Op::Return(0), Op::Jump(3)]);
    assert_eq!(verify_program(&program), Ok(()));
    program.bodies[0].code[2] = Op::Jump(4);
    assert_eq!(
        verify_program(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(2),
            invariant: "a branch names an instruction or the body end",
        })
    );
}

#[test]
fn enum_references_and_calls_obey_known_declarations() {
    use crate::check::types::EnumId;
    let mut program = program(vec![Op::VariantRef(0, EnumId(0), 0), Op::Return(0)]);
    assert_eq!(verify_program(&program), Ok(()));
    program.enum_variant_arities = vec![vec![1, 0]];
    assert_eq!(verify_program(&program), Ok(()));
    for (op, invariant) in [
        (
            Op::VariantRef(0, EnumId(1), 0),
            "an enum reference names a declared enum",
        ),
        (
            Op::VariantRef(0, EnumId(0), 2),
            "an enum reference names a declared variant",
        ),
        (
            Op::IsVariant(0, 0, EnumId(0), 2),
            "an enum reference names a declared variant",
        ),
        (
            Op::Call(0, Callee::Variant(EnumId(0), 0), 1, 0, 0),
            "a variant call supplies its declared payload arity",
        ),
    ] {
        program.bodies[0].code[0] = op;
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: Some(0),
                invariant
            })
        );
    }
    program.bodies[0].code[0] = Op::Call(0, Callee::Variant(EnumId(0), 1), 1, 0, 0);
    assert_eq!(verify_program(&program), Ok(()));
    program.enum_variant_arities = vec![Vec::new()];
    assert!(matches!(
        verify_program(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "an enum reference names a declared variant",
            ..
        })
    ));
    program.enum_variant_arities.clear();
    program.checked_identity = Some(std::sync::Arc::new(()));
    assert!(matches!(
        verify_program(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "an enum reference names a declared enum",
            ..
        })
    ));
}

#[test]
fn constant_and_test_entries_cannot_assume_unsupplied_parameters() {
    for constant in [false, true] {
        let mut program = program(vec![Op::Unit(0), Op::Return(0)]);
        if constant {
            program.consts.push(BodyId(0));
        } else {
            program.tests.push(BodyId(0));
        }
        assert_eq!(verify_program(&program), Ok(()));
        program.bodies[0].params = vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            1
        ];
        program.bodies[0].code[0] = Op::Return(0);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: None,
                invariant: "a constant or test body takes no arguments",
            })
        );
    }
}

#[test]
fn the_default_program_holds_both_entry_zero_invariants() {
    let program = Program::default();
    assert_eq!(program.writebacks, vec![Vec::new()]);
    assert_eq!(program.cleanups, vec![CleanupPlan::EMPTY_SCOPE]);
    assert_eq!(verify_program(&program), Ok(()));
}

#[test]
fn builtin_modes_cannot_be_changed_by_program_metadata() {
    for (kind, first_inout) in [(Builtin::ListPush, true), (Builtin::Print, false)] {
        let mut program = program(vec![Op::Unit(0), Op::Return(0)]);
        program.builtins.push(crate::vm::code::BuiltinDeclaration {
            kind,
            first_inout,
            first_read: false,
        });
        assert_eq!(verify_program(&program), Ok(()));
        program.builtins[0].first_inout = !first_inout;
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: None,
                pc: None,
                invariant: "a builtin declaration matches its canonical parameter mode",
            })
        );
        program.builtins[0].first_inout = first_inout;
        assert_eq!(verify_program(&program), Ok(()));
    }
}

#[test]
fn refuses_malformed_plan_tables_beside_valid_plans() {
    type Change = fn(&mut Program);
    let cases: &[(Change, &str, Option<u32>, Option<u32>)] = &[
        (
            |program| program.bodies[0].unwind.clear(),
            "instruction plans align with code",
            Some(0),
            None,
        ),
        (
            |program| program.bodies[0].unwind[1] = 2,
            "an instruction names an existing plan",
            Some(0),
            Some(1),
        ),
        (
            |program| program.cleanups[0] = scope_plan(0),
            "plan entry zero is the empty scope plan",
            None,
            None,
        ),
        (
            |program| program.cleanups[0] = pending_plan(0),
            "plan entry zero is the empty scope plan",
            None,
            None,
        ),
        (
            |program| program.cleanups[1] = pending_plan(1),
            "a resume plan is a scope plan",
            Some(0),
            Some(0),
        ),
        (
            |program| program.cleanups[1] = pending_plan(2),
            "a resume plan names an existing plan",
            Some(0),
            Some(0),
        ),
        (
            |program| program.cleanups[1] = scope_plan(1),
            "a plan slot lies within its frame",
            Some(0),
            Some(0),
        ),
        (
            |program| {
                program.cleanups.push(scope_plan(1));
                program.cleanups[1] = pending_plan(2);
            },
            "a plan slot lies within its frame",
            Some(0),
            Some(0),
        ),
    ];
    for &(change, invariant, body, pc) in cases {
        let mut program = program(vec![Op::Unit(0), Op::Return(0)]);
        program.cleanups.push(pending_plan(0));
        program.bodies[0].unwind[0] = 1;
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body,
                pc,
                invariant,
            })
        );
    }
}

#[test]
fn refuses_structural_cleanups_and_return_plans_that_are_not_scope_plans() {
    type Change = fn(&mut Program);
    for (plan, invariant) in [
        (pending_plan(0), "a structural cleanup names a scope plan"),
        (scope_plan(1), "a plan slot lies within its frame"),
    ] {
        let mut cleanup = program(vec![Op::Cleanup(0, 1), Op::Unit(0), Op::Return(0)]);
        cleanup.cleanups.push(CleanupPlan::EMPTY_SCOPE);
        assert_eq!(verify_program(&cleanup), Ok(()));
        cleanup.cleanups[1] = plan;
        assert_eq!(
            verify_program(&cleanup),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: Some(0),
                invariant,
            })
        );
    }

    let cases: &[(Change, &str)] = &[
        (
            |program| program.writebacks[1][0].return_plan = 1,
            "a return plan is a scope plan",
        ),
        (
            |program| program.writebacks[1][0].return_plan = 2,
            "a return plan names an existing plan",
        ),
        (
            |program| {
                program.cleanups.push(scope_plan(2));
                program.writebacks[1][0].return_plan = 2;
            },
            "a plan slot lies within its frame",
        ),
    ];
    for &(change, invariant) in cases {
        let mut program = writeback_program();
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: Some(0),
                invariant,
            })
        );
    }
}

#[test]
fn refuses_a_scope_plan_at_a_call_with_writebacks_beside_one_without() {
    type Change = fn(&mut Program);
    // The `Range` constructor's shape: no writebacks, so a scope plan is admitted.
    let constructor = program(vec![
        Op::Call(0, Callee::Struct(StructId(0)), 0, 0, 0),
        Op::Return(0),
    ]);
    assert_eq!(verify_program(&constructor), Ok(()));

    let cases: &[Change] = &[
        |program| program.bodies[0].unwind[0] = 0,
        |program| {
            program.cleanups.push(scope_plan(0));
            program.bodies[0].unwind[0] = 2;
        },
    ];
    for &change in cases {
        let mut program = writeback_program();
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: Some(0),
                invariant: "a call with writebacks names a pending-call plan",
            })
        );
    }
}

#[test]
fn refuses_misaligned_body_metadata_without_execution() {
    type Change = fn(&mut Body);
    let cases: &[(Change, &str, Option<u32>)] = &[
        (
            |body| {
                body.params.resize(
                    2,
                    crate::vm::code::ParamDecl {
                        mode: crate::vm::code::ParamMode::ByValue,
                        ownership: crate::vm::code::OwnershipClass::Counted,
                    },
                );
            },
            "parameters fit the register frame",
            None,
        ),
        (
            |body| body.scalar.clear(),
            "register metadata covers the frame",
            None,
        ),
        (
            |body| body.scalar_types.clear(),
            "register metadata covers the frame",
            None,
        ),
        (
            |body| body.spans.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.scalar_results.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.result_ownership.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.result_ownership[1] = crate::vm::code::OwnershipClass::Linear,
            "non-results and scalar results have no ownership",
            Some(1),
        ),
        (
            |body| body.cells.push(1),
            "a register lies within its frame",
            None,
        ),
    ];
    for &(change, invariant, pc) in cases {
        let mut program = program(vec![Op::Unit(0), Op::Return(0)]);
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program.bodies[0]);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc,
                invariant,
            })
        );
    }
}

#[test]
fn refuses_missing_body_and_pool_metadata_without_execution() {
    type Change = fn(&mut Program);
    let cases: &[(Change, &str, Option<u32>)] = &[
        (
            |program| program.fns.push(BodyId(1)),
            "a body map names an existing body",
            None,
        ),
        (
            |program| program.tests.push(BodyId(1)),
            "a body map names an existing body",
            None,
        ),
        (
            |program| program.consts.push(BodyId(1)),
            "a body map names an existing body",
            None,
        ),
        (
            |program| program.writebacks.clear(),
            "writeback entry zero is empty",
            None,
        ),
        (
            |program| program.strings.clear(),
            "a string index names an existing string",
            Some(0),
        ),
        (
            |program| {
                program
                    .closure_bodies
                    .insert((0, ClosureId::new(ItemId::Main, 0)), BodyId(0));
            },
            "a closure map agrees with its body's site",
            None,
        ),
    ];
    for &(change, invariant, pc) in cases {
        let mut program = program(vec![Op::Str(0, 0), Op::Return(0)]);
        program.strings.push("ordinary text".into());
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: pc.map(|_| 0),
                pc,
                invariant,
            })
        );
    }
}

#[test]
fn existing_checked_programs_preserve_structural_contracts() {
    let sources = [
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/defaults_labels_and_writebacks_agree-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/closures_and_their_captures_agree-03.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/tuple_assignment_swaps_agree-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/named_returned_and_stored_ranges_slice_everywhere-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/typed_empty_collection_constructors_agree-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/string_format_specs_agree-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/vm/variant_range_struct_and_tuple_patterns_agree-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/memory/compiled_defaults_use_the_callee_generic_owner-01.wzi"
        ),
        include_str!(
            "../../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi"
        ),
    ];
    let mut default_call = false;
    let mut inherited_capture = false;
    let mut writeback = false;
    let mut cleanup = false;
    let mut tuple_source = false;
    for source in sources {
        let program = compile_source(source);
        assert_eq!(verify_program(&program), Ok(()));
        for body in &program.bodies {
            for op in &body.code {
                default_call |= matches!(op, Op::CallDefault(..));
                cleanup |= matches!(op, Op::Cleanup(..));
                tuple_source |= matches!(op, Op::TupleWrite(..));
            }
        }
        inherited_capture |= program.captures.iter().flatten().any(|capture| {
            matches!(
                capture,
                CaptureSrc::Shared(Root::Capture(_))
                    | CaptureSrc::Boxed(Root::Capture(_))
                    | CaptureSrc::Snapshot(Operand {
                        place: Place {
                            root: Root::Capture(_),
                            path: 0
                        },
                        mode: Mode::Copy | Mode::Move
                    })
            )
        });
        writeback |= program.writebacks.iter().any(|plan| !plan.is_empty());
    }
    assert!(default_call && inherited_capture && writeback && cleanup && tuple_source);
}

#[test]
fn checked_task_and_branch_bodies_retain_valid_metadata() {
    let program = compile_source(include_str!(
        "../../../tests/fixtures/embedded/programs/vm/native_scalar_loops_preserve_scheduler_turns-01.wzi"
    ));
    assert_eq!(verify_program(&program), Ok(()));
    assert!(
        program
            .bodies
            .iter()
            .flat_map(|body| &body.code)
            .any(|op| matches!(op, Op::Spawn(..)))
    );
}

#[test]
fn invariant_error_reports_internal_context() {
    let error = ExecutionError::InvalidBytecode {
        body: Some(3),
        pc: Some(7),
        invariant: "instruction metadata aligns with code",
    };
    assert_eq!(
        error.to_string(),
        "internal bytecode invariant failed in body 3 at instruction 7: instruction metadata aligns with code"
    );
}

#[test]
fn declarations_reject_capture_arity_storage_and_missing_sites() {
    let source = "fn main() {\n let n = 1\n let f = fn() -> Int { n }\n let x = f()\n}";
    let mut missing_site = compile_source(source);
    missing_site.closure_bodies.clear();
    assert!(matches!(
        verify(&missing_site),
        Err(ExecutionError::InvalidBytecode {
            invariant: "a closure body is registered at its site",
            ..
        })
    ));
    for storage in [false, true] {
        let mut program = compile_source(source);
        let closure = program
            .bodies
            .iter_mut()
            .find(|body| body.site.is_some())
            .unwrap();
        assert_eq!(closure.captures.len(), 1);
        if storage {
            closure.captures[0].storage = crate::vm::code::CaptureStorage::Cell;
        } else {
            closure.captures.clear();
        }
        let error = verify(&program).unwrap_err();
        assert!(
            matches!(
                error,
                ExecutionError::InvalidBytecode {
                    invariant: "a closure capture list agrees with its body's declared arity"
                        | "a closure capture source agrees with its declared storage"
                        | "a capture root lies within its declared arity",
                    ..
                }
            ),
            "{error:?}"
        );
    }
}

#[test]
fn inout_return_initialization_is_declared_without_any_caller() {
    let mut program = program(vec![
        Op::Assign(
            1,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: Mode::Move,
            },
        ),
        Op::Return(1),
    ]);
    let body = &mut program.bodies[0];
    body.registers = 2;
    body.scalar.resize(2, false);
    body.scalar_types.resize(2, None);
    body.params.push(crate::vm::code::ParamDecl {
        mode: crate::vm::code::ParamMode::Inout,
        ownership: crate::vm::code::OwnershipClass::Counted,
    });
    assert_eq!(
        verify(&program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(1),
            invariant: "a register read is definitely initialized"
        })
    );
    program.bodies[0].params[0].mode = crate::vm::code::ParamMode::ByValue;
    assert_eq!(verify(&program), Ok(()));
}

#[test]
fn direct_writebacks_equal_the_declared_inout_set() {
    let source = "fn bump(x: inout Int) { x += 1 }\nfn main() {\n var x = 1\n bump(&x)\n}";
    let mut program = compile_source(source);
    let body = program
        .bodies
        .iter_mut()
        .find(|body| body.name == "bump")
        .unwrap();
    assert_eq!(body.params[0].mode, crate::vm::code::ParamMode::Inout);
    body.params[0].mode = crate::vm::code::ParamMode::ByValue;
    assert!(matches!(
        verify(&program),
        Err(ExecutionError::InvalidBytecode {
            invariant: "a call's writeback set equals its callee's inout declarations",
            ..
        })
    ));
}

#[test]
fn operand_domains_accept_actual_places_and_reject_invalid_modes() {
    let copy = Operand::local(0, Mode::Copy);
    for valid in [Op::Assign(0, copy), Op::Some(0, copy), Op::Load(0, copy)] {
        assert!(valid.uses_operand_domain());
    }
    let borrowed = Operand::local(0, Mode::Borrow);
    let projected = Operand {
        place: Place {
            root: Root::Local(0),
            path: 1,
        },
        ..copy
    };
    assert!(Op::Load(0, projected).uses_operand_domain());
    let capture = Operand::new(Root::Capture(0), Mode::Copy);
    for invalid in [
        Op::Assign(0, borrowed),
        Op::Some(0, borrowed),
        Op::ReadPath(0, borrowed),
        Op::IterElem(0, borrowed, 0),
        Op::Assign(0, capture),
        Op::Store(
            Place {
                root: Root::Local(0),
                path: 1,
            },
            copy,
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 0,
            },
            borrowed,
        ),
    ] {
        let mut candidate = program(vec![Op::Unit(0), invalid, Op::Return(0)]);
        candidate.paths.push(vec![Proj::Field(0)]);
        assert_eq!(
            verify_program(&candidate),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc: Some(1),
                invariant: "an instruction uses its declared operand domain",
            })
        );
    }
}

#[test]
fn leading_empty_path_preserves_nonzero_empty_and_all_legacy_references() {
    let source = Operand::local(0, Mode::Move);
    let mut candidate = program(vec![
        Op::ReadPath(0, source),
        Op::Load(
            0,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 1,
                },
                mode: Mode::Copy,
            },
        ),
        Op::CheckPlace(Root::Local(0), 2),
        Op::Load(
            0,
            Operand {
                place: Place {
                    root: Root::Local(0),
                    path: 0,
                },
                mode: Mode::Move,
            },
        ),
        Op::WritePath(
            Place {
                root: Root::Local(0),
                path: 2,
            },
            source,
        ),
        Op::TupleWrite(
            Root::Local(0),
            1,
            0,
            2,
            crate::vm::code::OwnershipClass::Counted,
        ),
    ]);
    candidate.paths = vec![vec![Proj::Field(2)], vec![], vec![]];
    candidate.writebacks = vec![vec![Writeback {
        param: 0,
        ownership: crate::vm::code::OwnershipClass::Counted,
        source: crate::vm::code::Operand {
            place: crate::vm::code::Place {
                root: Root::Local(0),
                path: 2,
            },
            mode: crate::vm::code::Mode::Move,
        },
        span: Span::new(3, 7),
        return_plan: 0,
    }]];
    let metadata = (
        candidate.bodies[0].spans.clone(),
        candidate.bodies[0].result_ownership.clone(),
        candidate.bodies[0].unwind.clone(),
    );
    candidate.finish_places();
    assert_eq!(
        candidate.paths,
        vec![vec![], vec![Proj::Field(2)], vec![], vec![]]
    );
    assert_eq!(
        candidate.bodies[0].code,
        vec![
            Op::ReadPath(
                0,
                Operand {
                    place: Place {
                        path: 1,
                        ..source.place
                    },
                    ..source
                }
            ),
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 2
                    },
                    mode: Mode::Copy
                }
            ),
            Op::CheckPlace(Root::Local(0), 3),
            Op::Load(
                0,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0
                    },
                    mode: Mode::Move
                }
            ),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 3
                },
                source
            ),
            Op::TupleWrite(
                Root::Local(0),
                2,
                0,
                3,
                crate::vm::code::OwnershipClass::Counted
            ),
        ]
    );
    assert_eq!(candidate.writebacks[0][0].source.place.path, 3);
    assert_eq!(candidate.writebacks[0][0].span, Span::new(3, 7));
    assert_eq!(
        (
            candidate.bodies[0].spans.clone(),
            candidate.bodies[0].result_ownership.clone(),
            candidate.bodies[0].unwind.clone()
        ),
        metadata
    );
    let once = format!("{candidate:?}");
    candidate.finish_places();
    assert_eq!(format!("{candidate:?}"), once);
}

#[test]
fn snapshots_refuse_borrow_and_nonempty_source_places() {
    let source = "fn main() {\n let n = 1\n let f = fn() -> Int { n }\n let x = f()\n}";
    let original = compile_source(source);
    assert_eq!(verify(&original), Ok(()));
    for nonempty in [false, true] {
        let mut candidate = compile_source(source);
        let capture = candidate
            .captures
            .iter_mut()
            .flatten()
            .find_map(|capture| {
                if let CaptureSrc::Snapshot(operand) = capture {
                    Some(operand)
                } else {
                    None
                }
            })
            .expect("immutable captured value has snapshot storage");
        if nonempty {
            capture.place.path = 1;
        } else {
            capture.mode = Mode::Borrow;
        }
        assert!(matches!(
            verify(&candidate),
            Err(ExecutionError::InvalidBytecode {
                invariant: "a snapshot uses an empty place and copy or move mode",
                ..
            })
        ));
    }
}

#[test]
fn a_closure_and_a_default_run_the_plan_of_their_creator() {
    let program = compile_source(COPY_PLANS);
    assert_eq!(verify_program(&program), Ok(()));
    let copy = *program
        .copy_of
        .keys()
        .find(|body| program.body(**body).name == "pick")
        .expect("pick has a Copy body");
    let general = program.copy_of[&copy];
    let (general_pc, general_closure) = closure_op(&program, general);
    let (copy_pc, copy_closure) = closure_op(&program, copy);
    assert_ne!(general_closure, copy_closure);
    for (body, pc, target) in [
        (general, general_pc, copy_closure),
        (copy, copy_pc, general_closure),
    ] {
        let mut changed = compile_source(COPY_PLANS);
        let Op::Closure(dst, _, captures) = changed.bodies[body.0 as usize].code[pc] else {
            unreachable!()
        };
        changed.bodies[body.0 as usize].code[pc] = Op::Closure(dst, target, captures);
        assert_eq!(
            refused(&changed),
            "a closure runs the plan of the body that creates it"
        );
    }
    let main = (0..program.bodies().len())
        .map(|index| BodyId(index as u32))
        .find(|body| program.body(*body).name == "main")
        .unwrap();
    let (pc, default) = program
        .body(main)
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::CallDefault(_, default) => Some((pc, default)),
            _ => None,
        })
        .expect("main fills a default");
    assert!(program.copy_of.contains_key(&default));
    let mut changed = compile_source(COPY_PLANS);
    let Op::CallDefault(dst, _) = changed.bodies[main.0 as usize].code[pc] else {
        unreachable!()
    };
    changed.bodies[main.0 as usize].code[pc] = Op::CallDefault(dst, program.copy_of[&default]);
    assert_eq!(
        refused(&changed),
        "a default runs the plan of the call it fills"
    );
}

#[test]
fn a_call_window_past_the_register_range_is_refused_behind_a_default() {
    let mut changed = compile_source(COPY_PLANS);
    let main = (0..changed.bodies().len())
        .find(|index| changed.bodies[*index].name == "main")
        .unwrap();
    let call = changed.bodies[main]
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(..)))
        .expect("main calls with a default");
    let Op::Call(dst, callee, _, _, writebacks) = changed.bodies[main].code[call] else {
        unreachable!()
    };
    changed.bodies[main].code[call] = Op::Call(dst, callee, u32::MAX, 2, writebacks);
    assert_eq!(
        refused(&changed),
        "a default runs the plan of the call it fills"
    );
}

#[test]
fn a_map_failure_names_the_first_bad_entry_in_key_order() {
    for _ in 0..32 {
        let mut program = compile_source(COPY_PLANS);
        program
            .default_fns
            .insert(BodyId(0), crate::check::types::FnId(u32::MAX));
        program
            .default_fns
            .insert(BodyId(u32::MAX), crate::check::types::FnId(0));
        assert_eq!(
            refused(&program),
            "a default body names an existing function"
        );
    }
}

#[test]
fn a_default_is_received_by_a_call_of_its_function_under_its_plan() {
    let program = compile_source(COPY_PLANS);
    let (wrap, pc, dst, general) = general_default(&program, "wrap");
    assert!(!program.body(wrap).enters_copy(pc + 1));
    let copy = *program
        .copy_of
        .iter()
        .find_map(|(copy, of)| (*of == general).then_some(copy))
        .expect("the default has a Copy body");
    let mut filled = compile_source(COPY_PLANS);
    filled.bodies[wrap.0 as usize].code[pc] = Op::CallDefault(dst, copy);
    assert_eq!(
        refused(&filled),
        "a default runs the plan of the call it fills"
    );
    let pick = program.default_fns[&general];
    let other = (0..program.fns.len() as u32)
        .map(crate::check::types::FnId)
        .find(|function| {
            *function != pick
                && program.body(program.fns[function.0 as usize]).module
                    == program.body(general).module
        })
        .expect("another function in the module");
    let mut split = compile_source(COPY_PLANS);
    split.default_fns.insert(copy, other);
    assert_eq!(
        refused(&split),
        "a default body belongs to its function's module and plan pair"
    );
    let mut renamed = compile_source(COPY_PLANS);
    renamed.default_fns.insert(copy, other);
    renamed.default_fns.insert(general, other);
    assert_eq!(
        refused(&renamed),
        "a default runs the plan of the call it fills"
    );
    let (main, main_pc, _, main_default) = general_default(&program, "main");
    let start = program.body(main).code[main_pc..]
        .iter()
        .find_map(|op| match *op {
            Op::Call(_, Callee::Fn(_), start, ..) => Some(start),
            _ => None,
        })
        .expect("main calls pick");
    let mut outside = compile_source(COPY_PLANS);
    outside.bodies[main.0 as usize].code[main_pc] = Op::CallDefault(start - 1, main_default);
    assert_eq!(
        refused(&outside),
        "a default runs the plan of the call it fills"
    );
    let mut lost = compile_source(COPY_PLANS);
    lost.bodies[main.0 as usize].result_ownership[main_pc] = crate::vm::code::OwnershipClass::None;
    assert_eq!(
        verify_program(&lost),
        Err(ExecutionError::InvalidBytecode {
            body: Some(main.0),
            pc: Some(main_pc as u32),
            invariant: "ownership declarations agree with transferred payloads",
        })
    );
}

#[test]
fn a_copy_closure_map_names_its_site_and_its_general_body() {
    let program = compile_source(COPY_PLANS);
    let (&site, &copy) = program
        .copy_closure_bodies
        .iter()
        .next()
        .expect("a Copy closure");
    let mut moved = compile_source(COPY_PLANS);
    let other = program.copy_of[&copy];
    moved.copy_closure_bodies.insert(site, BodyId(0));
    moved.copy_of.insert(BodyId(0), other);
    assert_ne!(
        program.body(BodyId(0)).site,
        Some((crate::check::types::ModuleId(site.0), site.1))
    );
    assert_eq!(
        refused(&moved),
        "a Copy closure map agrees with its body's site"
    );
    let mut unplanned = compile_source(COPY_PLANS);
    let elsewhere = *program.fns.iter().find(|body| **body != other).unwrap();
    unplanned.copy_of.insert(copy, elsewhere);
    assert_eq!(
        refused(&unplanned),
        "a Copy closure body is planned from its site's general body"
    );
}
