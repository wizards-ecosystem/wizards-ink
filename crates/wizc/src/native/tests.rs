mod calls;
mod compile;
mod corpus;
mod eligibility;
mod state;

use super::*;

use std::collections::HashSet;

use cranelift::codegen::ir::UserFuncName;
use cranelift::prelude::{
    Block, FunctionBuilder, FunctionBuilderContext, InstBuilder, Signature, Type, Value, isa, types,
};

use crate::ast::ClosureId;
use crate::check::types::{EnumId, FnId, ModuleId, StructId};
use crate::check::world::Builtin;
use crate::execution::{CallOwnership, FailureCause};
use crate::interp::value::{Heap, TaskResult, Value as GuestValue, WzList};
use crate::span::Span;
use crate::vm::code::{
    Body, CaptureSrc, Mode as OperandMode, Operand, Place, Proj, Root, local_operand,
};

use super::aggregates::{
    NativeIntMap, NativeIntMapData, PackedAggregate, PackedKind, TreeAggregate, TreeArena,
    TreeField, TreeStorage, count_fits_u32,
};
use super::dataflow::{abnormal_cleanup_publication, initialized_registers, owning_registers};
use super::dataflow::{
    entry_reaches_without_write, op_successors, reaching_writes, unique_reaching_assignment,
};
use super::eligibility::list_index;
use super::fusion::{FusedStruct, FusionRun, fused_struct_projects};
use super::guards::{
    ListGuard, ListGuards, guarded_loop_entries, invalidates_list_root, native_list_guards,
    native_resume_points,
};
use super::helpers::{materialize_tree_construction, take_materialized_slot};
use super::objects::NativeCallFrame;
use super::preparation::{borrowed_list_origin, register_kinds, scalar_kind_at};
use super::regions::{guaranteed_tree_value, loop_regions};
use super::sign::SignFacts;
use super::tasks::{NativeScalarClosure, NativeTaskArena, ScalarCapture};

const ELIDING_PROGRAMS: [&str; 4] = [
    "../../benchmarks/memory/cow_unique.wzi",
    "tests/fixtures/embedded/programs/vm/native_regions_mutate_unique_integer_lists_with_exact_counters-01.wzi",
    "tests/fixtures/embedded/programs/vm/native_regions_preserve_scheduler_turns_across_vm_exits-01.wzi",
    "tests/fixtures/embedded/programs/vm/native_scalar_regions_cross_generic_vm_boundaries-01.wzi",
];

pub(super) const SHORT_WITH_BRANCH: &str = "\
fn main() uses io {
    var xs = [1, 2]
    var skipped = 0
    for i in 0..100 {
        if i > 1000 {
            skipped = skipped + 1
        }
        xs[i % 8] = 5
    }
    print(\"{xs[0]} {skipped}\")
}
";

pub(super) const SHORT: &str = "\
fn main() uses io {
    var xs = [1, 2]
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(super) const SHARED_WITH_BRANCH: &str = "\
fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    let ys = xs
    var skipped = 0
    for i in 0..100 {
        if i > 1000 {
            skipped = skipped + 1
        }
        xs[i % 8] = 5
    }
    print(\"{ys[0]} {xs[0]} {ys[7]} {skipped}\")
}
";

pub(super) const SHARED: &str = "\
fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    let ys = xs
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{ys[0]} {xs[0]} {ys[7]}\")
}
";

pub(super) const SUMMED_WITH_BRANCH: &str = "\
fn main() uses io {
    var xs = [1, 2]
    var skipped = 0
    for i in 0..100 {
        let a = i % 4
        let b = i % 3
        if i > 1000 {
            skipped = skipped + 1
        }
        xs[a + b] = 5
    }
    print(\"{xs[0]} {skipped}\")
}
";

pub(super) const SUMMED: &str = "\
fn main() uses io {
    var xs = [1, 2]
    for i in 0..100 {
        let a = i % 4
        let b = i % 3
        xs[a + b] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(super) const NESTED: &str = "\
fn main() uses io {
    var xs = [1, 2]
    var rounds = 0
    for j in 0..3 {
        rounds = rounds + j
        for i in 0..100 {
            xs[i % 8] = 5
        }
    }
    print(\"{xs[0]} {rounds}\")
}
";

pub(super) const SEQUENTIAL: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for k in 0..2 {
        xs.push(k)
    }
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(super) const IN_BOUNDS: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for k in 0..8 {
        xs.push(k)
    }
    var total = 0
    for i in 0..20000 {
        if i % 3 == 0 {
            total = total + xs[i % 8]
        }
        xs[i % 8] = xs[(i + 1) % 8] + 1
    }
    print(\"{total} {xs[0]} {xs[7]}\")
}
";

pub(super) const CONTINUATION: &str = "fn same(values: List<Int>) -> List<Int> {
    values
}

fn bump(n: Int) -> Int {
    n + 1
}

fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    var ys = [0]
    var t = 0
    for i in 0..100 {
        ys = same(xs)
        xs[i % 8] = i
        t = bump(t)
    }
    print(\"{ys[3]} {xs[3]} {t}\")
}
";

#[derive(PartialEq, Eq, Debug)]
pub(super) struct Outcome {
    pub(super) stdout: String,
    pub(super) trap: Option<(String, FailureCause, ModuleId, Span)>,
}

fn returning(value: Type, isa: &dyn isa::TargetIsa) -> cranelift::codegen::ir::Function {
    let mut signature = Signature::new(isa.default_call_conv());
    signature.returns.push(AbiParam::new(types::I64));
    let mut function =
        cranelift::codegen::ir::Function::with_name_signature(UserFuncName::default(), signature);
    let mut context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut function, &mut context);
    let block = builder.create_block();
    builder.switch_to_block(block);
    builder.seal_block(block);
    let result = builder.ins().iconst(value, 1);
    builder.ins().return_(&[result]);
    builder.finalize(isa.frontend_config());
    function
}

pub(super) fn program(code: Vec<Op>, registers: u32) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "test".to_string(),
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
            registers,
            scalar: vec![true; registers as usize],
            scalar_types: vec![Some(ScalarType::Int); registers as usize],
            scalar_results: vec![Some(ScalarType::Int); code.len()],
            result_ownership: vec![crate::vm::code::OwnershipClass::None; code.len()],
            result_scalar: Some(ScalarType::Int),

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        ..Program::default()
    }
}

/// `node` returns `Struct 77 { leaf() }`; `leaf` returns an empty variant.
fn wrapped_call_result() -> Program {
    let mut leaf = program(vec![Op::VariantRef(0, EnumId(0), 1), Op::Return(0)], 1)
        .bodies
        .pop()
        .expect("leaf body");
    leaf.name = "leaf".to_string();
    leaf.scalar = vec![false];
    leaf.scalar_types = vec![None];
    leaf.scalar_results = vec![None; 2];
    leaf.result_scalar = None;
    let mut node = program(
        vec![
            Op::Call(0, Callee::Fn(FnId(0)), 1, 0, 0),
            Op::Assign(1, Operand::local(0, OperandMode::Move)),
            Op::Call(2, Callee::Struct(StructId(77)), 1, 1, 0),
            Op::Return(2),
        ],
        3,
    )
    .bodies
    .pop()
    .expect("node body");
    node.name = "node".to_string();
    node.scalar = vec![false; 3];
    node.scalar_types = vec![None; 3];
    node.scalar_results = vec![None; 4];
    node.result_scalar = None;
    Program {
        bodies: vec![leaf, node],
        fns: vec![BodyId(0)],
        enum_variant_arities: vec![vec![1, 0]],
        ..Program::default()
    }
}

fn compile_file(path: &std::path::Path) -> Program {
    compile_source(path, std::fs::read_to_string(path).expect("program source"))
}

fn compile_source(path: &std::path::Path, source: String) -> Program {
    let module =
        crate::project::analyze_source("main", "main.wzi", source).expect("program analyzes");
    let session = crate::api::Session::from_modules(vec![module], 0).expect("program session");
    assert!(
        session.diagnostics().expect("diagnostics").is_empty(),
        "{} checks",
        path.display()
    );
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    crate::vm::compile(&session.checked, &units)
        .unwrap_or_else(|error| panic!("{}: {error:?}", path.display()))
}

pub(super) fn native_instructions(program: &Program, index: usize) -> Vec<bool> {
    let direct_bodies = direct_body_candidates(program, &vec![false; program.bodies.len()]);
    let body = &program.bodies[index];
    let kinds = region_register_kinds(body, program);
    let ownership = crate::vm::memory::OwnershipFlow::new(program, body);
    body.code
        .iter()
        .copied()
        .enumerate()
        .map(|(pc, _)| {
            op_is_native(
                pc,
                body,
                &kinds,
                program,
                &direct_bodies,
                direct_bodies[index],
                &ownership.state_before(program, body, pc),
            )
        })
        .collect()
}

pub(super) fn compile(source: &str) -> (crate::check::Checked, Program) {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string())
            .expect("the fixture analyzes"),
    ])
    .expect("the prelude loads");
    let checked = crate::project::check_modules(&modules, 0).expect("the fixture checks");
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "the fixture checks cleanly"
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("the fixture compiles");
    (checked, program)
}

/// The VM's outcome and the native run's transitions, once both agree on the output and any trap.
pub(super) fn compare(
    program: &Program,
    checked: &crate::check::Checked,
    native: &NativeProgram,
) -> (Outcome, NativeTransitions) {
    let vm = run(program, checked, None);
    reset_transitions();
    let natively = run(program, checked, Some(native));
    let transitions = transitions();
    assert_eq!(natively, vm);
    (vm, transitions)
}

fn run(
    program: &Program,
    checked: &crate::check::Checked,
    native: Option<&NativeProgram>,
) -> Outcome {
    let main = checked.main_fn().expect("main");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let result = match native {
        Some(native) => crate::vm::Vm::new_native(program, checked, &mut driver, native)
            .expect("native vm")
            .call_named_fn(main),
        None => crate::vm::Vm::new(program, checked, &mut driver)
            .expect("vm")
            .call_named_fn(main),
    };
    drop(driver);
    Outcome {
        stdout: String::from_utf8(stdout).expect("utf-8"),
        trap: result
            .err()
            .map(|panic| (panic.message, panic.cause, panic.module, panic.span)),
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn copyable_generic_bodies_share_their_lists_on_both_tiers() {
    let run = |source: &str, native: bool| {
        let module = crate::project::analyze_source("main", "main.wzi", source.into()).unwrap();
        let modules = crate::project::with_prelude(vec![module]).unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units: Vec<_> = modules
            .iter()
            .map(crate::project::ModuleData::unit)
            .collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let compiled = crate::native::NativeProgram::compile(&program).unwrap();
        let launch = crate::authority::Launch::unflagged(&checked);
        let profile = crate::execution::ExecutionProfile::default();
        let mut driver =
            crate::runtime::SimulationDriver::with_profile(crate::interp::eval::TEST_SEED, profile);
        crate::native::reset_transitions();
        crate::interp::heap::reset_counters();
        let tier = native.then_some(crate::vm::NativeTier {
            program: &program,
            native: &compiled,
        });
        let outcome = crate::vm::run_main_on(&checked, &units, &launch, &mut driver, profile, tier);
        assert_eq!((outcome.code, outcome.failure), (0, None));
        let clones = crate::interp::heap::counters().cow_clones;
        crate::interp::heap::stop_counters();
        (driver.stdout.clone(), clones, crate::native::transitions())
    };
    let letters = "fn letters() -> List<String> {\n    var cs = List<String>()\n    for _ in 0..32 {\n        cs.push(\"x\")\n    }\n    cs\n}\n\nfn one(x: String) -> Int {\n    x.byte_count()\n}\n\n";
    let window = format!(
        "{letters}fn window<T>(xs: List<T>, i: Int) -> Int {{\n    xs[i..(i + 1)].len()\n}}\n\nfn main() uses io {{\n    let cs = letters()\n    var total = 0\n    for i in 0..32 {{\n        total += window(cs, i)\n    }}\n    print(\"{{total}}\")\n}}\n"
    );
    let mapped = format!(
        "{letters}fn main() uses io {{\n    let cs = letters()\n    var total = 0\n    for _ in 0..32 {{\n        total += cs.map(one).len()\n    }}\n    print(\"{{total}}\")\n}}\n"
    );
    let ints = "fn bump(x: Int) -> Int {\n    x + 1\n}\n\nfn main() uses io {\n    var xs: List<Int> = []\n    for i in 0..32 {\n        xs.push(i)\n    }\n    var total = 0\n    for _ in 0..32 {\n        total += xs.map(bump).len()\n    }\n    print(\"{total}\")\n}\n";
    for (source, printed) in [
        (window.as_str(), "32\n"),
        (&mapped, "1024\n"),
        (ints, "1024\n"),
    ] {
        for native in [false, true] {
            let (stdout, clones, _) = run(source, native);
            assert_eq!((stdout.as_str(), clones), (printed, 0), "native: {native}");
        }
    }
    let (_, _, transitions) = run(ints, true);
    assert!(transitions.region_starts > transitions.vm_fallbacks);
}
