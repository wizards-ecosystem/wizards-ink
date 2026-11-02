use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

use crate::image::{MAX_ARTIFACT_BYTES, MAX_ITEMS};
use crate::{Builtin, Callee, DecodeError, Image, Instruction, decode};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[expect(
    clippy::struct_field_names,
    reason = "each field is a maximum, read by an accessor of that name"
)]
pub struct ExecutionLimits {
    max_steps: u64,
    max_frames: usize,
    max_live_registers: usize,
    max_output_bytes: usize,
}

impl ExecutionLimits {
    pub const DEFAULT_MAX_STEPS: u64 = 10_000_000;
    pub const DEFAULT_MAX_FRAMES: usize = 65_536;
    pub const DEFAULT_MAX_LIVE_REGISTERS: usize = MAX_ITEMS;
    pub const DEFAULT_MAX_OUTPUT_BYTES: usize = MAX_ARTIFACT_BYTES;

    pub const fn new(max_steps: u64, max_frames: usize, max_live_registers: usize) -> Self {
        Self {
            max_steps,
            max_frames,
            max_live_registers,
            max_output_bytes: Self::DEFAULT_MAX_OUTPUT_BYTES,
        }
    }

    #[must_use]
    pub const fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = max_output_bytes;
        self
    }

    pub const fn max_steps(self) -> u64 {
        self.max_steps
    }

    pub const fn max_frames(self) -> usize {
        self.max_frames
    }

    pub const fn max_live_registers(self) -> usize {
        self.max_live_registers
    }

    pub const fn max_output_bytes(self) -> usize {
        self.max_output_bytes
    }
}

impl Default for ExecutionLimits {
    fn default() -> Self {
        Self::new(
            Self::DEFAULT_MAX_STEPS,
            Self::DEFAULT_MAX_FRAMES,
            Self::DEFAULT_MAX_LIVE_REGISTERS,
        )
    }
}

pub trait Platform {
    type Error;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error>;
    fn stderr(&mut self, text: &str) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Outcome;

struct ExecutionBudget {
    limits: ExecutionLimits,
    remaining_steps: u64,
    live_registers: usize,
    remaining_output_bytes: usize,
}

impl ExecutionBudget {
    fn step(&mut self) -> Result<(), Trap> {
        if self.remaining_steps == 0 {
            return Err(Trap::StepLimitExceeded);
        }
        self.remaining_steps -= 1;
        Ok(())
    }

    fn output(&mut self, bytes: usize) -> Result<(), Trap> {
        self.remaining_output_bytes = self
            .remaining_output_bytes
            .checked_sub(bytes)
            .ok_or(Trap::OutputLimitExceeded)?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Value {
    Uninitialized,
    Int(i64),
    Bool(bool),
    String(u32),
    Unit,
}

struct Frame {
    body: u32,
    pc: usize,
    registers: Vec<Value>,
    return_to: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CallSite {
    pub body: u32,
    pub pc: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ResourceLimit {
    pub limit: usize,
    pub attempted: u64,
    pub site: Option<CallSite>,
    pub callee: u32,
}

impl ResourceLimit {
    pub const BUDGET: &'static str = "guest-call-depth";
}

impl fmt::Display for ResourceLimit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "resource limit reached: {} (limit {}, attempted {})",
            Self::BUDGET,
            self.limit,
            self.attempted,
        )?;
        match self.site {
            Some(site) => write!(
                formatter,
                "\n  at body {}, pc {} (callee body {})",
                site.body, site.pc, self.callee,
            ),
            None => write!(formatter, "\n  at host entry (callee body {})", self.callee),
        }
    }
}

impl core::error::Error for ResourceLimit {}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Trap {
    InvalidImage,
    InvalidState,
    AllocationFailed,
    UninitializedRegister,
    TypeMismatch,
    ArithmeticOverflow,
    DivisionByZero,
    StepLimitExceeded,
    LiveRegisterLimitExceeded,
    OutputLimitExceeded,
    EntryReturnedValue,
    Panic(String),
}

impl fmt::Display for Trap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidImage => formatter.write_str("artifact image is invalid"),
            Self::InvalidState => formatter.write_str("artifact reached an invalid runtime state"),
            Self::AllocationFailed => formatter.write_str("runtime allocation failed"),
            Self::UninitializedRegister => {
                formatter.write_str("artifact read an uninitialized register")
            }
            Self::TypeMismatch => formatter.write_str("artifact used a value with the wrong type"),
            Self::ArithmeticOverflow => formatter.write_str("integer arithmetic overflowed"),
            Self::DivisionByZero => formatter.write_str("integer division by zero"),
            Self::StepLimitExceeded => {
                formatter.write_str("artifact exceeded the instruction-step bound")
            }
            Self::LiveRegisterLimitExceeded => {
                formatter.write_str("artifact exceeded the live-register bound")
            }
            Self::OutputLimitExceeded => {
                formatter.write_str("artifact exceeded the platform-output bound")
            }
            Self::EntryReturnedValue => {
                formatter.write_str("artifact entry returned a non-unit value")
            }
            Self::Panic(message) => write!(formatter, "program panicked: {message}"),
        }
    }
}

impl core::error::Error for Trap {}

#[derive(Debug)]
pub enum ExecutionError<E> {
    Decode(DecodeError),
    ResourceLimit(ResourceLimit),
    Trap(Trap),
    Platform(E),
}

impl<E: fmt::Display> fmt::Display for ExecutionError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(error) => write!(formatter, "cannot decode artifact: {error}"),
            Self::ResourceLimit(error) => error.fmt(formatter),
            Self::Trap(error) => write!(formatter, "runtime trap: {error}"),
            Self::Platform(error) => write!(formatter, "platform operation failed: {error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for ExecutionError<E> {}

pub fn run<P: Platform>(
    bytes: &[u8],
    platform: &mut P,
) -> Result<Outcome, ExecutionError<P::Error>> {
    run_with_limits(bytes, platform, ExecutionLimits::default())
}

pub fn run_with_limits<P: Platform>(
    bytes: &[u8],
    platform: &mut P,
    limits: ExecutionLimits,
) -> Result<Outcome, ExecutionError<P::Error>> {
    let image = decode(bytes).map_err(ExecutionError::Decode)?;
    execute_with_limits(&image, platform, limits)
}

pub fn execute<P: Platform>(
    image: &Image,
    platform: &mut P,
) -> Result<Outcome, ExecutionError<P::Error>> {
    execute_with_limits(image, platform, ExecutionLimits::default())
}

pub fn execute_with_limits<P: Platform>(
    image: &Image,
    platform: &mut P,
    limits: ExecutionLimits,
) -> Result<Outcome, ExecutionError<P::Error>> {
    let (frames, budget) = entry_state(image, limits)?;
    dispatch(image, platform, frames, budget)
}

fn entry_state<E>(
    image: &Image,
    limits: ExecutionLimits,
) -> Result<(Vec<Frame>, ExecutionBudget), ExecutionError<E>> {
    let entry = image.entry();
    admit_call(limits, 0, entry, None)?;
    let entry_registers = image
        .bodies()
        .get(entry as usize)
        .ok_or(ExecutionError::Trap(Trap::InvalidImage))?
        .registers();
    let live_registers = entry_registers as usize;
    if live_registers > limits.max_live_registers {
        return Err(ExecutionError::Trap(Trap::LiveRegisterLimitExceeded));
    }
    let registers = blank_registers(entry_registers).map_err(ExecutionError::Trap)?;
    let mut frames = Vec::new();
    frames
        .try_reserve_exact(1)
        .map_err(|_| ExecutionError::Trap(Trap::AllocationFailed))?;
    frames.push(Frame {
        body: entry,
        pc: 0,
        registers,
        return_to: None,
    });
    let budget = ExecutionBudget {
        limits,
        remaining_steps: limits.max_steps,
        live_registers,
        remaining_output_bytes: limits.max_output_bytes,
    };
    Ok((frames, budget))
}

#[expect(clippy::too_many_lines, reason = "one arm per instruction")]
fn dispatch<P: Platform>(
    image: &Image,
    platform: &mut P,
    mut frames: Vec<Frame>,
    mut budget: ExecutionBudget,
) -> Result<Outcome, ExecutionError<P::Error>> {
    use Instruction as I;

    loop {
        budget.step().map_err(ExecutionError::Trap)?;
        let instruction = next_instruction(image, &mut frames)?;
        match instruction {
            I::Nop => {}
            I::Int { dst, value } => set(&mut frames, dst, Value::Int(value))?,
            I::Bool { dst, value } => set(&mut frames, dst, Value::Bool(value))?,
            I::String { dst, string } => set(&mut frames, dst, Value::String(string))?,
            I::Unit { dst } => set(&mut frames, dst, Value::Unit)?,
            I::Copy { dst, src } => {
                let value = read(&frames, src)?;
                set(&mut frames, dst, value)?;
            }
            I::Move { dst, src } => {
                let value = take(&mut frames, src)?;
                set(&mut frames, dst, value)?;
            }
            I::Release { register } => {
                let _ = take(&mut frames, register)?;
            }
            I::AddInt { dst, lhs, rhs } => {
                integer_binary(&mut frames, dst, lhs, rhs, i64::checked_add)?;
            }
            I::SubInt { dst, lhs, rhs } => {
                integer_binary(&mut frames, dst, lhs, rhs, i64::checked_sub)?;
            }
            I::MulInt { dst, lhs, rhs } => {
                integer_binary(&mut frames, dst, lhs, rhs, i64::checked_mul)?;
            }
            I::DivInt { dst, lhs, rhs } => {
                integer_division(&mut frames, dst, lhs, rhs, i64::checked_div)?;
            }
            I::RemInt { dst, lhs, rhs } => {
                integer_division(&mut frames, dst, lhs, rhs, i64::checked_rem)?;
            }
            I::AddIntImmediate { dst, src, value } => {
                integer_immediate(&mut frames, dst, src, value, i64::checked_add)?;
            }
            I::SubIntImmediate { dst, src, value } => {
                integer_immediate(&mut frames, dst, src, value, i64::checked_sub)?;
            }
            I::MulIntImmediate { dst, src, value } => {
                integer_immediate(&mut frames, dst, src, value, i64::checked_mul)?;
            }
            I::DivIntImmediate { dst, src, value } => {
                integer_immediate_division(&mut frames, dst, src, value, i64::checked_div)?;
            }
            I::RemIntImmediate { dst, src, value } => {
                integer_immediate_division(&mut frames, dst, src, value, i64::checked_rem)?;
            }
            I::NegateInt { dst, src } => {
                let value = integer(read(&frames, src)?)?
                    .checked_neg()
                    .ok_or(ExecutionError::Trap(Trap::ArithmeticOverflow))?;
                set(&mut frames, dst, Value::Int(value))?;
            }
            I::Not { dst, src } => {
                let value = boolean(read(&frames, src)?)?;
                set(&mut frames, dst, Value::Bool(!value))?;
            }
            I::Equal { dst, lhs, rhs } => {
                let value = equal(image, read(&frames, lhs)?, read(&frames, rhs)?)?;
                set(&mut frames, dst, Value::Bool(value))?;
            }
            I::NotEqual { dst, lhs, rhs } => {
                let value = !equal(image, read(&frames, lhs)?, read(&frames, rhs)?)?;
                set(&mut frames, dst, Value::Bool(value))?;
            }
            I::Less { dst, lhs, rhs } => {
                comparison(&mut frames, image, dst, lhs, rhs, Ordering::is_lt)?;
            }
            I::LessEqual { dst, lhs, rhs } => {
                comparison(&mut frames, image, dst, lhs, rhs, Ordering::is_le)?;
            }
            I::Greater { dst, lhs, rhs } => {
                comparison(&mut frames, image, dst, lhs, rhs, Ordering::is_gt)?;
            }
            I::GreaterEqual { dst, lhs, rhs } => {
                comparison(&mut frames, image, dst, lhs, rhs, Ordering::is_ge)?;
            }
            I::Jump { target } => jump(&mut frames, target)?,
            I::JumpIfFalse { condition, target } => {
                if !boolean(read(&frames, condition)?)? {
                    jump(&mut frames, target)?;
                }
            }
            I::JumpIfTrue { condition, target } => {
                if boolean(read(&frames, condition)?)? {
                    jump(&mut frames, target)?;
                }
            }
            I::Call {
                dst,
                callee: Callee::Body(body),
                arguments,
                count,
            } => call_body(&mut frames, image, dst, body, arguments, count, &mut budget)?,
            I::Call {
                dst,
                callee: Callee::Builtin(builtin),
                arguments,
                ..
            } => call_builtin(
                &mut frames,
                image,
                platform,
                dst,
                builtin,
                arguments,
                &mut budget,
            )?,
            I::Return { src } => {
                if let Some(outcome) = return_from_frame(&mut frames, src, &mut budget)? {
                    return Ok(outcome);
                }
            }
        }
    }
}

fn admit_call<E>(
    limits: ExecutionLimits,
    depth: usize,
    callee: u32,
    site: Option<CallSite>,
) -> Result<(), ExecutionError<E>> {
    if depth >= limits.max_frames {
        let attempted = u64::try_from(depth)
            .ok()
            .and_then(|depth| depth.checked_add(1))
            .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
        return Err(ExecutionError::ResourceLimit(ResourceLimit {
            limit: limits.max_frames,
            attempted,
            site,
            callee,
        }));
    }
    Ok(())
}

fn blank_registers(count: u32) -> Result<Vec<Value>, Trap> {
    let count = count as usize;
    let mut registers = Vec::new();
    registers
        .try_reserve_exact(count)
        .map_err(|_| Trap::AllocationFailed)?;
    registers.resize(count, Value::Uninitialized);
    Ok(registers)
}

#[inline]
fn next_instruction<E>(
    image: &Image,
    frames: &mut [Frame],
) -> Result<Instruction, ExecutionError<E>> {
    let frame = frames
        .last_mut()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    let body = image
        .bodies()
        .get(frame.body as usize)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    let instruction = body
        .code()
        .get(frame.pc)
        .copied()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    frame.pc = frame
        .pc
        .checked_add(1)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    Ok(instruction)
}

fn set<E>(frames: &mut [Frame], register: u32, value: Value) -> Result<(), ExecutionError<E>> {
    let frame = frames
        .last_mut()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    write_register(frame, register, value)
}

fn read<E>(frames: &[Frame], register: u32) -> Result<Value, ExecutionError<E>> {
    let value = frames
        .last()
        .and_then(|frame| frame.registers.get(register as usize))
        .copied()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    if value == Value::Uninitialized {
        return Err(ExecutionError::Trap(Trap::UninitializedRegister));
    }
    Ok(value)
}

fn take<E>(frames: &mut [Frame], register: u32) -> Result<Value, ExecutionError<E>> {
    let slot = frames
        .last_mut()
        .and_then(|frame| frame.registers.get_mut(register as usize))
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    let value = core::mem::replace(slot, Value::Uninitialized);
    if value == Value::Uninitialized {
        return Err(ExecutionError::Trap(Trap::UninitializedRegister));
    }
    Ok(value)
}

fn integer_binary<E>(
    frames: &mut [Frame],
    dst: u32,
    lhs: u32,
    rhs: u32,
    operation: fn(i64, i64) -> Option<i64>,
) -> Result<(), ExecutionError<E>> {
    let lhs = integer(read(frames, lhs)?)?;
    let rhs = integer(read(frames, rhs)?)?;
    let value = operation(lhs, rhs).ok_or(ExecutionError::Trap(Trap::ArithmeticOverflow))?;
    set(frames, dst, Value::Int(value))
}

fn integer_division<E>(
    frames: &mut [Frame],
    dst: u32,
    lhs: u32,
    rhs: u32,
    operation: fn(i64, i64) -> Option<i64>,
) -> Result<(), ExecutionError<E>> {
    if integer(read(frames, rhs)?)? == 0 {
        return Err(ExecutionError::Trap(Trap::DivisionByZero));
    }
    integer_binary(frames, dst, lhs, rhs, operation)
}

fn integer_immediate<E>(
    frames: &mut [Frame],
    dst: u32,
    src: u32,
    immediate: i64,
    operation: fn(i64, i64) -> Option<i64>,
) -> Result<(), ExecutionError<E>> {
    let source = integer(read(frames, src)?)?;
    let value =
        operation(source, immediate).ok_or(ExecutionError::Trap(Trap::ArithmeticOverflow))?;
    set(frames, dst, Value::Int(value))
}

fn integer_immediate_division<E>(
    frames: &mut [Frame],
    dst: u32,
    src: u32,
    immediate: i64,
    operation: fn(i64, i64) -> Option<i64>,
) -> Result<(), ExecutionError<E>> {
    if immediate == 0 {
        return Err(ExecutionError::Trap(Trap::DivisionByZero));
    }
    integer_immediate(frames, dst, src, immediate, operation)
}

fn integer<E>(value: Value) -> Result<i64, ExecutionError<E>> {
    match value {
        Value::Int(value) => Ok(value),
        _ => Err(ExecutionError::Trap(Trap::TypeMismatch)),
    }
}

fn boolean<E>(value: Value) -> Result<bool, ExecutionError<E>> {
    match value {
        Value::Bool(value) => Ok(value),
        _ => Err(ExecutionError::Trap(Trap::TypeMismatch)),
    }
}

fn equal<E>(image: &Image, lhs: Value, rhs: Value) -> Result<bool, ExecutionError<E>> {
    match (lhs, rhs) {
        (Value::Int(lhs), Value::Int(rhs)) => Ok(lhs == rhs),
        (Value::Bool(lhs), Value::Bool(rhs)) => Ok(lhs == rhs),
        (Value::String(lhs), Value::String(rhs)) => {
            let lhs = string_at(image, lhs)?;
            let rhs = string_at(image, rhs)?;
            Ok(lhs == rhs)
        }
        (Value::Unit, Value::Unit) => Ok(true),
        _ => Err(ExecutionError::Trap(Trap::TypeMismatch)),
    }
}

fn comparison<E>(
    frames: &mut [Frame],
    image: &Image,
    dst: u32,
    lhs: u32,
    rhs: u32,
    predicate: fn(Ordering) -> bool,
) -> Result<(), ExecutionError<E>> {
    let ordering = match (read(frames, lhs)?, read(frames, rhs)?) {
        (Value::Int(lhs), Value::Int(rhs)) => lhs.cmp(&rhs),
        (Value::String(lhs), Value::String(rhs)) => {
            let lhs = string_at(image, lhs)?;
            let rhs = string_at(image, rhs)?;
            lhs.cmp(rhs)
        }
        _ => return Err(ExecutionError::Trap(Trap::TypeMismatch)),
    };
    set(frames, dst, Value::Bool(predicate(ordering)))
}

fn jump<E>(frames: &mut [Frame], target: u32) -> Result<(), ExecutionError<E>> {
    let frame = frames
        .last_mut()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    frame.pc = target as usize;
    Ok(())
}

fn call_body<E>(
    frames: &mut Vec<Frame>,
    image: &Image,
    dst: u32,
    body: u32,
    arguments: u32,
    count: u32,
    budget: &mut ExecutionBudget,
) -> Result<(), ExecutionError<E>> {
    let caller = frames
        .last()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    let pc = caller
        .pc
        .checked_sub(1)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    admit_call(
        budget.limits,
        frames.len(),
        body,
        Some(CallSite {
            body: caller.body,
            pc,
        }),
    )?;
    let target = image
        .bodies()
        .get(body as usize)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    if target.parameter_count() != count {
        return Err(ExecutionError::Trap(Trap::InvalidState));
    }
    let end = arguments
        .checked_add(count)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    let source = caller
        .registers
        .get(arguments as usize..end as usize)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    if source.contains(&Value::Uninitialized) {
        return Err(ExecutionError::Trap(Trap::UninitializedRegister));
    }
    let new_live_registers = budget
        .live_registers
        .checked_add(target.registers() as usize)
        .ok_or(ExecutionError::Trap(Trap::LiveRegisterLimitExceeded))?;
    if new_live_registers > budget.limits.max_live_registers {
        return Err(ExecutionError::Trap(Trap::LiveRegisterLimitExceeded));
    }
    let mut registers = blank_registers(target.registers()).map_err(ExecutionError::Trap)?;
    registers[..source.len()].copy_from_slice(source);
    frames
        .try_reserve(1)
        .map_err(|_| ExecutionError::Trap(Trap::AllocationFailed))?;
    frames.push(Frame {
        body,
        pc: 0,
        registers,
        return_to: Some(dst),
    });
    budget.live_registers = new_live_registers;
    Ok(())
}

fn call_builtin<P: Platform>(
    frames: &mut [Frame],
    image: &Image,
    platform: &mut P,
    dst: u32,
    builtin: Builtin,
    arguments: u32,
    budget: &mut ExecutionBudget,
) -> Result<(), ExecutionError<P::Error>> {
    let string = match read(frames, arguments)? {
        Value::String(index) => string_at(image, index)?,
        _ => return Err(ExecutionError::Trap(Trap::TypeMismatch)),
    };
    match builtin {
        Builtin::Print => {
            let length = string
                .len()
                .checked_add(1)
                .ok_or(ExecutionError::Trap(Trap::AllocationFailed))?;
            budget.output(length).map_err(ExecutionError::Trap)?;
            let mut line = String::new();
            line.try_reserve_exact(length)
                .map_err(|_| ExecutionError::Trap(Trap::AllocationFailed))?;
            line.push_str(string);
            line.push('\n');
            platform.stdout(&line).map_err(ExecutionError::Platform)?;
        }
        Builtin::Eprint => {
            budget.output(string.len()).map_err(ExecutionError::Trap)?;
            platform.stderr(string).map_err(ExecutionError::Platform)?;
        }
        Builtin::Panic => {
            let mut message = String::new();
            message
                .try_reserve_exact(string.len())
                .map_err(|_| ExecutionError::Trap(Trap::AllocationFailed))?;
            message.push_str(string);
            return Err(ExecutionError::Trap(Trap::Panic(message)));
        }
    }
    set(frames, dst, Value::Unit)
}

#[inline]
fn return_from_frame<E>(
    frames: &mut Vec<Frame>,
    src: u32,
    budget: &mut ExecutionBudget,
) -> Result<Option<Outcome>, ExecutionError<E>> {
    let value = take(frames, src)?;
    let frame = frames
        .pop()
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    budget.live_registers = budget
        .live_registers
        .checked_sub(frame.registers.len())
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    match (frames.last_mut(), frame.return_to) {
        (Some(caller), Some(dst)) => write_register(caller, dst, value)?,
        (None, None) if value == Value::Unit => return Ok(Some(Outcome)),
        (None, None) => return Err(ExecutionError::Trap(Trap::EntryReturnedValue)),
        _ => return Err(ExecutionError::Trap(Trap::InvalidState)),
    }
    Ok(None)
}

fn write_register<E>(
    frame: &mut Frame,
    register: u32,
    value: Value,
) -> Result<(), ExecutionError<E>> {
    let slot = frame
        .registers
        .get_mut(register as usize)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))?;
    *slot = value;
    Ok(())
}

fn string_at<E>(image: &Image, index: u32) -> Result<&str, ExecutionError<E>> {
    image
        .strings()
        .get(index as usize)
        .map(String::as_str)
        .ok_or(ExecutionError::Trap(Trap::InvalidState))
}
