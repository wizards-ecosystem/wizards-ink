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
mod link;
mod object;
mod preparation;
mod regions;
mod registers;
mod sign;

pub use link::{Target, Toolchain, link};
pub use object::object;

use std::collections::HashMap;
use std::mem;
use std::ops::DerefMut;
use std::rc::Rc;

use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{FuncId, Linkage, Module, default_libcall_names};
use cranelift::prelude::{AbiParam, Configurable, settings};
use wizexec::native::tasks::ScalarClosurePlan;
use wizexec::native::{
    BORROWED_TAGS, BodyFacts, CLEARED_TAGS, CompiledParts, CompiledProgram, EXIT_COUNT, EXIT_DST,
    EXIT_FUEL, EXIT_PC, EXIT_RESULT, EXIT_START, EXIT_STATUS, EXIT_TAG, EXIT_TARGET, EXIT_TRAP,
    EXIT_TRAP_BODY, EXIT_VALUE, HELPER_DELIVERY, HELPER_RAISED, HELPER_SUCCESS, NativeFn,
    NativeTrapKind, NativeValue, OWNED_TAGS, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BOOL,
    SLOT_BORROWED, SLOT_FLOAT, SLOT_INT, SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT,
    SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED,
    SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, SLOT_UNIT, STATUS_CALL, STATUS_CLEANUP,
    STATUS_FINISHED, STATUS_GUARD_FAILED, STATUS_HANDOFF, STATUS_INVALID_PC, STATUS_SPAWN,
    STATUS_SYNTHETIC, STATUS_VALUE_CALL, STATUS_VM_FALLBACK, STATUS_YIELDED, SlotTag, TRAP_RAISED,
    aggregates, continuation, helpers, hosted, state, tasks,
};

use wizir::code::{Body, BodyId, Callee, Op, Program, Reg, ScalarType};

use compile::{
    BodyCompile, NativeHelpers, compile_body, declare_helpers, direct_signature, helper_symbols,
};
use eligibility::{
    DirectParameterAnalysis, DirectParameterKind, call_retains_linear_cleanup,
    direct_body_candidates, direct_parameter_analysis, native_capture_kinds,
    native_capture_preloads, op_is_native, region_register_kinds, result_kind, scalar_closure_plan,
};
use guarded_returns::{DirectConstant, DirectGuardedReturn, direct_guarded_returns};
use regions::{
    cyclic_instructions, function_recurses, native_computation_entries, native_cycle_entries,
};
use registers::native_regs;

/// Windows reports a bound 28 KiB below the usable stack, so this leaves 4 KiB of margin.
const NATIVE_STACK_GUARD: usize = 32 * 1024;
/// Measured at most 20 KiB in the Windows debug build.
const NATIVE_HELPER_HEADROOM: usize = 64 * 1024;
const NATIVE_MAX_DIRECT_FRAME: usize = 64 * 1024;
/// A frame's return address, saved frame pointer and alignment beyond what Cranelift reports.
const NATIVE_FRAME_SETUP: usize = 64;

/// A JIT module that frees its code when dropped, from the moment it is made.
struct JitCode(mem::ManuallyDrop<JITModule>);

impl Drop for JitCode {
    fn drop(&mut self) {
        // SAFETY: JIT-only. Code is entered only after its module moves into a `CompiledProgram`,
        // which calls it only through a borrow of itself and drops this field last; a module
        // dropped before that, on a retry or an error, was never entered. So none runs now and
        // none is called after this.
        unsafe { mem::ManuallyDrop::take(&mut self.0).free_memory() };
    }
}

impl std::ops::Deref for JitCode {
    type Target = JITModule;

    fn deref(&self) -> &JITModule {
        &self.0
    }
}

impl DerefMut for JitCode {
    fn deref_mut(&mut self) -> &mut JITModule {
        &mut self.0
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
    let (mut module, lowered) = lower_fitting(
        program,
        || Ok(JitCode(mem::ManuallyDrop::new(jit_module(optimized)?))),
        false,
    )?;
    module
        .finalize_definitions()
        .map_err(|error| error.to_string())?;
    let entries = lowered
        .functions
        .iter()
        .map(|function| {
            function.map(|function| {
                // SAFETY: JIT-only. `compile_body` declared and emitted this finalized code with
                // the exact `NativeFn` calling convention and signature.
                unsafe {
                    mem::transmute::<*const u8, NativeFn>(module.get_finalized_function(function))
                }
            })
        })
        .collect();
    // SAFETY: JIT-only. Every entry was just taken from this module's finalized code, emitted
    // from `program` with these facts; the module moves into the program, and only its drop
    // frees it.
    unsafe { CompiledProgram::new(program, lowered.parts, entries, Box::new(module)) }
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
                Op::Closure(_, body, _) | Op::CallDefault(_, body) => work.push(body),
                Op::ConstRef(_, id) => work.push(program.consts[id.0 as usize]),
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

/// The facts of a lowering and the function emitted for each body with native code.
struct Lowered {
    parts: CompiledParts,
    functions: Vec<Option<FuncId>>,
}

/// The program lowered into a fresh module, again without a direct entry for each body whose
/// direct frame came out too large; the owner of a module given up drops it. `standalone` lowers
/// for an executable: every instruction must compile, and every body is entered at its first
/// instruction.
fn lower_fitting<O: DerefMut<Target: Module + Sized>>(
    program: &Program,
    new_module: impl Fn() -> Result<O, String>,
    standalone: bool,
) -> Result<(O, Lowered), String> {
    let mut excluded = vec![false; program.bodies.len()];
    loop {
        let mut module = new_module()?;
        match lower(&mut *module, program, &excluded, standalone)? {
            Ok(lowered) => return Ok((module, lowered)),
            Err(oversized) => {
                for body in oversized {
                    excluded[body] = true;
                }
            }
        }
    }
}

/// The lowering, or the bodies whose direct-entry frames are too large to be direct.
fn lower(
    module: &mut dyn Module,
    program: &Program,
    excluded: &[bool],
    standalone: bool,
) -> Result<Result<Lowered, Vec<usize>>, String> {
    let helpers = declare_helpers(module)?;
    let body_kinds: Vec<_> = program.bodies.iter().map(region_register_kinds).collect();
    let closure_plans = scalar_closure_plans(program, &body_kinds);
    let facts = analyze_program(program, excluded, standalone);
    let has_channel = program.bodies.iter().any(|body| {
        body.holds_channels
            || body.code.iter().any(|op| {
                use wizexec::native::ScheduleOp;
                matches!(
                    eligibility::schedule_op(*op, program),
                    Some((
                        ScheduleOp::ChannelOpen
                            | ScheduleOp::ChannelSend
                            | ScheduleOp::ChannelReceive
                            | ScheduleOp::ChannelClose,
                        ..
                    ))
                )
            })
    });
    // Channel retirement still needs its own cleanup continuation.
    let scheduling = standalone
        && program.bodies.iter().any(|body| {
            body.code
                .iter()
                .any(|op| eligibility::schedule_op(*op, program).is_some())
        })
        && (!has_channel
            || !program.cleanups.iter().any(|plan| {
                plan.retiring.is_some() || plan.entries.iter().any(|entry| entry.holds_resource)
            }) && !program.bodies.iter().any(|body| {
                let resource = wizir::code::OwnershipClass::Resource;
                body.params.iter().any(|param| param.ownership == resource)
                    || body
                        .captures
                        .iter()
                        .any(|capture| capture.ownership == resource)
                    || body.result_ownership.contains(&resource)
            }));
    let mut prepared = Vec::with_capacity(program.bodies.len());
    let mut hot_loop_complete = Vec::with_capacity(program.bodies.len());
    let mut refusals = Vec::new();
    for (index, body) in program.bodies.iter().enumerate() {
        let kinds = body_kinds[index].clone();
        let (hot_loop, plan) = prepare_body(
            program,
            index,
            body,
            kinds,
            &facts.direct_bodies,
            scheduling,
            standalone.then_some(&mut refusals),
        )?;
        hot_loop_complete.push(hot_loop);
        prepared.push(plan);
    }
    if !refusals.is_empty() {
        return Err(object::refused(program, &refusals));
    }
    let declared = declare_body_functions(module, program, &prepared, &facts)?;
    let CompiledFrames {
        direct_frames,
        guard_regions,
    } = compile_prepared_bodies(module, &helpers, program, &facts, &prepared, &declared)?;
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
    let bodies = prepared
        .into_iter()
        .zip(&program.bodies)
        .zip(guard_regions)
        .map(|((prepared, body), guard_regions)| {
            prepared.map(|prepared| body_facts(prepared, body, guard_regions))
        })
        .collect();
    Ok(Ok(Lowered {
        parts: CompiledParts {
            bodies,
            hot_loop_complete,
            direct_bodies: facts.direct_bodies,
            closure_plans,
            machine_stride: declared.machine_stride,
            stack_reserve,
        },
        functions: declared.functions,
    }))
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
    standalone: bool,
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
    standalone: bool,
    at_start: bool,
    after_captures: bool,
}

fn jit_module(optimized: bool) -> Result<JITModule, String> {
    let isa = cranelift::native::builder()?
        .finish(settings::Flags::new(isa_flags(optimized, false)?))
        .map_err(|error| error.to_string())?;
    let mut jit = JITBuilder::with_isa(isa, default_libcall_names());
    for (name, address) in helper_symbols() {
        jit.symbol(name, address);
    }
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

fn analyze_program(program: &Program, excluded: &[bool], standalone: bool) -> ProgramFacts {
    let guarded_returns = program
        .bodies
        .iter()
        .map(|body| {
            let mut summaries = direct_guarded_returns(body, program);
            if standalone {
                summaries.retain(|summary| matches!(summary.result, DirectConstant::Scalar(_)));
            }
            summaries
        })
        .collect::<Vec<_>>();
    let direct_bodies = direct_body_candidates(program, excluded);
    let DirectParameterAnalysis {
        kinds: direct_parameter_kinds,
        block_results,
    } = direct_parameter_analysis(program, &direct_bodies);
    ProgramFacts {
        standalone,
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
    scheduling: bool,
    mut refusals: Option<&mut Vec<object::Refusal>>,
) -> Result<(bool, Option<PreparedBody>), String> {
    let standalone = refusals.is_some();
    let ownership = wizir::memory::OwnershipFlow::new(program, body);
    let admission = eligibility::Admission {
        standalone,
        scheduling,
    };
    let mut native = vec![false; body.code.len()];
    let mut retained_linear_calls = vec![false; body.code.len()];
    ownership.walk(program, body, |pc, classes| {
        native[pc] = op_is_native(pc, body, &kinds, program, classes, admission);
        retained_linear_calls[pc] =
            native[pc] && call_retains_linear_cleanup(body, program, pc, classes);
        if !native[pc]
            && let Some(refusals) = refusals.as_deref_mut()
        {
            object::refuse(refusals, program, index, pc, classes);
        }
    });
    let wholly_native = native.iter().all(|supported| *supported);
    let hot_loop_complete = wholly_native
        || cyclic_instructions(body)
            .iter()
            .enumerate()
            .all(|(pc, cyclic)| !cyclic || native[pc]);
    if !native.iter().any(|supported| *supported) {
        return Ok((hot_loop_complete, None));
    }
    // Includes a parameter no instruction reads, such as a dictionary an implementation ignores.
    let scalar_complete = wholly_native
        && kinds[..body.param_count() as usize]
            .iter()
            .all(Option::is_some)
        && body.cells.is_empty()
        && body.code.iter().copied().all(|op| {
            native_regs(op, program)
                .into_iter()
                .all(|reg| body.typing.scalar[reg as usize])
        });
    let capture_kinds = native_capture_kinds(body);
    let capture_preloads = native_capture_preloads(body, program);
    let captures_nothing = body.captures.is_empty();
    let complete = scalar_complete && captures_nothing;
    let closure_complete = scalar_complete
        && capture_kinds
            .as_ref()
            .is_some_and(|captures| !captures.is_empty() && captures.len() == body.captures.len())
        && capture_preloads.is_some();
    let entries = body_entries(
        body,
        program,
        index,
        &native,
        &retained_linear_calls,
        capture_preloads.as_deref(),
        &EntryDemands {
            standalone,
            at_start: standalone || wholly_native || closure_complete || direct_bodies[index],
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
    module: &mut dyn Module,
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
    module: &mut dyn Module,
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
                    standalone: facts.standalone,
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

fn body_facts(prepared: PreparedBody, body: &Body, guard_regions: Vec<Option<u32>>) -> BodyFacts {
    BodyFacts {
        result: result_kind(body, &prepared.kinds),
        complete: prepared.complete,
        closure_complete: prepared.closure_complete,
        captures: prepared.captures,
        capture_preloads: prepared.capture_preloads,
        entries: prepared.entries,
        guard_regions,
    }
}

/// Code generation flags shared by both outputs; `pic` for code a linker places.
fn isa_flags(optimized: bool, pic: bool) -> Result<settings::Builder, String> {
    let mut flags = settings::builder();
    flags
        .set("use_colocated_libcalls", "false")
        .map_err(|error| error.to_string())?;
    flags
        .set("is_pic", if pic { "true" } else { "false" })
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
    Ok(flags)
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
    let prefix = capture_preloads.map_or(0, <[_]>::len);
    for (entry, computation) in entries
        .iter_mut()
        .zip(native_computation_entries(body, program, native, prefix))
    {
        *entry |= computation;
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
        let scheduled = demands.standalone && eligibility::schedule_op(*op, program).is_some();
        let entry = match op {
            Op::Call(_, Callee::Fn(_) | Callee::Dictionary(_) | Callee::Value(_), _, _, _) => {
                native.get(pc + 1).copied().unwrap_or(false) || retained_linear_calls[pc]
            }
            Op::ConstRef(..) | Op::CallDefault(..) | Op::Spawn(..) => true,
            _ => scheduled,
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
