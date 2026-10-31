use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_ITEMS: usize = 1_048_576;
const MAX_REGISTERS: u32 = 1_048_576;
const MAX_VALIDATION_CELLS: usize = MAX_ARTIFACT_BYTES;
const MAX_VALIDATION_TRANSFERS: usize = 3 * MAX_VALIDATION_CELLS;

const UNINITIALIZED: u8 = 1 << 0;
const INT: u8 = 1 << 1;
const BOOL: u8 = 1 << 2;
const STRING: u8 = 1 << 3;
const UNIT: u8 = 1 << 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValueType {
    Int,
    Bool,
    String,
    Unit,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct ImportSet(u8);

impl ImportSet {
    pub const STDOUT: Self = Self(1 << 0);
    pub const STDERR: Self = Self(1 << 1);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, import: Self) -> bool {
        self.0 & import.0 == import.0
    }

    pub(crate) const fn from_bits(bits: u8) -> Option<Self> {
        if bits & !(Self::STDOUT.0 | Self::STDERR.0) == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    fn insert(&mut self, import: Self) {
        self.0 |= import.0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Builtin {
    Print,
    Eprint,
    Panic,
}

impl Builtin {
    pub(crate) const fn arity(self) -> u32 {
        1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Callee {
    Body(u32),
    Builtin(Builtin),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Instruction {
    Nop,
    Int {
        dst: u32,
        value: i64,
    },
    Bool {
        dst: u32,
        value: bool,
    },
    String {
        dst: u32,
        string: u32,
    },
    Unit {
        dst: u32,
    },
    Copy {
        dst: u32,
        src: u32,
    },
    Move {
        dst: u32,
        src: u32,
    },
    Release {
        register: u32,
    },
    AddInt {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    SubInt {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    MulInt {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    DivInt {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    RemInt {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    AddIntImmediate {
        dst: u32,
        src: u32,
        value: i64,
    },
    SubIntImmediate {
        dst: u32,
        src: u32,
        value: i64,
    },
    MulIntImmediate {
        dst: u32,
        src: u32,
        value: i64,
    },
    DivIntImmediate {
        dst: u32,
        src: u32,
        value: i64,
    },
    RemIntImmediate {
        dst: u32,
        src: u32,
        value: i64,
    },
    NegateInt {
        dst: u32,
        src: u32,
    },
    Not {
        dst: u32,
        src: u32,
    },
    Equal {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    NotEqual {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    Less {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    LessEqual {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    Greater {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    GreaterEqual {
        dst: u32,
        lhs: u32,
        rhs: u32,
    },
    Jump {
        target: u32,
    },
    JumpIfFalse {
        condition: u32,
        target: u32,
    },
    JumpIfTrue {
        condition: u32,
        target: u32,
    },
    Call {
        dst: u32,
        callee: Callee,
        arguments: u32,
        count: u32,
    },
    Return {
        src: u32,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Body {
    parameters: Vec<ValueType>,
    result: ValueType,
    registers: u32,
    code: Vec<Instruction>,
}

impl Body {
    pub fn new(
        parameters: Vec<ValueType>,
        result: ValueType,
        registers: u32,
        code: Vec<Instruction>,
    ) -> Result<Self, ValidationError> {
        if registers > MAX_REGISTERS {
            return Err(ValidationError::TooManyRegisters);
        }
        if parameters.len() > MAX_ITEMS {
            return Err(ValidationError::TooManyParameters);
        }
        if parameters.len() > registers as usize {
            return Err(ValidationError::ParametersExceedRegisters);
        }
        if code.is_empty() {
            return Err(ValidationError::EmptyBody);
        }
        if code.len() > MAX_ITEMS {
            return Err(ValidationError::TooManyInstructions);
        }
        Ok(Self {
            parameters,
            result,
            registers,
            code,
        })
    }

    pub fn params(&self) -> u32 {
        self.parameters.len() as u32
    }

    pub fn parameter_types(&self) -> &[ValueType] {
        &self.parameters
    }

    pub fn result(&self) -> ValueType {
        self.result
    }

    pub fn registers(&self) -> u32 {
        self.registers
    }

    pub fn code(&self) -> &[Instruction] {
        &self.code
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Image {
    entry: u32,
    strings: Vec<String>,
    bodies: Vec<Body>,
}

impl Image {
    pub fn new(
        entry: u32,
        strings: Vec<String>,
        bodies: Vec<Body>,
    ) -> Result<Self, ValidationError> {
        if strings.len() > MAX_ITEMS {
            return Err(ValidationError::TooManyStrings);
        }
        if strings.iter().any(|string| string.len() > MAX_ITEMS) {
            return Err(ValidationError::StringTooLong);
        }
        if bodies.is_empty() {
            return Err(ValidationError::NoBodies);
        }
        if bodies.len() > MAX_ITEMS {
            return Err(ValidationError::TooManyBodies);
        }
        let image = Self {
            entry,
            strings,
            bodies,
        };
        image.validate()?;
        Ok(image)
    }

    pub fn entry(&self) -> u32 {
        self.entry
    }

    pub fn strings(&self) -> &[String] {
        &self.strings
    }

    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }

    pub fn imports(&self) -> ImportSet {
        let mut imports = ImportSet::default();
        for instruction in self.bodies.iter().flat_map(|body| &body.code) {
            if let Instruction::Call {
                callee: Callee::Builtin(builtin),
                ..
            } = instruction
            {
                match builtin {
                    Builtin::Print => imports.insert(ImportSet::STDOUT),
                    Builtin::Eprint => imports.insert(ImportSet::STDERR),
                    Builtin::Panic => {}
                }
            }
        }
        imports
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        let mut instruction_count = 0_usize;
        let mut validation_cells = 0_usize;
        for body in &self.bodies {
            instruction_count = instruction_count
                .checked_add(body.code.len())
                .ok_or(ValidationError::TooManyTotalInstructions)?;
            if instruction_count > MAX_ITEMS {
                return Err(ValidationError::TooManyTotalInstructions);
            }
            let body_cells = (body.registers as usize)
                .checked_mul(body.code.len())
                .ok_or(ValidationError::ValidationStateTooLarge)?;
            validation_cells = validation_cells
                .checked_add(body_cells)
                .ok_or(ValidationError::ValidationStateTooLarge)?;
            if validation_cells > MAX_VALIDATION_CELLS {
                return Err(ValidationError::ValidationStateTooLarge);
            }
        }
        let entry = self
            .bodies
            .get(self.entry as usize)
            .ok_or(ValidationError::EntryOutOfBounds)?;
        if self.entry != 0 {
            return Err(ValidationError::NonCanonicalEntry);
        }
        if !entry.parameters.is_empty() {
            return Err(ValidationError::EntryHasParameters);
        }
        if entry.result != ValueType::Unit {
            return Err(ValidationError::EntryResultIsNotUnit);
        }
        if self.strings.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(ValidationError::NonCanonicalStrings);
        }
        for (body_index, body) in self.bodies.iter().enumerate() {
            self.validate_body_structure(body_index, body)?;
        }
        self.validate_body_order()?;
        self.validate_string_uses()?;
        let mut budget = ValidationBudget::new();
        for (body_index, body) in self.bodies.iter().enumerate() {
            self.validate_body_types(body_index, body, &mut budget)?;
        }
        Ok(())
    }

    fn validate_body_structure(
        &self,
        body_index: usize,
        body: &Body,
    ) -> Result<(), ValidationError> {
        for (pc, instruction) in body.code.iter().copied().enumerate() {
            let (registers, register_count) = registers(instruction);
            for register in &registers[..register_count] {
                if *register >= body.registers {
                    return Err(ValidationError::RegisterOutOfBounds {
                        body: body_index,
                        pc,
                    });
                }
            }
            match instruction {
                Instruction::String { string, .. } => {
                    if string as usize >= self.strings.len() {
                        return Err(ValidationError::StringOutOfBounds {
                            body: body_index,
                            pc,
                        });
                    }
                }
                Instruction::Jump { target }
                | Instruction::JumpIfFalse { target, .. }
                | Instruction::JumpIfTrue { target, .. } => {
                    if target as usize >= body.code.len() {
                        return Err(ValidationError::JumpOutOfBounds {
                            body: body_index,
                            pc,
                        });
                    }
                }
                Instruction::Call {
                    callee,
                    arguments,
                    count,
                    ..
                } => {
                    let end = arguments.checked_add(count).ok_or(
                        ValidationError::ArgumentWindowOutOfBounds {
                            body: body_index,
                            pc,
                        },
                    )?;
                    if end > body.registers {
                        return Err(ValidationError::ArgumentWindowOutOfBounds {
                            body: body_index,
                            pc,
                        });
                    }
                    let arity = match callee {
                        Callee::Body(target) => self
                            .bodies
                            .get(target as usize)
                            .ok_or(ValidationError::BodyOutOfBounds {
                                body: body_index,
                                pc,
                            })?
                            .params(),
                        Callee::Builtin(builtin) => builtin.arity(),
                    };
                    if count != arity {
                        return Err(ValidationError::ArityMismatch {
                            body: body_index,
                            pc,
                        });
                    }
                }
                _ => {}
            }
            if pc + 1 == body.code.len() && instruction_has_fallthrough(instruction) {
                return Err(ValidationError::FallsOffBody { body: body_index });
            }
        }
        Ok(())
    }

    fn validate_body_order(&self) -> Result<(), ValidationError> {
        let mut discovered = Vec::new();
        discovered
            .try_reserve_exact(self.bodies.len())
            .map_err(|_| ValidationError::AllocationFailed)?;
        discovered.resize(self.bodies.len(), false);
        discovered[0] = true;
        let mut pending = VecDeque::new();
        enqueue(&mut pending, 0)?;
        let mut next = 1_usize;
        while let Some(body_index) = pending.pop_front() {
            for (pc, instruction) in self.bodies[body_index].code.iter().enumerate() {
                let Instruction::Call {
                    callee: Callee::Body(target),
                    ..
                } = instruction
                else {
                    continue;
                };
                let target = *target as usize;
                if !discovered[target] {
                    if target != next {
                        return Err(ValidationError::NonCanonicalBodyOrder {
                            body: body_index,
                            pc,
                        });
                    }
                    discovered[target] = true;
                    next += 1;
                    enqueue(&mut pending, target)?;
                }
            }
        }
        if next != self.bodies.len() {
            return Err(ValidationError::UnreachableBody);
        }
        Ok(())
    }

    fn validate_string_uses(&self) -> Result<(), ValidationError> {
        let mut used = Vec::new();
        used.try_reserve_exact(self.strings.len())
            .map_err(|_| ValidationError::AllocationFailed)?;
        used.resize(self.strings.len(), false);
        for instruction in self.bodies.iter().flat_map(|body| &body.code) {
            if let Instruction::String { string, .. } = instruction {
                used[*string as usize] = true;
            }
        }
        if used.into_iter().any(|used| !used) {
            return Err(ValidationError::UnusedString);
        }
        Ok(())
    }

    fn validate_body_types(
        &self,
        body_index: usize,
        body: &Body,
        budget: &mut ValidationBudget,
    ) -> Result<(), ValidationError> {
        let registers = body.registers as usize;
        let cells = registers
            .checked_mul(body.code.len())
            .ok_or(ValidationError::ValidationStateTooLarge)?;

        let mut states = Vec::new();
        states
            .try_reserve_exact(cells)
            .map_err(|_| ValidationError::AllocationFailed)?;
        states.resize(cells, 0_u8);
        let mut reached = Vec::new();
        reached
            .try_reserve_exact(body.code.len())
            .map_err(|_| ValidationError::AllocationFailed)?;
        reached.resize(body.code.len(), false);
        let mut queued = Vec::new();
        queued
            .try_reserve_exact(body.code.len())
            .map_err(|_| ValidationError::AllocationFailed)?;
        queued.resize(body.code.len(), false);
        let mut scratch = Vec::new();
        scratch
            .try_reserve_exact(registers)
            .map_err(|_| ValidationError::AllocationFailed)?;
        scratch.resize(registers, UNINITIALIZED);

        if registers != 0 {
            states[..registers].fill(UNINITIALIZED);
            for (slot, ty) in body.parameters.iter().copied().enumerate() {
                states[slot] = type_mask(ty);
            }
        }
        reached[0] = true;
        queued[0] = true;
        let mut pending = VecDeque::new();
        enqueue(&mut pending, 0)?;

        while let Some(pc) = pending.pop_front() {
            budget.spend(registers)?;
            queued[pc] = false;
            let start = pc * registers;
            scratch.copy_from_slice(&states[start..start + registers]);
            let instruction = body.code[pc];
            use Instruction as I;
            match instruction {
                I::Nop => propagate_fallthrough(
                    pc,
                    &scratch,
                    registers,
                    &mut states,
                    &mut reached,
                    &mut queued,
                    &mut pending,
                )?,
                I::Int { dst, .. } => {
                    write_type(&mut scratch, dst, INT);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Bool { dst, .. } => {
                    write_type(&mut scratch, dst, BOOL);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::String { dst, .. } => {
                    write_type(&mut scratch, dst, STRING);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Unit { dst } => {
                    write_type(&mut scratch, dst, UNIT);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Copy { dst, src } => {
                    let value = read_initialized(&scratch, src, body_index, pc)?;
                    write_type(&mut scratch, dst, value);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Move { dst, src } => {
                    let value = read_initialized(&scratch, src, body_index, pc)?;
                    if dst != src {
                        write_type(&mut scratch, src, UNINITIALIZED);
                        write_type(&mut scratch, dst, value);
                    }
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Release { register } => {
                    read_initialized(&scratch, register, body_index, pc)?;
                    write_type(&mut scratch, register, UNINITIALIZED);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::AddInt { dst, lhs, rhs }
                | I::SubInt { dst, lhs, rhs }
                | I::MulInt { dst, lhs, rhs }
                | I::DivInt { dst, lhs, rhs }
                | I::RemInt { dst, lhs, rhs } => {
                    require_type(&scratch, lhs, INT, body_index, pc)?;
                    require_type(&scratch, rhs, INT, body_index, pc)?;
                    write_type(&mut scratch, dst, INT);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::AddIntImmediate { dst, src, .. }
                | I::SubIntImmediate { dst, src, .. }
                | I::MulIntImmediate { dst, src, .. }
                | I::DivIntImmediate { dst, src, .. }
                | I::RemIntImmediate { dst, src, .. }
                | I::NegateInt { dst, src } => {
                    require_type(&scratch, src, INT, body_index, pc)?;
                    write_type(&mut scratch, dst, INT);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Not { dst, src } => {
                    require_type(&scratch, src, BOOL, body_index, pc)?;
                    write_type(&mut scratch, dst, BOOL);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Equal { dst, lhs, rhs } | I::NotEqual { dst, lhs, rhs } => {
                    let lhs = read_initialized(&scratch, lhs, body_index, pc)?;
                    let rhs = read_initialized(&scratch, rhs, body_index, pc)?;
                    if !is_exact_type(lhs) || lhs != rhs {
                        return Err(ValidationError::TypeMismatch {
                            body: body_index,
                            pc,
                        });
                    }
                    write_type(&mut scratch, dst, BOOL);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Less { dst, lhs, rhs }
                | I::LessEqual { dst, lhs, rhs }
                | I::Greater { dst, lhs, rhs }
                | I::GreaterEqual { dst, lhs, rhs } => {
                    let lhs = read_initialized(&scratch, lhs, body_index, pc)?;
                    let rhs = read_initialized(&scratch, rhs, body_index, pc)?;
                    if lhs != rhs || !matches!(lhs, INT | STRING) {
                        return Err(ValidationError::TypeMismatch {
                            body: body_index,
                            pc,
                        });
                    }
                    write_type(&mut scratch, dst, BOOL);
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Jump { target } => propagate_state(
                    target as usize,
                    &scratch,
                    registers,
                    &mut states,
                    &mut reached,
                    &mut queued,
                    &mut pending,
                )?,
                I::JumpIfFalse { condition, target } | I::JumpIfTrue { condition, target } => {
                    require_type(&scratch, condition, BOOL, body_index, pc)?;
                    propagate_state(
                        target as usize,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Call {
                    dst,
                    callee: Callee::Body(called),
                    arguments,
                    ..
                } => {
                    let called = &self.bodies[called as usize];
                    for (offset, expected) in called.parameters.iter().copied().enumerate() {
                        require_type(
                            &scratch,
                            arguments + offset as u32,
                            type_mask(expected),
                            body_index,
                            pc,
                        )?;
                    }
                    write_type(&mut scratch, dst, type_mask(called.result));
                    propagate_fallthrough(
                        pc,
                        &scratch,
                        registers,
                        &mut states,
                        &mut reached,
                        &mut queued,
                        &mut pending,
                    )?;
                }
                I::Call {
                    dst,
                    callee: Callee::Builtin(builtin),
                    arguments,
                    ..
                } => {
                    require_type(&scratch, arguments, STRING, body_index, pc)?;
                    if builtin != Builtin::Panic {
                        write_type(&mut scratch, dst, UNIT);
                        propagate_fallthrough(
                            pc,
                            &scratch,
                            registers,
                            &mut states,
                            &mut reached,
                            &mut queued,
                            &mut pending,
                        )?;
                    }
                }
                I::Return { src } => {
                    require_type(&scratch, src, type_mask(body.result), body_index, pc)?;
                }
            }
        }
        Ok(())
    }
}

struct ValidationBudget {
    remaining_transfers: usize,
}

impl ValidationBudget {
    const fn new() -> Self {
        Self {
            remaining_transfers: MAX_VALIDATION_TRANSFERS,
        }
    }

    fn spend(&mut self, registers: usize) -> Result<(), ValidationError> {
        let transfers = registers
            .checked_mul(3)
            .ok_or(ValidationError::ValidationWorkExceeded)?;
        self.remaining_transfers = self
            .remaining_transfers
            .checked_sub(transfers)
            .ok_or(ValidationError::ValidationWorkExceeded)?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValidationError {
    TooManyRegisters,
    TooManyParameters,
    ParametersExceedRegisters,
    EmptyBody,
    TooManyInstructions,
    TooManyTotalInstructions,
    TooManyStrings,
    StringTooLong,
    NoBodies,
    TooManyBodies,
    EntryOutOfBounds,
    NonCanonicalEntry,
    EntryHasParameters,
    EntryResultIsNotUnit,
    NonCanonicalStrings,
    UnusedString,
    NonCanonicalBodyOrder { body: usize, pc: usize },
    UnreachableBody,
    ValidationStateTooLarge,
    ValidationWorkExceeded,
    AllocationFailed,
    RegisterOutOfBounds { body: usize, pc: usize },
    StringOutOfBounds { body: usize, pc: usize },
    JumpOutOfBounds { body: usize, pc: usize },
    ArgumentWindowOutOfBounds { body: usize, pc: usize },
    BodyOutOfBounds { body: usize, pc: usize },
    ArityMismatch { body: usize, pc: usize },
    FallsOffBody { body: usize },
    UninitializedRegister { body: usize, pc: usize },
    TypeMismatch { body: usize, pc: usize },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TooManyRegisters => "body has too many registers",
            Self::TooManyParameters => "body has too many parameters",
            Self::ParametersExceedRegisters => "body parameters exceed its registers",
            Self::EmptyBody => "body has no instructions",
            Self::TooManyInstructions => "body has too many instructions",
            Self::TooManyTotalInstructions => "image has too many total instructions",
            Self::TooManyStrings => "image has too many strings",
            Self::StringTooLong => "image contains a string that is too long",
            Self::NoBodies => "image has no bodies",
            Self::TooManyBodies => "image has too many bodies",
            Self::EntryOutOfBounds => "entry body is out of bounds",
            Self::NonCanonicalEntry => "entry body is not first",
            Self::EntryHasParameters => "entry body requires arguments",
            Self::EntryResultIsNotUnit => "entry body does not return unit",
            Self::NonCanonicalStrings => "image strings are not strictly ordered",
            Self::UnusedString => "image contains an unused string",
            Self::NonCanonicalBodyOrder { .. } => "image bodies are not in discovery order",
            Self::UnreachableBody => "image contains an unreachable body",
            Self::ValidationStateTooLarge => "image requires too much validation state",
            Self::ValidationWorkExceeded => "image requires too much validation work",
            Self::AllocationFailed => "image validation allocation failed",
            Self::RegisterOutOfBounds { .. } => "instruction register is out of bounds",
            Self::StringOutOfBounds { .. } => "instruction string is out of bounds",
            Self::JumpOutOfBounds { .. } => "instruction jump target is out of bounds",
            Self::ArgumentWindowOutOfBounds { .. } => "call argument window is out of bounds",
            Self::BodyOutOfBounds { .. } => "call body is out of bounds",
            Self::ArityMismatch { .. } => "call argument count does not match its callee",
            Self::FallsOffBody { .. } => "body can fall past its last instruction",
            Self::UninitializedRegister { .. } => "instruction may read an uninitialized register",
            Self::TypeMismatch { .. } => "instruction may read a register with the wrong type",
        })
    }
}

impl core::error::Error for ValidationError {}

fn registers(instruction: Instruction) -> ([u32; 3], usize) {
    use Instruction as I;
    match instruction {
        I::Nop | I::Jump { .. } => ([0; 3], 0),
        I::Int { dst, .. } | I::Bool { dst, .. } | I::String { dst, .. } | I::Unit { dst } => {
            ([dst, 0, 0], 1)
        }
        I::Copy { dst, src }
        | I::Move { dst, src }
        | I::NegateInt { dst, src }
        | I::Not { dst, src }
        | I::AddIntImmediate { dst, src, .. }
        | I::SubIntImmediate { dst, src, .. }
        | I::MulIntImmediate { dst, src, .. }
        | I::DivIntImmediate { dst, src, .. }
        | I::RemIntImmediate { dst, src, .. } => ([dst, src, 0], 2),
        I::Release { register } | I::Return { src: register } => ([register, 0, 0], 1),
        I::AddInt { dst, lhs, rhs }
        | I::SubInt { dst, lhs, rhs }
        | I::MulInt { dst, lhs, rhs }
        | I::DivInt { dst, lhs, rhs }
        | I::RemInt { dst, lhs, rhs }
        | I::Equal { dst, lhs, rhs }
        | I::NotEqual { dst, lhs, rhs }
        | I::Less { dst, lhs, rhs }
        | I::LessEqual { dst, lhs, rhs }
        | I::Greater { dst, lhs, rhs }
        | I::GreaterEqual { dst, lhs, rhs } => ([dst, lhs, rhs], 3),
        I::JumpIfFalse { condition, .. } | I::JumpIfTrue { condition, .. } => {
            ([condition, 0, 0], 1)
        }
        I::Call { dst, .. } => ([dst, 0, 0], 1),
    }
}

fn instruction_has_fallthrough(instruction: Instruction) -> bool {
    !matches!(
        instruction,
        Instruction::Jump { .. }
            | Instruction::Return { .. }
            | Instruction::Call {
                callee: Callee::Builtin(Builtin::Panic),
                ..
            }
    )
}

fn enqueue(pending: &mut VecDeque<usize>, value: usize) -> Result<(), ValidationError> {
    pending
        .try_reserve(1)
        .map_err(|_| ValidationError::AllocationFailed)?;
    pending.push_back(value);
    Ok(())
}

const fn type_mask(ty: ValueType) -> u8 {
    match ty {
        ValueType::Int => INT,
        ValueType::Bool => BOOL,
        ValueType::String => STRING,
        ValueType::Unit => UNIT,
    }
}

fn propagate_fallthrough(
    pc: usize,
    state: &[u8],
    registers: usize,
    states: &mut [u8],
    reached: &mut [bool],
    queued: &mut [bool],
    pending: &mut VecDeque<usize>,
) -> Result<(), ValidationError> {
    propagate_state(pc + 1, state, registers, states, reached, queued, pending)
}

fn write_type(state: &mut [u8], register: u32, value: u8) {
    state[register as usize] = value;
}

fn read_initialized(
    state: &[u8],
    register: u32,
    body: usize,
    pc: usize,
) -> Result<u8, ValidationError> {
    let value = state[register as usize];
    if value == 0 || value & UNINITIALIZED != 0 {
        return Err(ValidationError::UninitializedRegister { body, pc });
    }
    Ok(value)
}

fn require_type(
    state: &[u8],
    register: u32,
    expected: u8,
    body: usize,
    pc: usize,
) -> Result<(), ValidationError> {
    if read_initialized(state, register, body, pc)? != expected {
        return Err(ValidationError::TypeMismatch { body, pc });
    }
    Ok(())
}

fn is_exact_type(value: u8) -> bool {
    matches!(value, INT | BOOL | STRING | UNIT)
}

fn propagate_state(
    target: usize,
    state: &[u8],
    registers: usize,
    states: &mut [u8],
    reached: &mut [bool],
    queued: &mut [bool],
    pending: &mut VecDeque<usize>,
) -> Result<(), ValidationError> {
    let start = target * registers;
    let destination = &mut states[start..start + registers];
    let changed = if reached[target] {
        let mut changed = false;
        for (destination, incoming) in destination.iter_mut().zip(state) {
            let merged = *destination | *incoming;
            changed |= merged != *destination;
            *destination = merged;
        }
        changed
    } else {
        destination.copy_from_slice(state);
        reached[target] = true;
        true
    };
    if changed && !queued[target] {
        queued[target] = true;
        enqueue(pending, target)?;
    }
    Ok(())
}
