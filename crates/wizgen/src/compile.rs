use std::collections::{HashMap, HashSet};

use cranelift::codegen::cursor::{Cursor, FuncCursor};
use cranelift::codegen::ir::{
    BlockArg, DataFlowGraph, FuncRef, Function, GlobalValue, GlobalValueData, Inst,
    InstructionData, MemFlagsData, Opcode, UserFuncName, ValueDef,
};
use cranelift::frontend::Switch;
use cranelift::module::{DataDescription, FuncId, Linkage, Module};
use cranelift::prelude::{
    AbiParam, Block, FunctionBuilder, InstBuilder, Signature, Type, Value, isa, types,
};

use crate::SlotTag;
use wizir::code::Program;
use wizir::code::{
    Body, BodyId, Callee, Mode as OperandMode, Op, Proj, binary, constant, local_operand,
    local_place, operand, unary,
};

use super::dataflow::{abnormal_cleanup_publication, initialized_registers, owning_registers};
use super::dataflow::{op_successors, unique_reaching_assignment};
use super::eligibility::{
    DirectParameterKind, cleanup_needs_runtime, fallthrough_only, field_path, list_index,
};
use super::emit::{
    EmitContext, Targets, direct_scalar_kind_at, emit_int_list_guard, emit_op, emit_vm_fallback,
    store_exit,
};
use super::fusion::{FusedStruct, FusionRun, fused_struct_projects};
use super::guarded_returns::DirectGuardedReturn;
use super::guards::{ListGuards, guarded_loop_entries, native_list_guards, native_resume_points};
use super::registers::{DirectEntry, NativeRegisterInit, NativeRegisters, native_regs};
use super::sign::{RangeGuards, SignFacts};
use super::{EXIT_PC, EXIT_STATUS, NATIVE_FRAME_SETUP, STATUS_INVALID_PC, ScalarType};
use super::{continuation, helpers, hosted};

pub(super) struct BodyCompile<'direct_functions> {
    pub(super) id: BodyId,
    pub(super) function: cranelift::module::FuncId,
    pub(super) direct_functions: &'direct_functions [Option<cranelift::module::FuncId>],
    pub(super) machine_stride: usize,
    pub(super) direct_entry: bool,
    pub(super) standalone: bool,
    pub(super) channel_retirements: bool,
    /// Where the direct entry hands its frame to the resumable entry, which must resume there.
    pub(super) handoffs: &'direct_functions [usize],
    pub(super) body: &'direct_functions Body,
    pub(super) program: &'direct_functions Program,
    pub(super) direct_parameter_kinds: &'direct_functions [Vec<DirectParameterKind>],
    pub(super) block_results: &'direct_functions [bool],
    pub(super) guarded_returns: &'direct_functions [Vec<DirectGuardedReturn>],
    pub(super) kinds: &'direct_functions [Option<ScalarType>],
    pub(super) native: &'direct_functions [bool],
    pub(super) entries: &'direct_functions [bool],
    pub(super) direct: bool,
}

pub(super) struct CompiledFunction {
    pub(super) handoffs: Vec<usize>,
    pub(super) frame: usize,
    pub(super) guard_regions: Vec<Option<u32>>,
}

struct FusedInstructions {
    structs: Vec<Option<FusedStruct>>,
    list_reads: Vec<bool>,
    skipped: Vec<bool>,
}

struct BodyAnalysis {
    sign: SignFacts,
    guards: RangeGuards,
    list_guards: ListGuards,
    aliasable: Vec<bool>,
    resumable: Vec<bool>,
    retire_checks: Vec<bool>,
    guarded_entries: Vec<bool>,
    fused: FusedInstructions,
    initialized: Vec<Option<Vec<bool>>>,
    owners: Vec<Vec<bool>>,
    published: Vec<Vec<bool>>,
    unwind: Vec<Vec<bool>>,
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

/// Each runtime helper once: the field native code calls it by, and the function, whose name
/// is the symbol `wizexec` exports and the JIT resolves to its address.
macro_rules! native_helpers {
    ($($field:ident: $scope:ident::$function:ident as fn($($argument:tt),*) $(-> $result:tt)?;)*) => {
        pub(super) struct NativeHelpers {
            $($field: FuncId,)*
        }

        #[derive(Clone, Copy)]
        pub(super) struct NativeHelperRefs {
            $(pub(super) $field: FuncRef,)*
        }

        pub(super) fn declare_helpers(module: &mut dyn Module) -> Result<NativeHelpers, String> {
            Ok(NativeHelpers {
                $($field: import(
                    module,
                    stringify!($function),
                    $scope::$function as unsafe extern "C" fn($($argument),*) $(-> $result)?,
                )?,)*
            })
        }

        pub(super) fn helper_symbols() -> Vec<(&'static str, *const u8)> {
            vec![$((stringify!($function), $scope::$function as *const u8),)*]
        }

        fn declare_helper_refs(
            module: &mut dyn Module,
            helpers: &NativeHelpers,
            builder: &mut FunctionBuilder<'_>,
        ) -> NativeHelperRefs {
            NativeHelperRefs {
                $($field: module.declare_func_in_func(helpers.$field, builder.func),)*
            }
        }
    };
}

native_helpers! {
    construct_project: helpers::wizzy_native_construct_project_struct as fn(_, _, _, _, _, _, _) -> _;
    field: helpers::wizzy_native_field as fn(_, _, _, _, _, _) -> _;
    check_fields: helpers::wizzy_native_check_fields as fn(_, _, _, _) -> _;
    write_fields: helpers::wizzy_native_write_fields as fn(_, _, _, _, _, _) -> _;
    list_push: helpers::wizzy_native_list_push as fn(_, _, _, _, _) -> _;
    clone_object: helpers::wizzy_native_clone_object as fn(_, _, _) -> _;
    equality: helpers::wizzy_native_equality as fn(_, _, _, _, _) -> _;
    list_read: helpers::wizzy_native_read_index as fn(_, _, _, _, _, _) -> _;
    list_construct: helpers::wizzy_native_list_construct as fn(_, _, _, _) -> _;
    map_new: helpers::wizzy_native_map_new as fn(_, _) -> _;
    map_construct: helpers::wizzy_native_map_construct as fn(_, _, _, _) -> _;
    map_read: helpers::wizzy_native_map_read as fn(_, _, _, _, _) -> _;
    map_write: helpers::wizzy_native_map_write as fn(_, _, _, _, _) -> _;
    is_variant: helpers::wizzy_native_is_variant as fn(_, _, _, _, _) -> _;
    release: helpers::wizzy_native_release as fn(_, _) -> _;
    shadow_release: helpers::wizzy_native_shadow_release as fn(_, _, _) -> _;
    retirements_pending: helpers::wizzy_native_retirements_pending as fn() -> _;
    closure: helpers::wizzy_native_closure as fn(_, _, _, _) -> _;
    iter_len: helpers::wizzy_native_iter_len as fn(_, _, _) -> _;
    iter_advance: helpers::wizzy_native_iter_advance as fn(_, _, _) -> _;
    iter_element: helpers::wizzy_native_iter_element as fn(_, _, _, _) -> _;
    iter_take: hosted::wizzy_native_iter_take as fn(_, _) -> _;
    task_join: helpers::wizzy_native_task_join as fn(_, _, _) -> _;
    block_construct: helpers::wizzy_native_block_construct as fn(_, _, _, _, _, _, _, _, _) -> _;
    block_release: helpers::wizzy_native_block_release as fn(_);
    stage_call: continuation::wizzy_native_stage_call as fn(_, _, _, _, _, _, _, _, _, _, _, _);
    spawn: continuation::wizzy_native_spawn as fn(_, _, _, _) -> _;
    text: hosted::wizzy_native_text as fn(_, _, _) -> _;
    concat: hosted::wizzy_native_concat as fn(_, _, _, _) -> _;
    format: hosted::wizzy_native_format as fn(_, _, _, _) -> _;
    builtin: hosted::wizzy_native_builtin as fn(_, _, _, _, _, _) -> _;
    decompose: hosted::wizzy_native_decompose as fn(_, _) -> _;
    indexed_place: hosted::wizzy_native_indexed_place as fn(_, _) -> _;
    cell_place: hosted::wizzy_native_cell_place as fn(_, _) -> _;
    function_ref: hosted::wizzy_native_function_ref as fn(_, _) -> _;
    numeric: hosted::wizzy_native_numeric as fn(_, _) -> _;
    option_some: hosted::wizzy_native_some as fn(_, _) -> _;
    capture_closure: hosted::wizzy_native_capture_closure as fn(_, _) -> _;
    write_place: hosted::wizzy_native_write_place as fn(_, _) -> _;
    slice: hosted::wizzy_native_slice as fn(_, _, _, _, _) -> _;
    panic: hosted::wizzy_native_panic as fn(_, _, _) -> _;
}

/// A helper's import, whose signature is derived from the Rust function's own type.
fn import<F: HelperAbi + Copy>(
    module: &mut dyn Module,
    name: &str,
    _: F,
) -> Result<FuncId, String> {
    let signature = F::signature(module);
    module
        .declare_function(name, Linkage::Import, &signature)
        .map_err(|error| error.to_string())
}

trait HelperAbi {
    fn signature(module: &dyn Module) -> Signature;
}

impl<R: HelperReturn> HelperAbi for unsafe extern "C" fn() -> R {
    fn signature(module: &dyn Module) -> Signature {
        let mut signature = module.make_signature();
        signature.returns.extend(R::abi().map(AbiParam::new));
        signature
    }
}

trait HelperArgument {
    fn abi(pointer: Type) -> Type;
}

impl HelperArgument for u32 {
    fn abi(_: Type) -> Type {
        types::I32
    }
}

impl HelperArgument for i64 {
    fn abi(_: Type) -> Type {
        types::I64
    }
}

impl<T> HelperArgument for *mut T {
    fn abi(pointer: Type) -> Type {
        pointer
    }
}

impl<T> HelperArgument for *const T {
    fn abi(pointer: Type) -> Type {
        pointer
    }
}

trait HelperReturn {
    fn abi() -> Option<Type>;
}

impl HelperReturn for i32 {
    fn abi() -> Option<Type> {
        Some(types::I32)
    }
}

impl HelperReturn for () {
    fn abi() -> Option<Type> {
        None
    }
}

macro_rules! helper_abi {
    ($($argument:ident),+) => {
        impl<$($argument: HelperArgument,)+ R: HelperReturn> HelperAbi
            for unsafe extern "C" fn($($argument),+) -> R
        {
            fn signature(module: &dyn Module) -> Signature {
                let pointer = module.target_config().pointer_type();
                let mut signature = module.make_signature();
                $(signature.params.push(AbiParam::new($argument::abi(pointer)));)+
                signature.returns.extend(R::abi().map(AbiParam::new));
                signature
            }
        }
    };
}

helper_abi!(A);
helper_abi!(A, B);
helper_abi!(A, B, C);
helper_abi!(A, B, C, D);
helper_abi!(A, B, C, D, E);
helper_abi!(A, B, C, D, E, F);
helper_abi!(A, B, C, D, E, F, G);
helper_abi!(A, B, C, D, E, F, G, H, I);
helper_abi!(A, B, C, D, E, F, G, H, I, J, K, L);

pub(super) fn compile_body(
    module: &mut dyn Module,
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
    Ok(CompiledFunction {
        handoffs,
        frame: frame + NATIVE_FRAME_SETUP,
        guard_regions,
    })
}

/// State, fuel, allowance, each argument (value, and tag if tagged), callee window, exit record; returns the result and its tag with the fuel left above it.
pub(super) fn direct_signature(module: &dyn Module, kinds: &[DirectParameterKind]) -> Signature {
    let pointer = module.target_config().pointer_type();
    let mut signature = Signature::new(isa::CallConv::Tail);
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(types::I32));
    signature.params.push(AbiParam::new(types::I32));
    for kind in kinds {
        signature.params.push(AbiParam::new(types::I64));
        if !matches!(kind, DirectParameterKind::Scalar(_)) {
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
    // A speculative guard can fail even when no indexed access runs. Only
    // the tier that can resume the region on the VM may use that strategy.
    let list_guards = if plan.standalone {
        ListGuards::checked(body)
    } else {
        native_list_guards(body, program, native, &sign)
    };
    let aliasable = aliasable_registers(body);
    let mut resumable = native_resume_points(body, native, entries);
    for (pc, op) in body.code.iter().enumerate() {
        if native[pc]
            && (matches!(*op, Op::Cleanup(_, index) if cleanup_needs_runtime(body, program, index))
                || matches!(*op, Op::MapLit(_, _, _, true))
                || (plan.standalone && matches!(*op, Op::Call(_, Callee::Builtin(_), _, _, _))))
        {
            resumable[pc + 1] = true;
        }
    }
    for &pc in plan.handoffs {
        resumable[pc] = true;
    }
    let retire_checks = retirement_checks(plan, &resumable);
    for (resumable, check) in resumable.iter_mut().zip(&retire_checks) {
        *resumable |= *check;
    }
    let guarded_entries = guarded_loop_entries(body, native, &resumable, &list_guards);
    let fused = fused_instructions(plan);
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
        retire_checks,
        guarded_entries,
        fused,
        initialized,
        owners: preserved,
        published,
        unwind,
    })
}

fn declare_field_paths(
    module: &mut dyn Module,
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
        let (Op::Load(_, operand!(_, path, _))
        | Op::CheckPlace(_, path)
        | Op::WritePath(local_place!(_, path), _)) = *op
        else {
            continue;
        };
        if !native[pc] || field_paths.contains_key(&path) {
            continue;
        }
        let Some(fields) = field_path(program, path) else {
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
        field_paths.insert(path, (global, count));
    }
    Ok(field_paths)
}

fn emit_function(
    mut builder: FunctionBuilder<'_>,
    module: &mut dyn Module,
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
    let targets = Targets {
        blocks: &body_blocks.blocks,
        preheaders: &body_blocks.preheaders,
        guarded: &body_blocks.guarded,
        regions: &analysis.list_guards.regions,
    };
    builder.switch_to_block(entry);
    builder.append_block_params_for_function_params(entry);
    let state = builder.block_params(entry)[0];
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
    let context = EmitContext {
        state,
        regs: &regs,
        exit,
        helpers: helper_refs,
        body,
        guarded_lists: &analysis.list_guards.lists,
        guarded_borrows: &analysis.list_guards.borrows,
        aliasable: &analysis.aliasable,
        sign: &analysis.sign,
        guards: &analysis.guards,
        program: plan.program,
        field_paths,
        direct_parameter_kinds,
        block_results: plan.block_results,
        guarded_returns: plan.guarded_returns,
        owners: &analysis.owners,
        kinds: plan.kinds,
        fused_structs: &analysis.fused.structs,
        fused_list_reads: &analysis.fused.list_reads,
        direct_functions: &direct_functions,
        allowance,
        machine_stride: plan.machine_stride,
        direct: plan.direct,
        standalone: plan.standalone,
        loans: plan.standalone && plan.body.has_linear(),
        channel_retirements: plan.channel_retirements,
        retire_checks: &analysis.retire_checks,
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
    drop(analysis.initialized);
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

/// Where compiled code must first run the channel closes queued so far: at each place it resumes,
/// and after any instruction that can release a value. A run of scalar arithmetic and jumps
/// releases nothing, so the queue the previous check left empty is still empty after it.
#[expect(
    clippy::unnested_or_patterns,
    reason = "the vm::code pattern macros expand to or-patterns; expanding them here would repeat their lists"
)]
fn retirement_checks(plan: &BodyCompile<'_>, resumable: &[bool]) -> Vec<bool> {
    let BodyCompile {
        body,
        program,
        native,
        ..
    } = *plan;
    let mut checks = vec![false; body.code.len()];
    if !plan.channel_retirements {
        return checks;
    }
    let scalar_only = |op: Op| {
        matches!(
            op,
            constant!(_)
                | binary!(_, _, _)
                | unary!(_, _)
                | Op::Jump(_)
                | Op::BackEdge(_)
                | Op::IncrementInt(..)
                | Op::JumpIfFalse(..)
                | Op::JumpIfTrue(..)
                | Op::JumpIfIntGe(..)
        ) && native_regs(op, program)
            .into_iter()
            .all(|reg| body.typing.scalar[reg as usize])
    };
    checks[0] = native[0];
    for (pc, op) in body.code.iter().copied().enumerate() {
        if resumable[pc] {
            checks[pc] |= native[pc];
        }
        if scalar_only(op) {
            continue;
        }
        for successor in op_successors(body, pc) {
            if let Some(check) = checks.get_mut(successor) {
                *check |= native[successor];
            }
        }
    }
    checks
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
        kinds,
        native,
        entries,
        direct,
        ..
    } = *plan;
    if plan.channel_retirements {
        return FusedInstructions {
            structs: vec![None; body.code.len()],
            list_reads: vec![false; body.code.len()],
            skipped: vec![false; body.code.len()],
        };
    }
    // A direct body builds each block through its construction helper, which struct fusion does not describe.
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
    let mut skipped = struct_skipped;
    let list_reads = fuse_list_reads(plan, &mut covered, &mut skipped);
    FusedInstructions {
        structs: fused_structs,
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
            .is_some_and(|param| param.mode == wizir::code::ParamMode::Inout)
    };
    let live_in = wizir::memory::live_in(program, body);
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
            standalone: plan.standalone,
            direct_entry: direct_entry.then(|| DirectEntry {
                fuel: params[1],
                arguments: &params[3..params.len() - 2],
                kinds: &direct_parameter_kinds[body_id.0 as usize],
            }),
        },
    )
}

fn declare_direct_functions(
    module: &mut dyn Module,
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
            && !body.cells.contains(&src)
            && !body.cells.contains(&dst)
            && list_index(program, path).is_some()
            && body.code[pc + 1] == Op::Release(src)
            && dst != src
            && fallthrough_only(body, pc + 1)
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
            Op::Jump(target) | Op::BackEdge(target) | Op::IncrementInt(_, target) => {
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
            | Op::Call(
                _,
                Callee::Fn(_) | Callee::Dictionary(_) | Callee::Value(_) | Callee::Bound(..),
                _,
                _,
                _,
            )
            | Op::CallDefault(..)
            | Op::ConstRef(..)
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
    leaders
}

fn loop_headers(body: &Body) -> Vec<bool> {
    let mut headers = vec![false; body.code.len()];
    for (pc, op) in body.code.iter().copied().enumerate() {
        if let Op::Jump(target)
        | Op::BackEdge(target)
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
