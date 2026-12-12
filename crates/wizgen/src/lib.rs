mod calls;
mod compile;
mod dataflow;
mod eligibility;
mod emit;
#[cfg(debug_assertions)]
mod invariants;
mod link;
mod object;
mod preparation;
mod registers;
mod sign;

pub use link::{Target, Toolchain, link};
pub use object::{NativeObject, object};

use std::collections::HashMap;
use std::mem;
use std::ops::DerefMut;
use std::rc::Rc;

use cranelift::jit::{JITBuilder, JITModule};
use cranelift::module::{FuncId, Linkage, Module, default_libcall_names};
use cranelift::prelude::{AbiParam, Configurable, settings};
use wizbin::Extension;
use wizexec::authority::record::LaunchRecord;
use wizexec::interp::RunOutcome;
use wizexec::native::tasks::ScalarClosurePlan;
use wizexec::native::{
    BORROWED_TAGS, CLEARED_TAGS, CompiledParts, CompiledProgram, EXIT_COUNT, EXIT_DST, EXIT_FUEL,
    EXIT_PC, EXIT_RESULT, EXIT_START, EXIT_STATUS, EXIT_TAG, EXIT_TARGET, EXIT_TRAP,
    EXIT_TRAP_BODY, EXIT_VALUE, HELPER_DELIVERY, HELPER_RAISED, HELPER_SUCCESS, NativeFn,
    NativeTrapKind, NativeValue, OWNED_TAGS, SLOT_BLOCK_BORROWED, SLOT_BLOCK_OBJECT, SLOT_BOOL,
    SLOT_BORROWED, SLOT_FLOAT, SLOT_INT, SLOT_INT_LIST_BORROWED, SLOT_INT_LIST_OBJECT,
    SLOT_INT_MAP_BORROWED, SLOT_INT_MAP_OBJECT, SLOT_OBJECT, SLOT_OPAQUE,
    SLOT_SHARED_INT_LIST_BORROWED, SLOT_SHARED_INT_LIST_OBJECT, SLOT_SHARED_INT_MAP_BORROWED,
    SLOT_SHARED_INT_MAP_OBJECT, SLOT_UNINIT, SLOT_UNIT, STATUS_CALL, STATUS_CLEANUP,
    STATUS_FINISHED, STATUS_HANDOFF, STATUS_INVALID_PC, STATUS_SYNTHETIC, STATUS_VALUE_CALL,
    STATUS_VM_FALLBACK, STATUS_YIELDED, SlotTag, TRAP_RAISED, aggregates, continuation, helpers,
    hosted, state, tasks,
};
use wizexec::runtime::RuntimeDriver;

use wizir::code::{Body, BodyId, Callee, Op, Program, ScalarType};

use compile::{
    BodyCompile, NativeHelpers, compile_body, declare_helpers, direct_signature, helper_symbols,
};
use eligibility::{
    DirectParameterAnalysis, DirectParameterKind, call_retains_linear_cleanup,
    direct_body_candidates, direct_parameter_analysis, op_is_native, region_register_kinds,
    scalar_closure_plan,
};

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
        // SAFETY: Code is entered only after its module moves into a `CompiledProgram`, which
        // calls it only through a borrow of itself and drops this field last; a module dropped
        // before that, on a retry or an error, was never entered. So none runs now and none is
        // called after this.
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

/// A program's executable lowering placed in this process, which the executable's runtime runs.
#[derive(Debug)]
pub struct Loaded<'program> {
    program: &'program Program,
    record: &'program LaunchRecord,
    native: CompiledProgram,
}

impl Loaded<'_> {
    /// `main` run as an executable of the program runs it, on `driver`'s host.
    pub fn run<E: Extension>(&self, driver: &mut dyn RuntimeDriver) -> RunOutcome {
        wizbin::run_program::<E>(self.program, &self.native, self.record, driver)
    }
}

/// The lowering `object` emits for an executable, in Cranelift's JIT instead of an object.
pub fn load<'program>(
    program: &'program Program,
    record: &'program LaunchRecord,
) -> Result<Loaded<'program>, String> {
    load_at(program, record, true)
}

/// [`load`] at Cranelift's optimization level none, which must not change what a program does.
pub fn load_unoptimized<'program>(
    program: &'program Program,
    record: &'program LaunchRecord,
) -> Result<Loaded<'program>, String> {
    load_at(program, record, false)
}

fn load_at<'program>(
    program: &'program Program,
    record: &'program LaunchRecord,
    optimized: bool,
) -> Result<Loaded<'program>, String> {
    let (mut module, lowered) = lower_fitting(program, || {
        Ok(JitCode(mem::ManuallyDrop::new(jit_module(optimized)?)))
    })?;
    module
        .finalize_definitions()
        .map_err(|error| error.to_string())?;
    let entries = lowered
        .functions
        .iter()
        .map(|&function| {
            // SAFETY: `compile_body` declared and emitted this finalized code with the exact
            // `NativeFn` calling convention and signature.
            unsafe {
                mem::transmute::<*const u8, NativeFn>(module.get_finalized_function(function))
            }
        })
        .collect();
    // SAFETY: Every entry was just taken from this module's finalized code, emitted from
    // `program` with these parts; the module moves into the program, and only its drop frees it.
    let native =
        unsafe { CompiledProgram::new(program, lowered.parts, entries, Box::new(module)) }?;
    Ok(Loaded {
        program,
        record,
        native,
    })
}

/// The facts of a lowering and the function emitted for each body.
struct Lowered {
    parts: CompiledParts,
    functions: Vec<FuncId>,
}

/// The program lowered into a fresh module, again without a direct entry for each body whose
/// direct frame came out too large; the owner of a module given up drops it. Every instruction
/// must compile, and every body is entered at its first instruction.
fn lower_fitting<O: DerefMut<Target: Module + Sized>>(
    program: &Program,
    new_module: impl Fn() -> Result<O, String>,
) -> Result<(O, Lowered), String> {
    program
        .validate_enum_variant_arities()
        .map_err(|error| error.to_string())?;
    let mut excluded = vec![false; program.bodies.len()];
    loop {
        let mut module = new_module()?;
        match lower(&mut *module, program, &excluded)? {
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
) -> Result<Result<Lowered, Vec<usize>>, String> {
    let helpers = declare_helpers(module)?;
    let body_kinds: Vec<_> = program.bodies.iter().map(region_register_kinds).collect();
    let closure_plans = scalar_closure_plans(program, &body_kinds);
    // A callee can retire the last channel in an argument. Both engines must
    // run its queued closes before the caller executes another instruction.
    let channel_retirements = program.bodies.iter().any(|body| {
        body.code.iter().any(|op| match *op {
            Op::Call(_, Callee::Builtin(id), ..) | Op::BuiltinRef(_, id) => {
                registers::is_builtin(program, id, wizir::builtin::Builtin::ChanNew)
            }
            _ => false,
        })
    });
    let facts = analyze_program(program, excluded, channel_retirements);
    let scheduling = program.bodies.iter().any(|body| {
        body.code.iter().any(|op| {
            eligibility::schedule_op(*op, program).is_some()
                || eligibility::schedules_builtin_ref(*op, program)
        })
    });
    let mut prepared = Vec::with_capacity(program.bodies.len());
    let mut refusals = Vec::new();
    for (index, body) in program.bodies.iter().enumerate() {
        let kinds = body_kinds[index].clone();
        prepared.push(prepare_body(
            program,
            index,
            body,
            kinds,
            scheduling,
            &mut refusals,
        ));
    }
    drop(body_kinds);
    if !refusals.is_empty() {
        return Err(object::refused(program, &refusals));
    }
    let declared = declare_body_functions(module, &facts)?;
    let direct_frames =
        compile_prepared_bodies(module, &helpers, program, &facts, &prepared, &declared)?;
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
    Ok(Ok(Lowered {
        parts: CompiledParts {
            direct_bodies: facts.direct_bodies,
            closure_plans,
            machine_stride: declared.machine_stride(program),
            stack_reserve,
        },
        functions: declared.functions,
    }))
}

struct PreparedBody {
    kinds: Vec<Option<ScalarType>>,
    entries: Vec<bool>,
}

struct ProgramFacts {
    channel_retirements: bool,
    direct_bodies: Vec<bool>,
    direct_parameter_kinds: Vec<Vec<DirectParameterKind>>,
    block_results: Vec<bool>,
}

struct DeclaredFunctions {
    functions: Vec<FuncId>,
    direct_functions: Vec<Option<FuncId>>,
}

impl DeclaredFunctions {
    fn machine_stride(&self, program: &Program) -> usize {
        program
            .bodies
            .iter()
            .zip(&self.direct_functions)
            .filter(|(_, function)| function.is_some())
            .map(|(body, _)| body.registers as usize * 2)
            .max()
            .unwrap_or(0)
    }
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

fn analyze_program(
    program: &Program,
    excluded: &[bool],
    channel_retirements: bool,
) -> ProgramFacts {
    let direct_bodies = if channel_retirements {
        vec![false; program.bodies.len()]
    } else {
        direct_body_candidates(program, excluded)
    };
    let DirectParameterAnalysis {
        kinds: direct_parameter_kinds,
        block_results,
    } = direct_parameter_analysis(program, &direct_bodies);
    ProgramFacts {
        channel_retirements,
        direct_bodies,
        direct_parameter_kinds,
        block_results,
    }
}

/// The body's register kinds and resumable entries, or its refusals: every instruction must have a lowering.
fn prepare_body(
    program: &Program,
    index: usize,
    body: &Body,
    kinds: Vec<Option<ScalarType>>,
    scheduling: bool,
    refusals: &mut Vec<object::Refusal>,
) -> PreparedBody {
    let ownership = wizir::memory::OwnershipFlow::new(program, body);
    let admission = eligibility::Admission {
        linear: body.has_linear(),
        scheduling,
    };
    let mut retained_linear_calls = vec![false; body.code.len()];
    ownership.walk(program, body, |pc, classes| {
        let refusal = eligibility::value_refusal(pc, body, program, classes, admission);
        if op_is_native(pc, body, &kinds, program, refusal, admission) {
            retained_linear_calls[pc] = call_retains_linear_cleanup(body, program, pc, classes);
        } else {
            object::refuse(refusals, program, index, pc, refusal);
        }
    });
    let entries = body_entries(body, program, &retained_linear_calls);
    PreparedBody { kinds, entries }
}

fn declare_body_functions(
    module: &mut dyn Module,
    facts: &ProgramFacts,
) -> Result<DeclaredFunctions, String> {
    let mut signature = module.make_signature();
    let pointer = module.target_config().pointer_type();
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    signature.params.push(AbiParam::new(pointer));
    let functions = (0..facts.direct_bodies.len())
        .map(|index| {
            module
                .declare_function(&format!("wizzy_body_{index}"), Linkage::Local, &signature)
                .map_err(|error| error.to_string())
        })
        .collect::<Result<_, _>>()?;
    let direct_functions = facts
        .direct_bodies
        .iter()
        .enumerate()
        .map(|(index, &direct)| {
            direct
                .then(|| {
                    module
                        .declare_function(
                            &format!("wizzy_direct_{index}"),
                            Linkage::Local,
                            &direct_signature(module, &facts.direct_parameter_kinds[index]),
                        )
                        .map_err(|error| error.to_string())
                })
                .transpose()
        })
        .collect::<Result<_, _>>()?;
    Ok(DeclaredFunctions {
        functions,
        direct_functions,
    })
}

/// Each body's direct frame size, zero for a body without a direct entry.
fn compile_prepared_bodies(
    module: &mut dyn Module,
    helpers: &NativeHelpers,
    program: &Program,
    facts: &ProgramFacts,
    prepared: &[PreparedBody],
    declared: &DeclaredFunctions,
) -> Result<Vec<usize>, String> {
    let machine_stride = declared.machine_stride(program);
    let mut direct_frames = vec![0; program.bodies.len()];
    for (index, plan) in prepared.iter().enumerate() {
        let mut handoffs = Vec::new();
        for direct_entry in [true, false] {
            let function = if direct_entry {
                let Some(function) = declared.direct_functions[index] else {
                    continue;
                };
                function
            } else {
                declared.functions[index]
            };
            let compiled = compile_body(
                module,
                helpers,
                &BodyCompile {
                    id: BodyId(index as u32),
                    function,
                    direct_functions: &declared.direct_functions,
                    machine_stride,
                    direct_entry,
                    channel_retirements: facts.channel_retirements,
                    handoffs: &handoffs,
                    body: &program.bodies[index],
                    program,
                    direct_parameter_kinds: &facts.direct_parameter_kinds,
                    block_results: &facts.block_results,
                    kinds: &plan.kinds,
                    entries: &plan.entries,
                },
            )?;
            handoffs = compiled.handoffs;
            if direct_entry {
                direct_frames[index] = compiled.frame;
            }
        }
    }
    Ok(direct_frames)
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

/// Where the body is entered: its start, and after each call, scheduling handoff and spawn it makes.
fn body_entries(body: &Body, program: &Program, retained_linear_calls: &[bool]) -> Vec<bool> {
    let mut entries = vec![false; body.code.len()];
    entries[0] = true;
    for (pc, op) in body.code.iter().enumerate() {
        let entry = match op {
            Op::Call(
                _,
                Callee::Fn(_) | Callee::Dictionary(_) | Callee::Value(_) | Callee::Bound(..),
                _,
                _,
                _,
            ) => pc + 1 < body.code.len() || retained_linear_calls[pc],
            Op::ConstRef(..) | Op::CallDefault(..) | Op::Spawn(..) => true,
            _ => eligibility::schedule_op(*op, program).is_some(),
        };
        if entry {
            entries[pc] = true;
            if let Some(resume) = entries.get_mut(pc + 1) {
                *resume = true;
            }
        }
    }
    entries
}
