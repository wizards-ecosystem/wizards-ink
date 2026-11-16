use std::collections::{HashMap, HashSet};

use cranelift::codegen::cursor::{Cursor, FuncCursor};
use cranelift::codegen::ir::{
    BlockArg, DataFlowGraph, FuncRef, Function, GlobalValue, GlobalValueData, Inst,
    InstructionData, MemFlagsData, Opcode, StackSlot, StackSlotData, StackSlotKind, UserFuncName,
    ValueDef,
};
use cranelift::frontend::Switch;
use cranelift::jit::JITModule;
use cranelift::module::{DataDescription, Linkage, Module};
use cranelift::prelude::{
    AbiParam, Block, FunctionBuilder, InstBuilder, Signature, Type, Value, isa, types,
};

use crate::vm::Program;
use crate::vm::code::{
    Body, BodyId, Callee, Mode as OperandMode, Op, Proj, Reg, local_operand, operand,
};

use super::aggregates::TreeSchema;
use super::dataflow::unique_reaching_assignment;
use super::dataflow::{abnormal_cleanup_publication, initialized_registers, owning_registers};
use super::eligibility::{DirectParameterKind, field_path, list_index};
use super::emit::{
    EmitContext, RegionMarks, Targets, direct_scalar_kind_at, emit_int_list_guard, emit_op,
    emit_vm_fallback, store_exit,
};
use super::escape::{StackUse, region_plan, region_sites, stack_plan};
use super::fusion::{
    FusedAggregatePair, FusedStruct, FusedTreeWrapper, FusionRun, fused_aggregate_pairs,
    fused_struct_projects, fused_tree_wrappers,
};
use super::guarded_returns::DirectGuardedReturn;
use super::guards::{ListGuards, guarded_loop_entries, native_list_guards, native_resume_points};
use super::registers::{DirectEntry, NativeRegisterInit, NativeRegisters};
use super::sign::{RangeGuards, SignFacts};
use super::state::{STATE_TREE_VIEW, TREE_FIELDS};
use super::{
    AGGREGATE_PAIR_HELPER, CLONE_HELPER, CLOSURE_HELPER, COUNT_STACK_VALUE_HELPER, ENUM_HELPER,
    EXIT_PC, EXIT_STATUS, Experiment, FIELD_HELPER, IS_VARIANT_HELPER, ITER_ELEMENT_HELPER,
    ITER_LEN_HELPER, LIST_NEW_HELPER, LIST_PUSH_HELPER, LIST_READ_HELPER, LIST_WRITE_HELPER,
    MAP_NEW_HELPER, MAP_READ_HELPER, MAP_WRITE_HELPER, NATIVE_FRAME_SETUP, NativeFn,
    REGION_RESET_HELPER, RELEASE_HELPER, SPAWN_HELPER, STAGE_CALL_HELPER, STATUS_INVALID_PC,
    STRUCT_HELPER, STRUCT_PROJECT_HELPER, ScalarType, TASK_JOIN_HELPER, TREE_CONSTRUCT_HELPER,
};

pub(super) struct CompiledBody {
    pub(super) entry: NativeFn,
    pub(super) registers: u32,
    pub(super) result: Option<ScalarType>,
    pub(super) complete: bool,
    pub(super) closure_complete: bool,
    pub(super) captures: Vec<ScalarType>,
    pub(super) capture_preloads: Vec<(Reg, usize)>,
    pub(super) entries: Vec<bool>,
    pub(super) guard_regions: Vec<Option<u32>>,
}

pub(super) struct NativeHelpers {
    construct_struct: cranelift::module::FuncId,
    pub(super) construct_project: cranelift::module::FuncId,
    construct_enum: cranelift::module::FuncId,
    construct_pair: cranelift::module::FuncId,
    field: cranelift::module::FuncId,
    pub(super) list_push: cranelift::module::FuncId,
    clone_object: cranelift::module::FuncId,
    list_read: cranelift::module::FuncId,
    pub(super) list_write: cranelift::module::FuncId,
    list_new: cranelift::module::FuncId,
    map_new: cranelift::module::FuncId,
    map_read: cranelift::module::FuncId,
    map_write: cranelift::module::FuncId,
    is_variant: cranelift::module::FuncId,
    pub(super) release: cranelift::module::FuncId,
    closure: cranelift::module::FuncId,
    iter_len: cranelift::module::FuncId,
    iter_element: cranelift::module::FuncId,
    task_join: cranelift::module::FuncId,
    tree_construct: cranelift::module::FuncId,
    stage_call: cranelift::module::FuncId,
    spawn: cranelift::module::FuncId,
    region_reset: cranelift::module::FuncId,
    count_stack_value: cranelift::module::FuncId,
}

#[derive(Clone, Copy)]
pub(super) struct NativeHelperRefs {
    pub(super) construct_struct: FuncRef,
    pub(super) construct_project: FuncRef,
    pub(super) construct_enum: FuncRef,
    pub(super) construct_pair: FuncRef,
    pub(super) field: FuncRef,
    pub(super) list_push: FuncRef,
    pub(super) clone_object: FuncRef,
    pub(super) list_read: FuncRef,
    pub(super) list_write: FuncRef,
    pub(super) list_new: FuncRef,
    pub(super) map_new: FuncRef,
    pub(super) map_read: FuncRef,
    pub(super) map_write: FuncRef,
    pub(super) is_variant: FuncRef,
    pub(super) release: FuncRef,
    pub(super) closure: FuncRef,
    pub(super) iter_len: FuncRef,
    pub(super) iter_element: FuncRef,
    pub(super) task_join: FuncRef,
    pub(super) tree_construct: FuncRef,
    pub(super) stage_call: FuncRef,
    pub(super) spawn: FuncRef,
    pub(super) region_reset: FuncRef,
    pub(super) count_stack_value: FuncRef,
}

pub(super) struct BodyCompile<'direct_functions> {
    pub(super) id: BodyId,
    pub(super) function: cranelift::module::FuncId,
    pub(super) direct_functions: &'direct_functions [Option<cranelift::module::FuncId>],
    pub(super) machine_stride: usize,
    pub(super) direct_entry: bool,
    /// Where the direct entry hands its frame to the resumable entry, which must resume there.
    pub(super) handoffs: &'direct_functions [usize],
    pub(super) body: &'direct_functions Body,
    pub(super) program: &'direct_functions Program,
    pub(super) tree_schemas: &'direct_functions [TreeSchema],
    pub(super) tree_schema_tags: &'direct_functions [Vec<u8>],
    pub(super) direct_parameter_kinds: &'direct_functions [Vec<DirectParameterKind>],
    pub(super) tree_results: &'direct_functions [bool],
    pub(super) guarded_returns: &'direct_functions [Vec<DirectGuardedReturn>],
    pub(super) kinds: &'direct_functions [Option<ScalarType>],
    pub(super) native: &'direct_functions [bool],
    pub(super) entries: &'direct_functions [bool],
    pub(super) direct: bool,
    pub(super) tree_read_only: bool,
    pub(super) experiment: Experiment,
}

pub(super) struct CompiledFunction {
    pub(super) handoffs: Vec<usize>,
    pub(super) frame: usize,
    pub(super) guard_regions: Vec<Option<u32>>,
    pub(super) code_size: usize,
    pub(super) sites: super::RegionSites,
}

struct FusedInstructions {
    structs: Vec<Option<FusedStruct>>,
    pairs: Vec<Option<FusedAggregatePair>>,
    tree_wrappers: Vec<Option<FusedTreeWrapper>>,
    list_reads: Vec<bool>,
    skipped: Vec<bool>,
}

struct BodyAnalysis {
    sign: SignFacts,
    guards: RangeGuards,
    list_guards: ListGuards,
    aliasable: Vec<bool>,
    resumable: Vec<bool>,
    guarded_entries: Vec<bool>,
    fused: FusedInstructions,
    initialized: Vec<Option<Vec<bool>>>,
    published: Vec<Vec<bool>>,
    unwind: Vec<Vec<bool>>,
    stack: Vec<StackUse>,
}

struct BodyBlocks {
    blocks: Vec<Block>,
    entry_blocks: Vec<Option<Block>>,
    guarded: Vec<Option<Block>>,
    preheaders: Vec<Option<Block>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Value(Value),
    Constant(i64),
}

pub(super) fn declare_helpers(module: &mut JITModule) -> Result<NativeHelpers, String> {
    let pointer = module.target_config().pointer_type();
    let four_operands = status_signature(module, pointer, 4);
    let construct_project = status_signature(module, pointer, 7);
    let construct_enum = status_signature(module, pointer, 5);
    let construct_pair = status_signature(module, pointer, 10);
    let three_operands = status_signature(module, pointer, 3);
    let two_operands = status_signature(module, pointer, 2);
    let one_operand = status_signature(module, pointer, 1);

    let mut field = module.make_signature();
    field.params.push(AbiParam::new(pointer));
    field.params.push(AbiParam::new(types::I32));
    field.params.push(AbiParam::new(types::I32));
    field.params.push(AbiParam::new(pointer));
    field.params.push(AbiParam::new(types::I32));
    field.params.push(AbiParam::new(types::I32));
    field.returns.push(AbiParam::new(types::I32));

    let mut tree_construct = module.make_signature();
    tree_construct.params.push(AbiParam::new(pointer));
    tree_construct.params.push(AbiParam::new(pointer));
    for _ in 0..5 {
        tree_construct.params.push(AbiParam::new(types::I32));
    }
    tree_construct.returns.push(AbiParam::new(types::I32));

    let mut region_reset = module.make_signature();
    region_reset.params.push(AbiParam::new(pointer));
    region_reset.params.push(AbiParam::new(types::I64));

    let mut count_stack_value = module.make_signature();
    count_stack_value.params.push(AbiParam::new(types::I64));

    let mut stage_call = module.make_signature();
    stage_call.params.push(AbiParam::new(pointer));
    stage_call.params.push(AbiParam::new(pointer));
    for _ in 0..6 {
        stage_call.params.push(AbiParam::new(types::I32));
    }
    stage_call.params.push(AbiParam::new(pointer));
    for _ in 0..3 {
        stage_call.params.push(AbiParam::new(types::I32));
    }

    let mut import = |name: &str, signature: &Signature| {
        module
            .declare_function(name, Linkage::Import, signature)
            .map_err(|error| error.to_string())
    };
    Ok(NativeHelpers {
        construct_struct: import(STRUCT_HELPER, &four_operands)?,
        construct_project: import(STRUCT_PROJECT_HELPER, &construct_project)?,
        construct_enum: import(ENUM_HELPER, &construct_enum)?,
        construct_pair: import(AGGREGATE_PAIR_HELPER, &construct_pair)?,
        field: import(FIELD_HELPER, &field)?,
        list_push: import(LIST_PUSH_HELPER, &four_operands)?,
        clone_object: import(CLONE_HELPER, &two_operands)?,
        list_read: import(LIST_READ_HELPER, &four_operands)?,
        list_write: import(LIST_WRITE_HELPER, &three_operands)?,
        list_new: import(LIST_NEW_HELPER, &one_operand)?,
        map_new: import(MAP_NEW_HELPER, &one_operand)?,
        map_read: import(MAP_READ_HELPER, &four_operands)?,
        map_write: import(MAP_WRITE_HELPER, &four_operands)?,
        is_variant: import(IS_VARIANT_HELPER, &four_operands)?,
        release: import(RELEASE_HELPER, &one_operand)?,
        closure: import(CLOSURE_HELPER, &three_operands)?,
        iter_len: import(ITER_LEN_HELPER, &two_operands)?,
        iter_element: import(ITER_ELEMENT_HELPER, &three_operands)?,
        task_join: import(TASK_JOIN_HELPER, &two_operands)?,
        tree_construct: import(TREE_CONSTRUCT_HELPER, &tree_construct)?,
        stage_call: import(STAGE_CALL_HELPER, &stage_call)?,
        spawn: import(SPAWN_HELPER, &three_operands)?,
        region_reset: import(REGION_RESET_HELPER, &region_reset)?,
        count_stack_value: import(COUNT_STACK_VALUE_HELPER, &count_stack_value)?,
    })
}

pub(super) fn compile_body(
    module: &mut JITModule,
    helpers: &NativeHelpers,
    plan: &BodyCompile<'_>,
) -> Result<CompiledFunction, String> {
    let BodyCompile {
        id: body_id,
        function,
        direct_entry,
        direct_parameter_kinds,
        ..
    } = *plan;
    let analysis = analyze_body(plan)?;
    let sites = region_sites(plan.body, plan.program, plan.native, &analysis.stack);
    let guard_regions = guard_regions(&analysis.list_guards);
    let pointer = module.target_config().pointer_type();
    let signature = if direct_entry {
        direct_signature(module, &direct_parameter_kinds[body_id.0 as usize])
    } else {
        let mut signature = module.make_signature();
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(pointer));
        signature.params.push(AbiParam::new(pointer));
        signature
    };
    let mut context = module.make_context();
    context.func.signature = signature;
    context.func.name = UserFuncName::user(0, function.as_u32());
    let field_paths = declare_field_paths(module, &mut context.func, plan)?;
    let mut function_context = cranelift::frontend::FunctionBuilderContext::new();
    let builder = FunctionBuilder::new(&mut context.func, &mut function_context);
    let handoffs = emit_function(builder, module, helpers, plan, analysis, &field_paths)?;
    simplify_block_graph(&mut context.func);
    module
        .define_function(function, &mut context)
        .map_err(|error| format!("{error:?}"))?;
    let frame = context
        .compiled_code()
        .and_then(|code| code.buffer.frame_layout())
        .map_or(0, |layout| layout.frame_to_fp_offset as usize);
    let code_size = context
        .compiled_code()
        .map_or(0, |code| code.code_buffer().len());
    Ok(CompiledFunction {
        handoffs,
        frame: frame + NATIVE_FRAME_SETUP,
        guard_regions,
        code_size,
        sites,
    })
}

/// State, fuel, allowance, each argument (value, and tag if tagged), callee window, exit record; returns the result and its tag with the fuel left above it.
pub(super) fn direct_signature(module: &JITModule, kinds: &[DirectParameterKind]) -> Signature {
    let pointer = module.target_config().pointer_type();
    let mut signature = Signature::new(isa::CallConv::Tail);
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(types::I32));
    signature.params.push(AbiParam::new(types::I32));
    for kind in kinds {
        signature.params.push(AbiParam::new(types::I64));
        if *kind == DirectParameterKind::Tagged {
            signature.params.push(AbiParam::new(types::I64));
        }
    }
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    signature.returns.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I64));
    signature
}

fn guard_regions(list_guards: &ListGuards) -> Vec<Option<u32>> {
    list_guards
        .regions
        .iter()
        .map(|&region| {
            (!list_guards.guards[region].is_empty())
                .then(|| u32::try_from(region).expect("a body's loop regions fit u32"))
        })
        .collect()
}

fn status_signature(module: &JITModule, pointer: Type, operands: usize) -> Signature {
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(pointer));
    for _ in 0..operands {
        signature.params.push(AbiParam::new(types::I32));
    }
    signature.returns.push(AbiParam::new(types::I32));
    signature
}

fn analyze_body(plan: &BodyCompile<'_>) -> Result<BodyAnalysis, String> {
    let BodyCompile {
        body,
        program,
        native,
        entries,
        ..
    } = *plan;
    let sign = SignFacts::analyze(body, program);
    let guards = RangeGuards::analyze(body, program);
    let list_guards = native_list_guards(body, program, native, &sign);
    let aliasable = aliasable_registers(body);
    let mut resumable = native_resume_points(body, native, entries);
    for &pc in plan.handoffs {
        resumable[pc] = true;
    }
    let guarded_entries = guarded_loop_entries(body, native, &resumable, &list_guards);
    let fused = fused_instructions(plan);
    let stack = if plan.experiment == Experiment::StackSlots {
        let covered: Vec<_> = (0..body.code.len())
            .map(|pc| {
                fused.structs[pc].is_some()
                    || fused.pairs[pc].is_some()
                    || fused.tree_wrappers[pc].is_some()
                    || fused.list_reads[pc]
                    || fused.skipped[pc]
            })
            .collect();
        stack_plan(body, program, plan.kinds, native, entries, &covered)
    } else {
        vec![StackUse::None; body.code.len()]
    };
    let preserved = owning_registers(body, program);
    let initialized = initialized_registers(body, program);
    let unwind = abnormal_cleanup_publication(body, program, &preserved, &initialized)?;
    let published = published_registers(body, program, &preserved, &initialized);
    Ok(BodyAnalysis {
        sign,
        guards,
        list_guards,
        aliasable,
        resumable,
        guarded_entries,
        fused,
        initialized,
        published,
        unwind,
        stack,
    })
}

fn declare_field_paths(
    module: &mut JITModule,
    function: &mut Function,
    plan: &BodyCompile<'_>,
) -> Result<HashMap<u32, (GlobalValue, u32)>, String> {
    let BodyCompile {
        body,
        program,
        native,
        ..
    } = *plan;
    let mut field_paths = HashMap::new();
    for (pc, op) in body.code.iter().enumerate() {
        let Op::Load(_, operand!(_, path, _)) = op else {
            continue;
        };
        if !native[pc] || field_paths.contains_key(path) {
            continue;
        }
        let Some(fields) = field_path(program, *path) else {
            continue;
        };
        let count = u32::try_from(fields.len()).map_err(|_| "field path count exceeds u32")?;
        let bytes = fields
            .len()
            .checked_mul(size_of::<u32>())
            .ok_or("field path byte count overflow")?;
        let mut contents = Vec::with_capacity(bytes);
        for field in fields {
            let Proj::Field(field) = field else {
                unreachable!("a field path projects only fields")
            };
            contents.extend_from_slice(&field.to_ne_bytes());
        }
        let data = module
            .declare_anonymous_data(false, false)
            .map_err(|error| error.to_string())?;
        let mut description = DataDescription::new();
        description.define(contents.into_boxed_slice());
        description.set_align(align_of::<u32>() as u64);
        module
            .define_data(data, &description)
            .map_err(|error| error.to_string())?;
        let global = module.declare_data_in_func(data, function);
        // Data segments are mapped apart from code, so the address is absolute.
        if let GlobalValueData::Symbol { colocated, .. } = &mut function.global_values[global] {
            *colocated = false;
        }
        field_paths.insert(*path, (global, count));
    }
    Ok(field_paths)
}

fn emit_function(
    mut builder: FunctionBuilder<'_>,
    module: &mut JITModule,
    helpers: &NativeHelpers,
    plan: &BodyCompile<'_>,
    analysis: BodyAnalysis,
    field_paths: &HashMap<u32, (GlobalValue, u32)>,
) -> Result<Vec<usize>, String> {
    let entry = builder.create_block();
    let body_blocks = new_body_blocks(&mut builder, plan, &analysis);
    let BodyCompile {
        direct_entry,
        body,
        direct_parameter_kinds,
        ..
    } = *plan;
    let pointer = module.target_config().pointer_type();
    let targets = Targets {
        blocks: &body_blocks.blocks,
        preheaders: &body_blocks.preheaders,
        guarded: &body_blocks.guarded,
        regions: &analysis.list_guards.regions,
    };
    builder.switch_to_block(entry);
    builder.append_block_params_for_function_params(entry);
    let state = builder.block_params(entry)[0];
    let tree_fields = (plan.direct && plan.tree_read_only)
        .then(|| emit_tree_fields_load(&mut builder, state, pointer));
    let params = builder.block_params(entry).to_vec();
    let (register_base, exit) = if direct_entry {
        (params[params.len() - 2], params[params.len() - 1])
    } else {
        (params[1], params[2])
    };
    let allowance = direct_entry.then(|| params[2]);
    let regs = entry_registers(
        &mut builder,
        plan,
        analysis.published,
        analysis.unwind,
        &params,
        register_base,
        exit,
    );
    let helper_refs = declare_helper_refs(module, helpers, &mut builder);
    let direct_functions = declare_direct_functions(module, plan.direct_functions, &mut builder);
    let (marks, stack_slots) = experiment_storage(&mut builder, plan, &analysis.stack, state);
    let context = EmitContext {
        state,
        regs: &regs,
        exit,
        tree_fields,
        helpers: helper_refs,
        body,
        guarded_lists: &analysis.list_guards.lists,
        guarded_borrows: &analysis.list_guards.borrows,
        aliasable: &analysis.aliasable,
        sign: &analysis.sign,
        guards: &analysis.guards,
        program: plan.program,
        field_paths,
        tree_schemas: plan.tree_schemas,
        tree_schema_tags: plan.tree_schema_tags,
        direct_parameter_kinds,
        tree_results: plan.tree_results,
        guarded_returns: plan.guarded_returns,
        kinds: plan.kinds,
        fused_structs: &analysis.fused.structs,
        fused_pairs: &analysis.fused.pairs,
        fused_tree_wrappers: &analysis.fused.tree_wrappers,
        fused_list_reads: &analysis.fused.list_reads,
        direct_functions: &direct_functions,
        allowance,
        machine_stride: plan.machine_stride,
        entries: plan.entries,
        direct: plan.direct,
        marks: &marks,
        stack: &analysis.stack,
        stack_slots: &stack_slots,
    };
    emit_entry_dispatch(
        &mut builder,
        plan,
        &body_blocks,
        &analysis.resumable,
        context,
    );
    emit_resume_entries(
        &mut builder,
        context,
        &body_blocks,
        &analysis.initialized,
        &analysis.guarded_entries,
        &analysis.list_guards,
    );
    emit_instructions(
        &mut builder,
        plan,
        &body_blocks,
        targets,
        context,
        &analysis.fused.skipped,
    )?;
    builder.seal_all_blocks();
    builder.finalize(module.target_config());
    Ok(regs.handoffs.take())
}

/// E-7's arena marks, opened in the entry block, and candidate B's stack slots.
fn experiment_storage(
    builder: &mut FunctionBuilder<'_>,
    plan: &BodyCompile<'_>,
    stack: &[StackUse],
    state: Value,
) -> (RegionMarks, Vec<Option<StackSlot>>) {
    let regions =
        (plan.experiment == Experiment::ArenaRegions).then(|| region_plan(plan.body, plan.program));
    let marks = RegionMarks::declare(builder, regions, plan.body.code.len(), plan.direct_entry);
    marks.enter(builder, state, plan.direct_entry);
    let slots = stack
        .iter()
        .map(|lowered| match *lowered {
            StackUse::Construct { fields } if fields > 0 => Some(builder.create_sized_stack_slot(
                StackSlotData::new(StackSlotKind::ExplicitSlot, fields * 8, 3),
            )),
            _ => None,
        })
        .collect();
    (marks, slots)
}

/// Sealing every block leaves trivial phis, which would carry invariants across a loop back edge.
fn simplify_block_graph(function: &mut Function) {
    fold_constant_branches(function);
    remove_unreachable_blocks(function);
    let entry = function.layout.entry_block();
    loop {
        let edges = incoming_edges(function);
        let mut changed = false;
        let blocks: Vec<_> = function.layout.blocks().collect();
        for block in blocks {
            let Some(incoming) = edges.get(&block).filter(|_| Some(block) != entry) else {
                continue;
            };
            let params = function.dfg.block_params(block).to_vec();
            for (index, param) in params.into_iter().enumerate().rev() {
                let Some(source) = single_incoming_source(function, incoming, index, param) else {
                    continue;
                };
                remove_block_param(function, block, incoming, index, param, source);
                changed = true;
            }
        }
        if !changed {
            return;
        }
    }
}

/// Parameters, which a caller may pass as borrows of one owner, and both ends of every borrow.
fn aliasable_registers(body: &Body) -> Vec<bool> {
    let mut aliasable = vec![false; body.registers as usize];
    aliasable[..body.param_count() as usize].fill(true);
    for op in &body.code {
        if let Op::Load(dst, local_operand!(owner, OperandMode::Borrow)) = *op {
            aliasable[dst as usize] = true;
            aliasable[owner as usize] = true;
        }
    }
    aliasable
}

fn fused_instructions(plan: &BodyCompile<'_>) -> FusedInstructions {
    let BodyCompile {
        body,
        program,
        tree_schemas,
        tree_schema_tags,
        kinds,
        native,
        entries,
        direct,
        ..
    } = *plan;
    // A direct body lowers constructions as trees, which struct and pair fusion do not describe.
    let mut covered = vec![false; body.code.len()];
    let run = FusionRun {
        body,
        native,
        entries,
    };
    let (fused_structs, struct_skipped) = if direct {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    } else {
        fused_struct_projects(run, program, kinds, &mut covered)
    };
    let (fused_pairs, pair_skipped) = if direct {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    } else {
        fused_aggregate_pairs(run, &mut covered)
    };
    let (fused_tree_wrappers, wrapper_skipped) = if direct {
        fused_tree_wrappers(
            run,
            program,
            kinds,
            tree_schemas,
            tree_schema_tags,
            &mut covered,
        )
    } else {
        (vec![None; body.code.len()], vec![false; body.code.len()])
    };
    let mut skipped: Vec<_> = struct_skipped
        .into_iter()
        .zip(pair_skipped)
        .zip(wrapper_skipped)
        .map(|((structure, pair), wrapper)| structure || pair || wrapper)
        .collect();
    let list_reads = fuse_list_reads(plan, &mut covered, &mut skipped);
    FusedInstructions {
        structs: fused_structs,
        pairs: fused_pairs,
        tree_wrappers: fused_tree_wrappers,
        list_reads,
        skipped,
    }
}

fn published_registers(
    body: &Body,
    program: &Program,
    preserved: &[Vec<bool>],
    initialized: &[Option<Vec<bool>>],
) -> Vec<Vec<bool>> {
    let is_inout = |reg: usize| {
        body.params
            .get(reg)
            .is_some_and(|param| param.mode == crate::vm::code::ParamMode::Inout)
    };
    let live_in = crate::vm::memory::live_in(program, body);
    live_in
        .iter()
        .zip(preserved)
        .zip(initialized)
        .map(|((live, preserved), initialized)| {
            live.iter()
                .zip(preserved)
                .enumerate()
                .map(|(reg, (live, preserved))| {
                    let initialized_inout =
                        || is_inout(reg) && initialized.as_ref().is_some_and(|state| state[reg]);
                    *live || *preserved || initialized_inout()
                })
                .collect()
        })
        .collect()
}

fn new_body_blocks(
    builder: &mut FunctionBuilder<'_>,
    plan: &BodyCompile<'_>,
    analysis: &BodyAnalysis,
) -> BodyBlocks {
    let BodyCompile {
        body, direct_entry, ..
    } = *plan;
    let BodyAnalysis {
        resumable,
        guarded_entries,
        ..
    } = analysis;
    let leaders = block_leaders(plan, analysis);
    let mut current = None;
    let blocks: Vec<_> = leaders
        .into_iter()
        .map(|leader| {
            if leader {
                current = Some(builder.create_block());
            }
            current.expect("the first instruction starts a block")
        })
        .collect();
    let entry_blocks: Vec<_> = resumable
        .iter()
        .zip(guarded_entries)
        .map(|(resumable, guarded)| {
            (!direct_entry && (*resumable || *guarded)).then(|| builder.create_block())
        })
        .collect();
    let guarded_blocks: Vec<_> = entry_blocks
        .iter()
        .zip(guarded_entries)
        .map(|(block, guarded)| block.filter(|_| *guarded))
        .collect();
    let headers = loop_headers(body);
    let preheaders: Vec<_> = headers
        .iter()
        .map(|header| header.then(|| builder.create_block()))
        .collect();
    BodyBlocks {
        blocks,
        entry_blocks,
        guarded: guarded_blocks,
        preheaders,
    }
}

fn emit_tree_fields_load(builder: &mut FunctionBuilder<'_>, state: Value, pointer: Type) -> Value {
    let view = builder.ins().iadd_imm_s(state, i64::from(STATE_TREE_VIEW));
    builder
        .ins()
        .load(pointer, MemFlagsData::trusted(), view, TREE_FIELDS)
}

fn entry_registers(
    builder: &mut FunctionBuilder<'_>,
    plan: &BodyCompile<'_>,
    published: Vec<Vec<bool>>,
    unwind: Vec<Vec<bool>>,
    params: &[Value],
    base: Value,
    exit: Value,
) -> NativeRegisters {
    let BodyCompile {
        id: body_id,
        direct_entry,
        body,
        direct_parameter_kinds,
        ..
    } = *plan;
    NativeRegisters::new(
        builder,
        NativeRegisterInit {
            base,
            exit,
            body_id,
            count: body.registers,
            published,
            unwind,
            direct_entry: direct_entry.then(|| DirectEntry {
                fuel: params[1],
                arguments: &params[3..params.len() - 2],
                kinds: &direct_parameter_kinds[body_id.0 as usize],
            }),
        },
    )
}

fn declare_helper_refs(
    module: &mut JITModule,
    helpers: &NativeHelpers,
    builder: &mut FunctionBuilder<'_>,
) -> NativeHelperRefs {
    NativeHelperRefs {
        construct_struct: module.declare_func_in_func(helpers.construct_struct, builder.func),
        construct_project: module.declare_func_in_func(helpers.construct_project, builder.func),
        construct_enum: module.declare_func_in_func(helpers.construct_enum, builder.func),
        construct_pair: module.declare_func_in_func(helpers.construct_pair, builder.func),
        field: module.declare_func_in_func(helpers.field, builder.func),
        list_push: module.declare_func_in_func(helpers.list_push, builder.func),
        clone_object: module.declare_func_in_func(helpers.clone_object, builder.func),
        list_read: module.declare_func_in_func(helpers.list_read, builder.func),
        list_write: module.declare_func_in_func(helpers.list_write, builder.func),
        list_new: module.declare_func_in_func(helpers.list_new, builder.func),
        map_new: module.declare_func_in_func(helpers.map_new, builder.func),
        map_read: module.declare_func_in_func(helpers.map_read, builder.func),
        map_write: module.declare_func_in_func(helpers.map_write, builder.func),
        is_variant: module.declare_func_in_func(helpers.is_variant, builder.func),
        release: module.declare_func_in_func(helpers.release, builder.func),
        closure: module.declare_func_in_func(helpers.closure, builder.func),
        iter_len: module.declare_func_in_func(helpers.iter_len, builder.func),
        iter_element: module.declare_func_in_func(helpers.iter_element, builder.func),
        task_join: module.declare_func_in_func(helpers.task_join, builder.func),
        tree_construct: module.declare_func_in_func(helpers.tree_construct, builder.func),
        stage_call: module.declare_func_in_func(helpers.stage_call, builder.func),
        spawn: module.declare_func_in_func(helpers.spawn, builder.func),
        region_reset: module.declare_func_in_func(helpers.region_reset, builder.func),
        count_stack_value: module.declare_func_in_func(helpers.count_stack_value, builder.func),
    }
}

fn declare_direct_functions(
    module: &mut JITModule,
    direct_functions: &[Option<cranelift::module::FuncId>],
    builder: &mut FunctionBuilder<'_>,
) -> Vec<Option<FuncRef>> {
    direct_functions
        .iter()
        .copied()
        .map(|function| {
            function.map(|function| {
                let reference = module.declare_func_in_func(function, builder.func);
                // The JIT places code anywhere, so a direct call may need more than a near reach.
                builder.func.dfg.ext_funcs[reference].colocated = false;
                reference
            })
        })
        .collect::<Vec<_>>()
}

fn emit_entry_dispatch(
    builder: &mut FunctionBuilder<'_>,
    plan: &BodyCompile<'_>,
    body_blocks: &BodyBlocks,
    resumable: &[bool],
    context: EmitContext<'_>,
) {
    let EmitContext { regs, exit, .. } = context;
    let BodyBlocks {
        blocks,
        entry_blocks,
        preheaders,
        ..
    } = body_blocks;
    let direct_entry = plan.direct_entry;
    if direct_entry {
        builder.ins().jump(preheaders[0].unwrap_or(blocks[0]), &[]);
    } else {
        let invalid = builder.create_block();
        let pc = builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), exit, EXIT_PC);
        let mut dispatch = Switch::new();
        for (pc, block) in entry_blocks.iter().enumerate() {
            if let Some(block) = block.filter(|_| resumable[pc]) {
                dispatch.set_entry(pc as u128, block);
            }
        }
        dispatch.emit(builder, pc, invalid);

        builder.switch_to_block(invalid);
        let status = builder
            .ins()
            .iconst(types::I32, i64::from(STATUS_INVALID_PC));
        store_exit(builder, exit, EXIT_STATUS, status);
        regs.return_control(builder);
    }
}

fn emit_resume_entries(
    builder: &mut FunctionBuilder<'_>,
    context: EmitContext<'_>,
    body_blocks: &BodyBlocks,
    initialized: &[Option<Vec<bool>>],
    guarded_entries: &[bool],
    list_guards: &ListGuards,
) {
    let EmitContext { regs, body, .. } = context;
    let BodyBlocks {
        blocks,
        entry_blocks,
        preheaders,
        ..
    } = body_blocks;
    for (pc, block) in entry_blocks.iter().copied().enumerate() {
        let Some(block) = block else {
            continue;
        };
        builder.switch_to_block(block);
        context.marks.resume(builder, context.state);
        for reg in 0..body.registers {
            if let Some(initialized) = &initialized[pc]
                && initialized[reg as usize]
                && regs.published[pc][reg as usize]
                && let Some(kind) = direct_scalar_kind_at(context, pc, reg)
            {
                let tag = builder.ins().iconst(types::I64, kind.tag());
                let value = regs.value(builder, reg);
                regs.set(builder, reg, value, tag);
            }
        }
        if guarded_entries[pc] {
            for guard in &list_guards.guards[list_guards.regions[pc]] {
                emit_int_list_guard(builder, context, pc, *guard);
            }
        }
        builder
            .ins()
            .jump(preheaders[pc].unwrap_or(blocks[pc]), &[]);
    }
}

fn emit_instructions(
    builder: &mut FunctionBuilder<'_>,
    plan: &BodyCompile<'_>,
    body_blocks: &BodyBlocks,
    targets: Targets<'_>,
    context: EmitContext<'_>,
    skipped: &[bool],
) -> Result<(), String> {
    let BodyCompile { body, native, .. } = *plan;
    let EmitContext { regs, exit, .. } = context;
    let BodyBlocks {
        blocks, preheaders, ..
    } = body_blocks;
    for (pc, op) in body.code.iter().copied().enumerate() {
        if skipped[pc] {
            continue;
        }
        if pc == 0 || blocks[pc - 1] != blocks[pc] {
            if let Some(preheader) = preheaders[pc] {
                builder.switch_to_block(preheader);
                context.marks.open_loop(builder, context.state, pc);
                builder.ins().jump(blocks[pc], &[]);
            }
            builder.switch_to_block(blocks[pc]);
        }
        if native[pc] {
            emit_op(builder, op, pc, targets, context)?;
        } else {
            emit_vm_fallback(builder, regs, exit, pc);
        }
    }
    Ok(())
}

fn fold_constant_branches(function: &mut Function) {
    let blocks: Vec<_> = function.layout.blocks().collect();
    for block in blocks {
        let Some(inst) = function.layout.last_inst(block) else {
            continue;
        };
        let InstructionData::Brif {
            arg,
            blocks: [then, otherwise],
            ..
        } = function.dfg.insts[inst]
        else {
            continue;
        };
        let Some(condition) = iconst_value(&function.dfg, function.dfg.resolve_aliases(arg)) else {
            continue;
        };
        let call = if condition != 0 { then } else { otherwise };
        let pool = &function.dfg.value_lists;
        let target = call.block(pool);
        let arguments: Vec<BlockArg> = call.args(pool).collect();
        function.replace(inst).jump(target, &arguments);
    }
}

fn remove_unreachable_blocks(function: &mut Function) {
    let blocks: Vec<_> = function.layout.blocks().collect();
    let mut reachable = HashSet::new();
    let mut work: Vec<_> = function.layout.entry_block().into_iter().collect();
    while let Some(block) = work.pop() {
        if !reachable.insert(block) {
            continue;
        }
        let dfg = &function.dfg;
        for inst in function.layout.block_insts(block) {
            for call in dfg.insts[inst].branch_destination(&dfg.jump_tables, &dfg.exception_tables)
            {
                work.push(call.block(&dfg.value_lists));
            }
        }
    }
    for block in blocks {
        if reachable.contains(&block) {
            continue;
        }
        while let Some(inst) = function.layout.last_inst(block) {
            function.layout.remove_inst(inst);
        }
        function.layout.remove_block(block);
    }
}

fn incoming_edges(function: &Function) -> HashMap<Block, Vec<(Inst, usize)>> {
    let mut edges: HashMap<Block, Vec<(Inst, usize)>> = HashMap::new();
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            let dfg = &function.dfg;
            for (index, call) in dfg.insts[inst]
                .branch_destination(&dfg.jump_tables, &dfg.exception_tables)
                .iter()
                .enumerate()
            {
                edges
                    .entry(call.block(&dfg.value_lists))
                    .or_default()
                    .push((inst, index));
            }
        }
    }
    edges
}

/// What every edge passes for the parameter, ignoring the parameter passed to itself.
fn single_incoming_source(
    function: &Function,
    incoming: &[(Inst, usize)],
    index: usize,
    param: Value,
) -> Option<Source> {
    let dfg = &function.dfg;
    let mut single = None;
    let trivial = incoming.iter().all(|&(inst, edge)| {
        let call =
            dfg.insts[inst].branch_destination(&dfg.jump_tables, &dfg.exception_tables)[edge];
        let Some(BlockArg::Value(argument)) = call.args(&dfg.value_lists).nth(index) else {
            return false;
        };
        let argument = dfg.resolve_aliases(argument);
        if argument == param {
            return true;
        }
        let source = argument_source(dfg, argument);
        *single.get_or_insert(source) == source
    });
    single.filter(|_| trivial)
}

fn remove_block_param(
    function: &mut Function,
    block: Block,
    incoming: &[(Inst, usize)],
    index: usize,
    param: Value,
    source: Source,
) {
    for &(inst, edge) in incoming {
        let dfg = &mut function.dfg;
        dfg.insts[inst].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables)
            [edge]
            .remove(index, &mut dfg.value_lists);
    }
    let ty = function.dfg.value_type(param);
    function.dfg.remove_block_param(param);
    let replacement = match source {
        Source::Value(value) => value,
        Source::Constant(bits) => FuncCursor::new(function)
            .at_first_insertion_point(block)
            .ins()
            .iconst(ty, bits),
    };
    function.dfg.change_to_alias(param, replacement);
}

fn fuse_list_reads(
    plan: &BodyCompile<'_>,
    covered: &mut [bool],
    skipped: &mut [bool],
) -> Vec<bool> {
    let BodyCompile {
        body,
        program,
        native,
        entries,
        ..
    } = *plan;
    let mut fused_list_reads = vec![false; body.code.len()];
    for pc in 0..body.code.len().saturating_sub(1) {
        let Op::ReadPath(dst, local_operand!(src, path, OperandMode::Copy)) = body.code[pc] else {
            continue;
        };
        if native[pc]
            && native[pc + 1]
            && !covered[pc]
            && !covered[pc + 1]
            && !entries[pc + 1]
            && list_index(program, path).is_some()
            && body.code[pc + 1] == Op::Release(src)
            && dst != src
            && matches!(
                unique_reaching_assignment(body, program, pc, src),
                Some((_, Op::Load(_, operand!(_, 0, OperandMode::Move))))
            )
        {
            fused_list_reads[pc] = true;
            skipped[pc + 1] = true;
            covered[pc] = true;
            covered[pc + 1] = true;
        }
    }
    fused_list_reads
}

fn block_leaders(plan: &BodyCompile<'_>, analysis: &BodyAnalysis) -> Vec<bool> {
    let BodyCompile {
        body,
        native,
        entries,
        ..
    } = *plan;
    let BodyAnalysis {
        resumable,
        guarded_entries,
        fused,
        ..
    } = analysis;
    let mut leaders: Vec<_> = entries
        .iter()
        .zip(guarded_entries)
        .zip(resumable)
        .map(|((entry, guarded), resumable)| *entry || *guarded || *resumable)
        .collect();
    leaders[0] = true;
    for (pc, op) in body.code.iter().copied().enumerate() {
        match op {
            Op::Jump(target) | Op::IncrementInt(_, target) => {
                leaders[target as usize] = true;
                if let Some(leader) = leaders.get_mut(pc + 1) {
                    *leader = true;
                }
            }
            Op::JumpIfFalse(_, target)
            | Op::JumpIfTrue(_, target)
            | Op::JumpIfIntGe(_, _, target) => {
                leaders[target as usize] = true;
                leaders[pc + 1] = true;
            }
            Op::Return(_)
            | Op::Panic(_)
            | Op::Unreachable
            | Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0)
            | Op::Spawn(..) => {
                if let Some(leader) = leaders.get_mut(pc + 1) {
                    *leader = true;
                }
            }
            _ => {}
        }
        if !native[pc] {
            leaders[pc] = true;
            if let Some(leader) = leaders.get_mut(pc + 1) {
                *leader = true;
            }
        }
    }
    for (pc, fused) in fused.tree_wrappers.iter().enumerate() {
        if fused.is_some()
            && let Some(continuation) = leaders.get_mut(pc + 3)
        {
            *continuation = true;
        }
    }
    leaders
}

fn loop_headers(body: &Body) -> Vec<bool> {
    let mut headers = vec![false; body.code.len()];
    for (pc, op) in body.code.iter().copied().enumerate() {
        if let Op::Jump(target)
        | Op::IncrementInt(_, target)
        | Op::JumpIfFalse(_, target)
        | Op::JumpIfTrue(_, target)
        | Op::JumpIfIntGe(_, _, target) = op
            && target as usize <= pc
        {
            headers[target as usize] = true;
        }
    }
    headers
}

fn iconst_value(dfg: &DataFlowGraph, value: Value) -> Option<i64> {
    match dfg.value_def(value) {
        ValueDef::Result(inst, 0) => match dfg.insts[inst] {
            InstructionData::UnaryImm {
                opcode: Opcode::Iconst,
                imm,
            } => Some(imm.bits()),
            _ => None,
        },
        _ => None,
    }
}

fn argument_source(dfg: &DataFlowGraph, argument: Value) -> Source {
    iconst_value(dfg, argument).map_or(Source::Value(argument), Source::Constant)
}
