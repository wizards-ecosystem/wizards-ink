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
use crate::execution::CallOwnership;
use crate::interp::value::{Heap, TaskResult, Value as GuestValue, WzList};
use crate::span::Span;
use crate::vm::code::{Body, CaptureSrc, Mode as OperandMode, Operand, Place, Proj, Root};

use super::aggregates::{
    NativeIntMap, NativeIntMapData, PackedAggregate, PackedKind, TreeAggregate, TreeField,
    TreeStorage, packed_node_count_fits, tree_field_count_fits,
};
use super::dataflow::{
    entry_reaches_without_write, op_successors, reaching_writes, unique_reaching_assignment,
};
use super::eligibility::list_index;
use super::fusion::{FusedStruct, fused_struct_projects};
use super::guards::{
    ListGuard, ListGuards, guarded_loop_entries, invalidates_list_root, native_list_guards,
    native_resume_points,
};
use super::helpers::{materialize_tree_construction, take_materialized_slot};
use super::objects::NativeCallFrame;
use super::preparation::{borrowed_list_origin, register_kinds, scalar_kind_at};
use super::regions::{guaranteed_tree_value, loop_regions};
use super::registers::{abnormal_cleanup_publication, initialized_registers, preserved_registers};
use super::sign::SignFacts;
use super::tasks::{NativeScalarClosure, NativeTaskArena};

/// Programs whose loops existing tests run with unchecked list accesses,
/// relative to this crate.
pub(super) const ELIDING_PROGRAMS: [&str; 4] = [
    "../../benchmarks/memory/cow_unique.wzi",
    "tests/fixtures/embedded/programs/vm/native_regions_mutate_unique_integer_lists_with_exact_counters-01.wzi",
    "tests/fixtures/embedded/programs/vm/native_regions_preserve_scheduler_turns_across_vm_exits-01.wzi",
    "tests/fixtures/embedded/programs/vm/native_scalar_regions_cross_generic_vm_boundaries-01.wzi",
];

pub(super) fn returning(value: Type, isa: &dyn isa::TargetIsa) -> cranelift::codegen::ir::Function {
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
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        ..Program::default()
    }
}

/// `node` returns `Struct 77 { leaf() }`; `leaf` returns an empty variant.
pub(super) fn wrapped_call_result() -> Program {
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

pub(super) fn compile_file(path: &std::path::Path) -> Program {
    compile_source(path, std::fs::read_to_string(path).expect("program source"))
}

pub(super) fn compile_source(path: &std::path::Path, source: String) -> Program {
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
    let kinds = regional_kinds(body, program);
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
