use std::collections::VecDeque;
use std::fmt;

use wizrt::{Body, Builtin, Callee, EncodeError, Image, Instruction, ValidationError, ValueType};

use crate::check::Checked;
use crate::check::types::Ty;
use crate::check::world::FnInfo;
use crate::interp::ModuleUnit;
use wizexec::interp::ExecutionError;
use wizir::builtin::Builtin as CompilerBuiltin;
use wizir::code::Program;
use wizir::code::{
    Body as CompilerBody, BodyId, Callee as CompilerCallee, Mode as OperandMode, Op, Place, Rep,
    Root, Shape, TypeId,
};
use wizir::ids::MainAbi;

struct PortableSignature {
    parameters: Vec<ValueType>,
    result: ValueType,
}

struct Lowering<'program> {
    program: &'program Program,
    body_map: &'program [Option<u32>],
    string_map: &'program [Option<u32>],
}

impl Lowering<'_> {
    fn body(&self, source: &CompilerBody) -> Result<Vec<Instruction>, BuildError> {
        let mut code = reserved(source.code.len())?;
        for (pc, instruction) in source.code.iter().copied().enumerate() {
            let site = InstructionSite {
                body: &source.name,
                pc,
            };
            code.push(self.instruction(site, instruction)?);
        }
        Ok(code)
    }

    fn instruction(
        &self,
        site: InstructionSite<'_>,
        instruction: Op,
    ) -> Result<Instruction, BuildError> {
        use Instruction as I;
        if let Some(transfer) = lower_local_transfer(instruction) {
            return Ok(transfer);
        }
        Ok(match instruction {
            Op::Int(dst, value) => I::Int { dst, value },
            Op::Bool(dst, value) => I::Bool { dst, value },
            Op::Str(dst, string) => I::String {
                dst,
                string: self
                    .string_map
                    .get(string as usize)
                    .copied()
                    .flatten()
                    .ok_or(BuildError::InvalidCompilerProgram(
                        "used string has no portable index",
                    ))?,
            },
            Op::Unit(dst) => I::Unit { dst },
            Op::Release(register) => I::Release { register },
            Op::AddInt(dst, lhs, rhs) => I::AddInt { dst, lhs, rhs },
            Op::SubInt(dst, lhs, rhs) => I::SubInt { dst, lhs, rhs },
            Op::MulInt(dst, lhs, rhs) => I::MulInt { dst, lhs, rhs },
            Op::DivInt(dst, lhs, rhs) => I::DivInt { dst, lhs, rhs },
            Op::RemInt(dst, lhs, rhs) => I::RemInt { dst, lhs, rhs },
            Op::AddIntImm(dst, src, value) => I::AddIntImmediate { dst, src, value },
            Op::SubIntImm(dst, src, value) => I::SubIntImmediate { dst, src, value },
            Op::MulIntImm(dst, src, value) => I::MulIntImmediate { dst, src, value },
            Op::DivIntImm(dst, src, value) => I::DivIntImmediate { dst, src, value },
            Op::RemIntImm(dst, src, value) => I::RemIntImmediate { dst, src, value },
            Op::NegInt(dst, src) => I::NegateInt { dst, src },
            Op::Not(dst, src) => I::Not { dst, src },
            Op::Eq(dst, lhs, rhs) => I::Equal { dst, lhs, rhs },
            Op::Ne(dst, lhs, rhs) => I::NotEqual { dst, lhs, rhs },
            Op::Lt(dst, lhs, rhs) => I::Less { dst, lhs, rhs },
            Op::Le(dst, lhs, rhs) => I::LessEqual { dst, lhs, rhs },
            Op::Gt(dst, lhs, rhs) => I::Greater { dst, lhs, rhs },
            Op::Ge(dst, lhs, rhs) => I::GreaterEqual { dst, lhs, rhs },
            Op::Jump(target) | Op::BackEdge(target) => I::Jump { target },
            Op::JumpIfFalse(condition, target) => I::JumpIfFalse { condition, target },
            Op::JumpIfTrue(condition, target) => I::JumpIfTrue { condition, target },
            Op::Call(dst, callee, arguments, count, writebacks) => {
                if !self
                    .program
                    .writebacks
                    .get(writebacks as usize)
                    .is_some_and(Vec::is_empty)
                {
                    return unsupported(site, "call with inout writeback");
                }
                let callee = self.callee(site, callee)?;
                I::Call {
                    dst,
                    callee,
                    arguments,
                    count,
                }
            }
            Op::Return(src) => I::Return { src },
            Op::Cleanup(_, cleanup)
                if self
                    .program
                    .cleanups
                    .get(cleanup as usize)
                    .is_some_and(|plan| plan.entries.is_empty() && plan.vacancies.is_empty()) =>
            {
                I::Nop
            }
            // The image has no terminator for it; the `Never` call before it never returns.
            Op::Unreachable => I::Nop,
            Op::Panic(src) => I::Call {
                dst: src,
                callee: Callee::Builtin(Builtin::Panic),
                arguments: src,
                count: 1,
            },
            unsupported_instruction => {
                return unsupported(site, instruction_name(unsupported_instruction));
            }
        })
    }

    fn callee(
        &self,
        site: InstructionSite<'_>,
        callee: CompilerCallee,
    ) -> Result<Callee, BuildError> {
        match callee {
            CompilerCallee::Fn(function) => {
                let called = self.program.fns.get(function.0 as usize).copied().ok_or(
                    BuildError::InvalidCompilerProgram("called function is out of bounds"),
                )?;
                Ok(Callee::Body(mapped_body(self.body_map, called)?))
            }
            CompilerCallee::Dictionary(_) | CompilerCallee::Bound(..) => {
                unsupported(site, "dictionary call outside portable v1")
            }
            CompilerCallee::Builtin(builtin) => match self
                .program
                .world
                .builtins
                .get(builtin.0 as usize)
                .map(|builtin| &builtin.row.kind)
            {
                Some(CompilerBuiltin::Print) => Ok(Callee::Builtin(Builtin::Print)),
                Some(CompilerBuiltin::IoEprint) => Ok(Callee::Builtin(Builtin::Eprint)),
                Some(CompilerBuiltin::Panic) => Ok(Callee::Builtin(Builtin::Panic)),
                Some(_) => unsupported(site, "builtin outside the portable runtime"),
                None => Err(BuildError::InvalidCompilerProgram(
                    "called builtin is out of bounds",
                )),
            },
            _ => unsupported(site, "indirect or aggregate call"),
        }
    }
}

#[derive(Clone, Copy)]
struct InstructionSite<'body> {
    body: &'body str,
    pc: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BuildError {
    Preparation(ExecutionError),
    AllocationFailed,
    MissingMain,
    UnsupportedEntryCapability,
    UnsupportedEntryResult,
    UnsupportedBodyState {
        body: String,
    },
    UnsupportedSignature {
        body: String,
    },
    UnsupportedDomain {
        body: String,
        domain: &'static str,
    },
    UnsupportedInstruction {
        body: String,
        pc: usize,
        instruction: &'static str,
    },
    InvalidCompilerProgram(&'static str),
    InvalidPortableImage(ValidationError),
    Encoding(EncodeError),
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Preparation(error) => write!(formatter, "cannot prepare program: {error}"),
            Self::AllocationFailed => {
                formatter.write_str("cannot allocate portable bytecode storage")
            }
            Self::MissingMain => formatter.write_str("program has no `fn main()`"),
            Self::UnsupportedEntryCapability => formatter.write_str(
                "portable bytecode v1 cannot encode the host-provided `Caps` this entry takes: \
                 `wzi run` executes this program, a zero-parameter `fn main()` remains portable, \
                 and the portable capability ABI belongs to a later versioned image",
            ),
            Self::UnsupportedEntryResult => {
                formatter.write_str("portable bytecode v1 requires `main` to return `()`")
            }
            Self::UnsupportedBodyState { body } => {
                write!(formatter, "body `{body}` retains closures or resources")
            }
            Self::UnsupportedSignature { body } => write!(
                formatter,
                "body `{body}` does not have a monomorphic portable scalar signature"
            ),
            Self::UnsupportedDomain { body, domain } => write!(
                formatter,
                "body `{body}` computes in {domain}, which portable bytecode v1 does not carry"
            ),
            Self::UnsupportedInstruction {
                body,
                pc,
                instruction,
            } => write!(
                formatter,
                "body `{body}` instruction {pc} uses unsupported {instruction}"
            ),
            Self::InvalidCompilerProgram(message) => {
                write!(formatter, "compiler produced an invalid program: {message}")
            }
            Self::InvalidPortableImage(error) => {
                write!(
                    formatter,
                    "compiler produced invalid portable bytecode: {error}"
                )
            }
            Self::Encoding(error) => write!(formatter, "cannot encode portable bytecode: {error}"),
        }
    }
}

impl std::error::Error for BuildError {}

pub fn build(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Vec<u8>, BuildError> {
    wizrt::encode(&lower(checked, units)?).map_err(BuildError::Encoding)
}

pub fn lower(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Image, BuildError> {
    let entry_fn = checked.main_entry().ok_or(BuildError::MissingMain)?;
    if entry_fn.abi == MainAbi::RootCaps {
        return Err(BuildError::UnsupportedEntryCapability);
    }
    let program = crate::vm::compile(checked, units).map_err(BuildError::Preparation)?;
    let (entry, reachable) = portable_entry(&program)?;
    refuse_domains(checked, units, &program, &reachable)?;
    lower_program(&program, entry, &reachable)
}

pub fn lower_image(program: &Program) -> Result<Image, BuildError> {
    let (entry, reachable) = portable_entry(program)?;
    lower_program(program, entry, &reachable)
}

fn portable_entry(program: &Program) -> Result<(BodyId, Vec<usize>), BuildError> {
    let main = program.main.ok_or(BuildError::MissingMain)?;
    if main.abi == MainAbi::RootCaps {
        return Err(BuildError::UnsupportedEntryCapability);
    }
    let entry = program
        .fn_body(main.function)
        .ok_or(BuildError::InvalidCompilerProgram(
            "main has no bytecode body",
        ))?;
    let entry_body =
        program
            .bodies
            .get(entry.0 as usize)
            .ok_or(BuildError::InvalidCompilerProgram(
                "main body is out of bounds",
            ))?;
    if program.types.rep(entry_body.result) != Rep::Unit {
        return Err(BuildError::UnsupportedEntryResult);
    }

    Ok((entry, reachable_bodies(program, entry)?))
}

fn reserved<T>(capacity: usize) -> Result<Vec<T>, BuildError> {
    let mut items = Vec::new();
    items
        .try_reserve_exact(capacity)
        .map_err(|_| BuildError::AllocationFailed)?;
    Ok(items)
}

fn lower_local_transfer(instruction: Op) -> Option<Instruction> {
    let (dst, operand, borrow_copies) = match instruction {
        Op::Assign(dst, operand)
        | Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            operand,
        ) => (dst, operand, false),
        Op::Load(dst, operand) => (dst, operand, true),
        _ => return None,
    };
    let Place {
        root: Root::Local(src),
        path: 0,
    } = operand.place
    else {
        return None;
    };
    match operand.mode {
        OperandMode::Copy => Some(Instruction::Copy { dst, src }),
        OperandMode::Borrow if borrow_copies => Some(Instruction::Copy { dst, src }),
        OperandMode::Move => Some(Instruction::Move { dst, src }),
        OperandMode::Borrow => None,
    }
}

fn unsupported<T>(site: InstructionSite<'_>, instruction: &'static str) -> Result<T, BuildError> {
    Err(BuildError::UnsupportedInstruction {
        body: owned(site.body)?,
        pc: site.pc,
        instruction,
    })
}

fn instruction_name(instruction: Op) -> &'static str {
    match instruction {
        Op::Assign(_, operand)
        | Op::Store(_, operand)
        | Op::ReadPath(_, operand)
        | Op::WritePath(_, operand)
        | Op::Some(_, operand)
        | Op::IterElem(_, operand, _)
            if operand.mode == OperandMode::Borrow =>
        {
            "invalid operand domain"
        }
        Op::Decompose(..) => "Decompose",
        Op::Float(..) => "floating-point literal",
        Op::Number(..) => "fixed-width integer or raw float literal",
        Op::FnRef(..) | Op::BuiltinRef(..) | Op::StructCtorRef(..) | Op::VariantRef(..) => {
            "function or constructor value"
        }
        Op::ConstRef(..) => "constant reference",
        Op::Load(_, src) if src.place.path == 0 && matches!(src.place.root, Root::Capture(_)) => {
            "captured binding"
        }
        Op::Store(dst, src)
            if dst.path == 0
                && matches!(dst.root, Root::Capture(_))
                && src.place.path == 0
                && matches!(src.place.root, Root::Local(_)) =>
        {
            "captured binding"
        }
        Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::RemFloat(..)
        | Op::NegFloat(..) => "floating-point operation",
        Op::Numeric(..) | Op::NumericUnary(..) => "fixed-width, raw float, or bit operator",
        Op::JumpIfIntGe(..) | Op::IncrementInt(..) => "range-loop operation",
        Op::Cleanup(..) => "resource cleanup",
        Op::List(..)
        | Op::Tuple(..)
        | Op::Dictionary(..)
        | Op::Set(..)
        | Op::Deque(..)
        | Op::MapLit(..) => "aggregate construction",
        Op::Closure(..) => "closure construction",
        Op::ReadPath(..) | Op::WritePath(..) | Op::TupleWrite(..) | Op::CheckPlace(..) => {
            "aggregate projection"
        }
        Op::Concat(..) | Op::Format(..) => "string formatting",
        Op::IsVariant(..) | Op::Some(..) | Op::None(..) => "enum operation",
        Op::IterLen(..) | Op::IterAdvance(..) | Op::IterElem(..) => "aggregate iteration",
        Op::Spawn(..) | Op::Supervise(..) | Op::ScopeEnter | Op::ScopeExit => {
            "structured concurrency"
        }
        Op::CallDefault(..) => "default-argument call",
        Op::Assign(..) | Op::Load(..) | Op::Store(..) => "non-local transfer",
        Op::Call(..)
        | Op::Int(..)
        | Op::Bool(..)
        | Op::Str(..)
        | Op::Unit(..)
        | Op::Release(..)
        | Op::AddInt(..)
        | Op::SubInt(..)
        | Op::MulInt(..)
        | Op::DivInt(..)
        | Op::RemInt(..)
        | Op::AddIntImm(..)
        | Op::SubIntImm(..)
        | Op::MulIntImm(..)
        | Op::DivIntImm(..)
        | Op::RemIntImm(..)
        | Op::NegInt(..)
        | Op::Not(..)
        | Op::Eq(..)
        | Op::Ne(..)
        | Op::Lt(..)
        | Op::Le(..)
        | Op::Gt(..)
        | Op::Ge(..)
        | Op::Jump(..)
        | Op::BackEdge(..)
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::Return(..)
        | Op::Panic(..)
        | Op::Unreachable => "instruction the lowering refused",
    }
}

fn mapped_body(map: &[Option<u32>], body: BodyId) -> Result<u32, BuildError> {
    map.get(body.0 as usize)
        .copied()
        .flatten()
        .ok_or(BuildError::InvalidCompilerProgram(
            "called body has no portable index",
        ))
}

fn reachable_bodies(program: &Program, entry: BodyId) -> Result<Vec<usize>, BuildError> {
    let entry = entry.0 as usize;
    let mut discovered = filled(program.bodies.len(), false)?;
    discovered[entry] = true;

    let mut pending = VecDeque::new();
    pending
        .try_reserve(1)
        .map_err(|_| BuildError::AllocationFailed)?;
    pending.push_back(entry);
    let mut reached = reserved(program.bodies.len())?;
    while let Some(body_index) = pending.pop_front() {
        reached.push(body_index);
        for instruction in &program.bodies[body_index].code {
            let Op::Call(_, CompilerCallee::Fn(function), _, _, _) = instruction else {
                continue;
            };
            let called = program
                .fns
                .get(function.0 as usize)
                .ok_or(BuildError::InvalidCompilerProgram(
                    "called function is out of bounds",
                ))?
                .0 as usize;
            if program.bodies.get(called).is_none() {
                return Err(BuildError::InvalidCompilerProgram(
                    "called body is out of bounds",
                ));
            }
            if !discovered[called] {
                discovered[called] = true;
                pending
                    .try_reserve(1)
                    .map_err(|_| BuildError::AllocationFailed)?;
                pending.push_back(called);
            }
        }
    }
    Ok(reached)
}

/// The refusal by name of a function computing outside portable v1's domains, before lowering narrows it.
fn refuse_domains(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    program: &Program,
    reachable: &[usize],
) -> Result<(), BuildError> {
    for (function, body) in program.fns.iter().enumerate() {
        if !reachable.contains(&(body.0 as usize)) {
            continue;
        }
        let info = checked_function(checked, program, function)?;
        let Some(unit) = (info.module.0 as usize)
            .checked_sub(wizir::language::std_modules())
            .and_then(|index| units.get(index))
        else {
            continue;
        };
        let tables = checked.tables(info.module);
        let roots = info.params.iter().filter_map(|param| param.default);
        let mut found = None;
        for expr in unit.ast.expressions_under(roots.chain([info.body])) {
            let Some(ty) = tables.expr_tys.get(&expr) else {
                continue;
            };
            let span = unit.ast.expr(expr).span;
            let Some(domain) = uncarried_domain(ty)? else {
                continue;
            };
            let position = (span.start, span.end, expr.0);
            if found.is_none_or(|(earliest, _)| position < earliest) {
                found = Some((position, domain));
            }
        }
        if let Some((_, domain)) = found {
            let name = &program.bodies[body.0 as usize].name;
            return Err(BuildError::UnsupportedDomain {
                body: owned(name)?,
                domain,
            });
        }
    }
    Ok(())
}

fn lower_program(
    program: &Program,
    entry: BodyId,
    reachable: &[usize],
) -> Result<Image, BuildError> {
    let functions = functions_by_body(program)?;
    let body_map = dense_body_map(program.bodies.len(), reachable)?;
    let (strings, string_map) = canonical_strings(program, reachable)?;

    let lowering = Lowering {
        program,
        body_map: &body_map,
        string_map: &string_map,
    };
    let mut bodies = reserved(reachable.len())?;
    for old in reachable {
        let source = reachable_body(program, *old)?;
        if !source.cells.is_empty() || source.has_linear() {
            return Err(BuildError::UnsupportedBodyState {
                body: owned(&source.name)?,
            });
        }
        if functions[*old].is_none() || source.generics != 0 {
            return unsupported_signature(source);
        }
        let signature = portable_signature(program, source)?;
        let code = lowering.body(source)?;
        bodies.push(
            Body::new(
                signature.parameters,
                signature.result,
                source.registers,
                code,
            )
            .map_err(BuildError::InvalidPortableImage)?,
        );
    }
    let entry = mapped_body(&body_map, entry)?;
    Image::new(entry, strings, bodies).map_err(BuildError::InvalidPortableImage)
}

fn owned(source: &str) -> Result<String, BuildError> {
    let mut value = String::new();
    value
        .try_reserve_exact(source.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    value.push_str(source);
    Ok(value)
}

fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>, BuildError> {
    let mut items = reserved(length)?;
    items.resize(length, value);
    Ok(items)
}

fn uncarried_domain(ty: &Ty) -> Result<Option<&'static str>, BuildError> {
    let mut pending = reserved(1)?;
    pending.push(ty);
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Fixed(kind) => return Ok(Some(kind.name())),
            Ty::Raw(kind) => return Ok(Some(kind.name())),
            Ty::Bytes => return Ok(Some("Bytes")),
            _ => {
                for child in ty.children() {
                    pending
                        .try_reserve(1)
                        .map_err(|_| BuildError::AllocationFailed)?;
                    pending.push(child);
                }
            }
        }
    }
    Ok(None)
}

fn functions_by_body(program: &Program) -> Result<Vec<Option<usize>>, BuildError> {
    let mut functions = filled(program.bodies.len(), None)?;
    for (function, body) in program.fns.iter().copied().enumerate() {
        let slot = functions
            .get_mut(body.0 as usize)
            .ok_or(BuildError::InvalidCompilerProgram(
                "function body is out of bounds",
            ))?;
        if slot.replace(function).is_some() {
            return Err(BuildError::InvalidCompilerProgram(
                "multiple functions share one body",
            ));
        }
    }
    Ok(functions)
}

fn reachable_body(program: &Program, body: usize) -> Result<&CompilerBody, BuildError> {
    program
        .bodies
        .get(body)
        .ok_or(BuildError::InvalidCompilerProgram(
            "reachable body is out of bounds",
        ))
}

fn unsupported_signature<T>(source: &CompilerBody) -> Result<T, BuildError> {
    Err(BuildError::UnsupportedSignature {
        body: owned(&source.name)?,
    })
}

/// The checked function a program's function was lowered from.
fn checked_function<'checked>(
    checked: &'checked Checked,
    program: &Program,
    function: usize,
) -> Result<&'checked FnInfo, BuildError> {
    let lowered = program
        .world
        .fns
        .get(function)
        .ok_or(BuildError::InvalidCompilerProgram(
            "function signature is out of bounds",
        ))?;
    let world = checked.world();
    Ok(world.fn_info(world.fn_id(lowered.module, lowered.site)))
}

fn portable_signature(
    program: &Program,
    source: &CompilerBody,
) -> Result<PortableSignature, BuildError> {
    let mut parameters = reserved(source.params.len())?;
    for ty in &source.entry {
        let Some(parameter) = ty.id().and_then(|id| portable_value_type(program, id)) else {
            return unsupported_signature(source);
        };
        parameters.push(parameter);
    }
    let Some(result) = portable_value_type(program, source.result) else {
        return unsupported_signature(source);
    };
    for ty in source
        .typing
        .results
        .iter()
        .flatten()
        .filter_map(|ty| ty.id())
    {
        let domain = match program.types.get(ty) {
            Some(Shape::Fixed(kind)) => kind.name(),
            Some(Shape::Raw(kind)) => kind.name(),
            Some(Shape::Bytes) => "Bytes",
            _ => continue,
        };
        return Err(BuildError::UnsupportedDomain {
            body: owned(&source.name)?,
            domain,
        });
    }
    Ok(PortableSignature { parameters, result })
}

fn dense_body_map(length: usize, bodies: &[usize]) -> Result<Vec<Option<u32>>, BuildError> {
    let mut map = filled(length, None)?;
    for (dense, old) in bodies.iter().copied().enumerate() {
        let dense = u32::try_from(dense)
            .map_err(|_| BuildError::InvalidCompilerProgram("too many reachable bodies"))?;
        let slot = map.get_mut(old).ok_or(BuildError::InvalidCompilerProgram(
            "reachable body is out of bounds",
        ))?;
        *slot = Some(dense);
    }
    Ok(map)
}

fn canonical_strings(
    program: &Program,
    bodies: &[usize],
) -> Result<(Vec<String>, Vec<Option<u32>>), BuildError> {
    let mut used = filled(program.strings.len(), false)?;
    for body in bodies {
        let body = reachable_body(program, *body)?;
        for instruction in &body.code {
            if let Op::Str(_, string) = instruction {
                let index = *string as usize;
                if program.strings.get(index).is_none() {
                    return Err(BuildError::InvalidCompilerProgram(
                        "string pool index is out of bounds",
                    ));
                }
                used[index] = true;
            }
        }
    }

    let used_count = used.iter().filter(|used| **used).count();
    let mut indices = reserved(used_count)?;
    indices.extend(
        used.iter()
            .enumerate()
            .filter_map(|(index, used)| used.then_some(index)),
    );
    indices.sort_unstable_by(|lhs, rhs| program.strings[*lhs].cmp(&program.strings[*rhs]));

    let mut strings = reserved(indices.len())?;
    let mut map = filled(program.strings.len(), None)?;
    for old in indices {
        let source = &program.strings[old];
        let dense = if strings.last() == Some(source) {
            strings.len() - 1
        } else {
            strings.push(owned(source)?);
            strings.len() - 1
        };
        map[old] = Some(
            u32::try_from(dense)
                .map_err(|_| BuildError::InvalidCompilerProgram("too many reachable strings"))?,
        );
    }
    Ok((strings, map))
}

fn portable_value_type(program: &Program, ty: TypeId) -> Option<ValueType> {
    match program.types.get(ty)? {
        Shape::Int => Some(ValueType::Int),
        Shape::Bool => Some(ValueType::Bool),
        Shape::Str => Some(ValueType::String),
        Shape::Unit => Some(ValueType::Unit),
        _ => None,
    }
}
