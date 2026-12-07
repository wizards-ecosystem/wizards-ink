mod calls;
mod compile;
mod dataflow;
mod eligibility;
mod emit;
mod fusion;
mod guarded_returns;
mod guards;
#[cfg(debug_assertions)]
mod invariants;
mod preparation;
mod regions;
mod registers;
mod sign;

use std::collections::HashMap;
use std::mem;
use std::rc::Rc;

use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{FuncId, Linkage, Module, default_libcall_names};
use cranelift::prelude::{AbiParam, Configurable, settings};
use wizexec::native::helpers::{
    clone_object, construct_block_at, construct_closure, construct_project_struct, is_variant,
    iter_element, iter_len, list_new, list_push, list_read, list_write, map_new, map_read,
    map_write, release_block, release_object, select_field_object, task_join,
};
use wizexec::native::tasks::ScalarClosurePlan;
use wizexec::native::{
    BORROWED_TAGS, CLEARED_TAGS, CompiledBody, CompiledParts, CompiledProgram, EXIT_COUNT,
    EXIT_DST, EXIT_FUEL, EXIT_PC, EXIT_START, EXIT_STATUS, EXIT_TAG, EXIT_TARGET, EXIT_TRAP,
    EXIT_TRAP_BODY, EXIT_VALUE, HELPER_SUCCESS, NativeFn, NativeTrapKind, NativeValue, OWNED_TAGS,
    SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BOOL, SLOT_BORROWED, SLOT_FLOAT, SLOT_INT,
    SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT, SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT,
    SLOT_OBJECT, SLOT_OPAQUE, SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT,
    SLOT_SHARED_INT_MAP_BORROWED, SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, SLOT_UNIT, STATUS_CALL,
    STATUS_FINISHED, STATUS_GUARD_FAILED, STATUS_HANDOFF, STATUS_INVALID_PC, STATUS_SPAWN,
    STATUS_VM_FALLBACK, STATUS_YIELDED, SlotTag, aggregates, continuation, helpers, state, tasks,
};

use wizir::code::{Body, BodyId, Callee, Op, Program, Reg, ScalarType};

use compile::{BodyCompile, NativeHelpers, compile_body, declare_helpers, direct_signature};
use eligibility::{
    DirectParameterAnalysis, DirectParameterKind, call_retains_linear_cleanup,
    direct_body_candidates, direct_parameter_analysis, native_capture_kinds,
    native_capture_preloads, op_is_native, region_register_kinds, result_kind, scalar_closure_plan,
};
use guarded_returns::{DirectGuardedReturn, direct_guarded_returns};
use regions::{
    cyclic_instructions, function_recurses, native_computation_entries, native_cycle_entries,
};
use registers::native_regs;

const STRUCT_PROJECT_HELPER: &str = "wizzy_native_construct_project_struct";
const FIELD_HELPER: &str = "wizzy_native_field";
const LIST_PUSH_HELPER: &str = "wizzy_native_list_push";
const CLONE_HELPER: &str = "wizzy_native_clone_object";
const LIST_READ_HELPER: &str = "wizzy_native_list_read";
const LIST_WRITE_HELPER: &str = "wizzy_native_list_write";
const LIST_NEW_HELPER: &str = "wizzy_native_list_new";
const MAP_NEW_HELPER: &str = "wizzy_native_map_new";
const MAP_READ_HELPER: &str = "wizzy_native_map_read";
const MAP_WRITE_HELPER: &str = "wizzy_native_map_write";
const IS_VARIANT_HELPER: &str = "wizzy_native_is_variant";
const RELEASE_HELPER: &str = "wizzy_native_release";
const CLOSURE_HELPER: &str = "wizzy_native_closure";
const ITER_LEN_HELPER: &str = "wizzy_native_iter_len";
const ITER_ELEMENT_HELPER: &str = "wizzy_native_iter_element";
const TASK_JOIN_HELPER: &str = "wizzy_native_task_join";
const BLOCK_CONSTRUCT_HELPER: &str = "wizzy_native_block_construct";
const BLOCK_RELEASE_HELPER: &str = "wizzy_native_block_release";
const STAGE_CALL_HELPER: &str = "wizzy_native_stage_call";
const SPAWN_HELPER: &str = "wizzy_native_spawn";
/// Windows reports a bound 28 KiB below the usable stack, so this leaves 4 KiB of margin.
const NATIVE_STACK_GUARD: usize = 32 * 1024;
/// Measured at most 20 KiB in the Windows debug build (`helpers_called_at_the_stack_floor_fit_in_the_reserve`).
const NATIVE_HELPER_HEADROOM: usize = 64 * 1024;
const NATIVE_MAX_DIRECT_FRAME: usize = 64 * 1024;
/// A frame's return address, saved frame pointer and alignment beyond what Cranelift reports.
const NATIVE_FRAME_SETUP: usize = 64;

struct JitCode(mem::ManuallyDrop<JITModule>);

impl Drop for JitCode {
    fn drop(&mut self) {
        // SAFETY: JIT-only. Every entry into this code lives in the one `CompiledProgram` that
        // owns this value, which calls it only through a borrow of itself and drops this field
        // last, so none runs now and none is called after this.
        unsafe { mem::ManuallyDrop::take(&mut self.0).free_memory() };
    }
}

pub fn compile(program: &Program) -> Result<CompiledProgram, String> {
    compile_at(program, true)
}

/// The same lowering through Cranelift's unoptimized configuration, which must not change what a program does.
pub fn compile_unoptimized(program: &Program) -> Result<CompiledProgram, String> {
    compile_at(program, false)
}

fn compile_at(program: &Program, optimized: bool) -> Result<CompiledProgram, String> {
    program
        .validate_enum_variant_arities()
        .map_err(|error| error.to_string())?;
    let mut excluded = vec![false; program.bodies.len()];
    loop {
        match compile_excluding(program, &excluded, optimized)? {
            Ok(native) => return Ok(native),
            Err(oversized) => {
                for body in oversized {
                    excluded[body] = true;
                }
            }
        }
    }
}

pub fn require_native_hot_paths(
    native: &CompiledProgram,
    program: &Program,
    root: BodyId,
) -> Result<(), String> {
    let mut reachable = vec![false; program.bodies.len()];
    let mut work = vec![root];
    while let Some(body_id) = work.pop() {
        let index = body_id.0 as usize;
        if index >= reachable.len() || std::mem::replace(&mut reachable[index], true) {
            continue;
        }
        let caller = program.body(body_id);
        for op in caller.code.iter().copied() {
            match op {
                Op::Call(_, callee @ (Callee::Fn(_) | Callee::Dictionary(_)), _, _, _) => {
                    if let Some(body) = program.callee_body(callee) {
                        work.push(body);
                    }
                }
                Op::Closure(_, body, _) => work.push(body),
                _ => {}
            }
        }
    }

    let mut failures = Vec::new();
    for (index, body) in program.bodies.iter().enumerate() {
        if !reachable[index] {
            continue;
        }
        if !native.hot_loop_complete(BodyId(index as u32)) {
            failures.push(format!(
                "{} has a loop with a generic VM operation",
                body.name
            ));
        }
        if !native.is_direct(BodyId(index as u32))
            && function_recurses(program, BodyId(index as u32))
        {
            failures.push(format!(
                "{} has recursion without complete direct native lowering",
                body.name
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// The compiled program, or the bodies whose direct-entry frames are too large to be direct.
fn compile_excluding(
    program: &Program,
    excluded: &[bool],
    optimized: bool,
) -> Result<Result<CompiledProgram, Vec<usize>>, String> {
    let mut module = native_module(optimized)?;
    let helpers = declare_helpers(&mut module)?;
    let body_kinds: Vec<_> = program
        .bodies
        .iter()
        .map(|body| region_register_kinds(body, program))
        .collect();
    let closure_plans = scalar_closure_plans(program, &body_kinds);
    let facts = analyze_program(program, excluded);
    let mut prepared = Vec::with_capacity(program.bodies.len());
    let mut hot_loop_complete = Vec::with_capacity(program.bodies.len());
    for (index, body) in program.bodies.iter().enumerate() {
        let kinds = body_kinds[index].clone();
        let (hot_loop, plan) = prepare_body(program, index, body, kinds, &facts.direct_bodies)?;
        hot_loop_complete.push(hot_loop);
        prepared.push(plan);
    }
    let declared = declare_body_functions(&mut module, program, &prepared, &facts)?;
    let CompiledFrames {
        direct_frames,
        guard_regions,
    } = compile_prepared_bodies(&mut module, &helpers, program, &facts, &prepared, &declared)?;
    let oversized: Vec<_> = direct_frames
        .iter()
        .enumerate()
        .filter(|(_, frame)| **frame > NATIVE_MAX_DIRECT_FRAME)
        .map(|(index, _)| index)
        .collect();
    if !oversized.is_empty() {
        return Ok(Err(oversized));
    }
    let stack_reserve = NATIVE_STACK_GUARD
        + NATIVE_HELPER_HEADROOM
        + direct_frames.iter().copied().max().unwrap_or(0);
    module
        .finalize_definitions()
        .map_err(|error| error.to_string())?;

    let bodies: Vec<Option<CompiledBody>> = prepared
        .into_iter()
        .zip(declared.functions)
        .zip(&program.bodies)
        .zip(guard_regions)
        .map(|(((prepared, function), body), guard_regions)| {
            prepared.map(|prepared| finished_body(&module, prepared, function, body, guard_regions))
        })
        .collect();
    let parts = CompiledParts {
        bodies,
        hot_loop_complete,
        direct_bodies: facts.direct_bodies,
        closure_plans,
        machine_stride: declared.machine_stride,
        stack_reserve,
    };
    let code = Box::new(JitCode(mem::ManuallyDrop::new(module)));
    // SAFETY: JIT-only. Every entry came from `finished_body`, which took it from this module's
    // finalized code, emitted with the exact `NativeFn` ABI; the module moves into `code`, and
    // only `code`'s drop frees it.
    Ok(Ok(unsafe { CompiledProgram::new(program, parts, code) }))
}

struct PreparedBody {
    kinds: Vec<Option<ScalarType>>,
    native: Vec<bool>,
    complete: bool,
    direct: bool,
    closure_complete: bool,
    captures: Vec<ScalarType>,
    capture_preloads: Vec<(Reg, usize)>,
    entries: Vec<bool>,
}

struct ProgramFacts {
    guarded_returns: Vec<Vec<DirectGuardedReturn>>,
    direct_bodies: Vec<bool>,
    direct_parameter_kinds: Vec<Vec<DirectParameterKind>>,
    block_results: Vec<bool>,
}

struct CompiledFrames {
    direct_frames: Vec<usize>,
    guard_regions: Vec<Vec<Option<u32>>>,
}

struct DeclaredFunctions {
    functions: Vec<Option<FuncId>>,
    direct_functions: Vec<Option<FuncId>>,
    machine_stride: usize,
}

struct EntryDemands {
    at_start: bool,
    after_captures: bool,
}

fn native_module(optimized: bool) -> Result<JITModule, String> {
    let mut jit = JITBuilder::with_isa(native_isa(optimized)?, default_libcall_names());
    jit.symbol(STRUCT_PROJECT_HELPER, construct_project_struct as *const u8);
    jit.symbol(FIELD_HELPER, select_field_object as *const u8);
    jit.symbol(LIST_PUSH_HELPER, list_push as *const u8);
    jit.symbol(CLONE_HELPER, clone_object as *const u8);
    jit.symbol(LIST_READ_HELPER, list_read as *const u8);
    jit.symbol(LIST_WRITE_HELPER, list_write as *const u8);
    jit.symbol(LIST_NEW_HELPER, list_new as *const u8);
    jit.symbol(MAP_NEW_HELPER, map_new as *const u8);
    jit.symbol(MAP_READ_HELPER, map_read as *const u8);
    jit.symbol(MAP_WRITE_HELPER, map_write as *const u8);
    jit.symbol(IS_VARIANT_HELPER, is_variant as *const u8);
    jit.symbol(RELEASE_HELPER, release_object as *const u8);
    jit.symbol(CLOSURE_HELPER, construct_closure as *const u8);
    jit.symbol(ITER_LEN_HELPER, iter_len as *const u8);
    jit.symbol(ITER_ELEMENT_HELPER, iter_element as *const u8);
    jit.symbol(TASK_JOIN_HELPER, task_join as *const u8);
    jit.symbol(BLOCK_CONSTRUCT_HELPER, construct_block_at as *const u8);
    jit.symbol(BLOCK_RELEASE_HELPER, release_block as *const u8);
    jit.symbol(STAGE_CALL_HELPER, continuation::stage_call as *const u8);
    jit.symbol(SPAWN_HELPER, continuation::start_task as *const u8);
    Ok(JITModule::new(jit))
}

fn scalar_closure_plans(
    program: &Program,
    body_kinds: &[Vec<Option<ScalarType>>],
) -> Rc<HashMap<(u32, u32), Rc<ScalarClosurePlan>>> {
    Rc::new(
        program
            .bodies
            .iter()
            .zip(body_kinds)
            .flat_map(|(outer, kinds)| body_closure_plans(outer, kinds, program))
            .collect(),
    )
}

fn analyze_program(program: &Program, excluded: &[bool]) -> ProgramFacts {
    let guarded_returns = program
        .bodies
        .iter()
        .map(|body| direct_guarded_returns(body, program))
        .collect::<Vec<_>>();
    let direct_bodies = direct_body_candidates(program, excluded);
    let DirectParameterAnalysis {
        kinds: direct_parameter_kinds,
        block_results,
    } = direct_parameter_analysis(program, &direct_bodies);
    ProgramFacts {
        guarded_returns,
        direct_bodies,
        direct_parameter_kinds,
        block_results,
    }
}

fn prepare_body(
    program: &Program,
    index: usize,
    body: &Body,
    kinds: Vec<Option<ScalarType>>,
    direct_bodies: &[bool],
) -> Result<(bool, Option<PreparedBody>), String> {
    let ownership = wizir::memory::OwnershipFlow::new(program, body);
    let mut native = vec![false; body.code.len()];
    let mut retained_linear_calls = vec![false; body.code.len()];
    ownership.walk(program, body, |pc, classes| {
        native[pc] = op_is_native(
            pc,
            body,
            &kinds,
            program,
            direct_bodies,
            direct_bodies[index],
            classes,
        );
        retained_linear_calls[pc] =
            native[pc] && call_retains_linear_cleanup(body, program, pc, classes);
    });
    let hot_loop_complete = cyclic_instructions(body)
        .iter()
        .enumerate()
        .all(|(pc, cyclic)| !cyclic || native[pc]);
    if !native.iter().any(|supported| *supported) {
        return Ok((hot_loop_complete, None));
    }
    // Includes a parameter no instruction reads, such as a dictionary an implementation ignores.
    let scalar_complete = native.iter().all(|supported| *supported)
        && kinds[..body.param_count() as usize]
            .iter()
            .all(Option::is_some)
        && body.cells.is_empty()
        && body.code.iter().copied().all(|op| {
            native_regs(op, program)
                .into_iter()
                .all(|reg| body.scalar[reg as usize])
        });
    let capture_kinds = native_capture_kinds(body);
    let capture_preloads = native_capture_preloads(body);
    let complete = scalar_complete && capture_kinds.as_ref().is_some_and(Vec::is_empty);
    let closure_complete = scalar_complete
        && capture_kinds
            .as_ref()
            .is_some_and(|captures| !captures.is_empty())
        && capture_preloads.is_some();
    let entries = body_entries(
        body,
        program,
        index,
        &native,
        &retained_linear_calls,
        capture_preloads.as_deref(),
        &EntryDemands {
            at_start: complete || closure_complete || direct_bodies[index],
            after_captures: closure_complete,
        },
    )?;
    if !entries.iter().any(|entry| *entry) {
        return Ok((hot_loop_complete, None));
    }
    Ok((
        hot_loop_complete,
        Some(PreparedBody {
            kinds,
            native,
            complete,
            direct: direct_bodies[index],
            closure_complete,
            captures: capture_kinds.unwrap_or_default(),
            capture_preloads: capture_preloads.unwrap_or_default(),
            entries,
        }),
    ))
}

fn declare_body_functions(
    module: &mut JITModule,
    program: &Program,
    prepared: &[Option<PreparedBody>],
    facts: &ProgramFacts,
) -> Result<DeclaredFunctions, String> {
    let direct_bodies = &facts.direct_bodies;
    let direct_parameter_kinds = &facts.direct_parameter_kinds;
    let mut signature = module.make_signature();
    let pointer = module.target_config().pointer_type();
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    let mut functions = Vec::with_capacity(prepared.len());
    for (index, body) in prepared.iter().enumerate() {
        let function = if body.is_some() {
            Some(
                module
                    .declare_function(&format!("wizzy_body_{index}"), Linkage::Local, &signature)
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };
        functions.push(function);
    }
    let mut direct_functions = Vec::with_capacity(prepared.len());
    for (index, body) in prepared.iter().enumerate() {
        let function = if body.is_some() && direct_bodies[index] {
            Some(
                module
                    .declare_function(
                        &format!("wizzy_direct_{index}"),
                        Linkage::Local,
                        &direct_signature(module, &direct_parameter_kinds[index]),
                    )
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };
        direct_functions.push(function);
    }
    let machine_stride = program
        .bodies
        .iter()
        .zip(&direct_functions)
        .filter(|(_, function)| function.is_some())
        .map(|(body, _)| body.registers as usize * 2)
        .max()
        .unwrap_or(0);
    Ok(DeclaredFunctions {
        functions,
        direct_functions,
        machine_stride,
    })
}

fn compile_prepared_bodies(
    module: &mut JITModule,
    helpers: &NativeHelpers,
    program: &Program,
    facts: &ProgramFacts,
    prepared: &[Option<PreparedBody>],
    declared: &DeclaredFunctions,
) -> Result<CompiledFrames, String> {
    let DeclaredFunctions {
        functions,
        direct_functions,
        machine_stride,
    } = declared;
    let machine_stride = *machine_stride;
    let mut direct_frames = vec![0; program.bodies.len()];
    let mut guard_regions = vec![Vec::new(); program.bodies.len()];
    for (index, plan) in prepared.iter().enumerate() {
        let Some(plan) = plan else {
            continue;
        };
        let mut handoffs = Vec::new();
        for direct_entry in [true, false] {
            let function = if direct_entry {
                let Some(function) = direct_functions[index] else {
                    continue;
                };
                function
            } else {
                functions[index].expect("prepared body has a function")
            };
            let compiled = compile_body(
                module,
                helpers,
                &BodyCompile {
                    id: BodyId(index as u32),
                    function,
                    direct_functions,
                    machine_stride,
                    direct_entry,
                    handoffs: &handoffs,
                    body: &program.bodies[index],
                    program,
                    direct_parameter_kinds: &facts.direct_parameter_kinds,
                    block_results: &facts.block_results,
                    guarded_returns: &facts.guarded_returns,
                    kinds: &plan.kinds,
                    native: &plan.native,
                    entries: &plan.entries,
                    direct: plan.direct,
                },
            )?;
            handoffs = compiled.handoffs;
            if direct_entry {
                direct_frames[index] = compiled.frame;
            } else {
                guard_regions[index] = compiled.guard_regions;
            }
        }
    }
    Ok(CompiledFrames {
        direct_frames,
        guard_regions,
    })
}

fn finished_body(
    module: &JITModule,
    prepared: PreparedBody,
    function: Option<FuncId>,
    body: &Body,
    guard_regions: Vec<Option<u32>>,
) -> CompiledBody {
    CompiledBody {
        // SAFETY: JIT-only. `compile_body` declared and
        // emitted this finalized code with the exact
        // `NativeFn` calling convention and signature. The
        // module owns the executable allocation until the
        // program drops and frees it.
        entry: unsafe {
            mem::transmute::<*const u8, NativeFn>(
                module.get_finalized_function(function.expect("compiled body has a function")),
            )
        },
        registers: body.registers,
        result: result_kind(body, &prepared.kinds),
        complete: prepared.complete,
        closure_complete: prepared.closure_complete,
        captures: prepared.captures,
        capture_preloads: prepared.capture_preloads,
        entries: prepared.entries,
        guard_regions,
    }
}

fn native_isa(optimized: bool) -> Result<cranelift::codegen::isa::OwnedTargetIsa, String> {
    let mut flags = settings::builder();
    flags
        .set("use_colocated_libcalls", "false")
        .map_err(|error| error.to_string())?;
    flags
        .set("is_pic", "false")
        .map_err(|error| error.to_string())?;
    let (opt_level, regalloc) = if optimized {
        ("speed", "backtracking")
    } else {
        ("none", "single_pass")
    };
    flags
        .set("opt_level", opt_level)
        .map_err(|error| error.to_string())?;
    flags
        .set("regalloc_algorithm", regalloc)
        .map_err(|error| error.to_string())?;
    // A frame larger than a guard page touches each page so the platform commits or reports overflow.
    flags
        .set("enable_probestack", "true")
        .map_err(|error| error.to_string())?;
    flags
        .set("probestack_strategy", "inline")
        .map_err(|error| error.to_string())?;
    // The invariant check on emitted code, kept in release builds too.
    flags
        .set("enable_verifier", "true")
        .map_err(|error| error.to_string())?;
    // regalloc2's symbolic checker proves each allocation keeps the dataflow; it costs compile time, so test builds only.
    if cfg!(debug_assertions) {
        flags
            .set("regalloc_checker", "true")
            .map_err(|error| error.to_string())?;
    }
    cranelift::native::builder()
        .map_err(ToString::to_string)?
        .finish(settings::Flags::new(flags))
        .map_err(|error| error.to_string())
}

fn body_closure_plans<'program>(
    outer: &'program Body,
    kinds: &'program [Option<ScalarType>],
    program: &'program Program,
) -> impl Iterator<Item = ((u32, u32), Rc<ScalarClosurePlan>)> + use<'program> {
    outer
        .code
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(pc, op)| match op {
            Op::Closure(_, body, captures) => {
                scalar_closure_plan(outer, kinds, pc, body, captures, program)
                    .map(|plan| ((body.0, captures), Rc::new(plan)))
            }
            _ => None,
        })
}

fn body_entries(
    body: &Body,
    program: &Program,
    index: usize,
    native: &[bool],
    retained_linear_calls: &[bool],
    capture_preloads: Option<&[(Reg, usize)]>,
    demands: &EntryDemands,
) -> Result<Vec<bool>, String> {
    let mut entries = native_cycle_entries(body, native);
    if let Some(preloads) = capture_preloads {
        for (entry, computation) in entries.iter_mut().zip(native_computation_entries(
            body,
            program,
            native,
            preloads.len(),
        )) {
            *entry |= computation;
        }
    }
    if demands.at_start {
        entries[0] = true;
    }
    if demands.after_captures {
        let prefix = capture_preloads.expect("complete closure preloads").len();
        let entry = entries.get_mut(prefix).ok_or_else(|| {
            format!("body {index} has no instruction after its native capture preloads")
        })?;
        *entry = true;
    }
    for (pc, op) in body.code.iter().enumerate() {
        let entry = match op {
            Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_), _, _, 0) => {
                native.get(pc + 1).copied().unwrap_or(false) || retained_linear_calls[pc]
            }
            Op::Spawn(..) => true,
            _ => false,
        };
        if native[pc] && entry {
            entries[pc] = true;
            if let Some(resume) = entries.get_mut(pc + 1)
                && (matches!(op, Op::Spawn(..)) || native[pc + 1])
            {
                *resume = true;
            }
        }
    }
    Ok(entries)
}
