use std::collections::VecDeque;

use crate::vm::code::{Mode as OperandMode, Operand, Place};

use crate::check::types::Ty;
use crate::check::world::Builtin as CompilerBuiltin;
use crate::check::{Checked, MainAbi};
use crate::interp::{ExecutionError, ModuleUnit};
use crate::vm::code::{BodyId, Callee as CompilerCallee, Op, Root, ScalarType};
use wizrt::{Body, Builtin, Callee, EncodeError, Image, Instruction, ValidationError, ValueType};

pub fn build(checked: &Checked, units: &[ModuleUnit<'_>]) -> Result<Vec<u8>, BuildError> {
    let entry_fn = checked.main_entry().ok_or(BuildError::MissingMain)?;
    if entry_fn.abi == MainAbi::RootCaps {
        return Err(BuildError::UnsupportedEntryCapability);
    }
    let main = entry_fn.function;
    let program = crate::vm::compile(checked, units).map_err(BuildError::Preparation)?;
    let entry = program
        .fn_body(main)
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
    if entry_body.result_scalar != Some(ScalarType::Unit) {
        return Err(BuildError::UnsupportedEntryResult);
    }

    let reachable = reachable_bodies(&program, entry)?;
    refuse_domains(checked, units, &program, &reachable)?;
    let signatures = portable_signatures(checked, &program, &reachable)?;
    build_program(&program, entry, reachable, signatures)
}

fn build_program(
    program: &crate::vm::Program,
    entry: BodyId,
    reachable: Vec<usize>,
    mut signatures: Vec<Option<PortableSignature>>,
) -> Result<Vec<u8>, BuildError> {
    let body_map = dense_body_map(program.bodies.len(), &reachable)?;
    let (strings, string_map) = canonical_strings(program, &reachable)?;

    let mut bodies = Vec::new();
    bodies
        .try_reserve_exact(reachable.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    for old in &reachable {
        let source = program
            .bodies
            .get(*old)
            .ok_or(BuildError::InvalidCompilerProgram(
                "reachable body is out of bounds",
            ))?;
        if !source.cells.is_empty() || source.has_linear() {
            return Err(BuildError::UnsupportedBodyState {
                body: owned(&source.name)?,
            });
        }
        let mut code = Vec::new();
        code.try_reserve_exact(source.code.len())
            .map_err(|_| BuildError::AllocationFailed)?;
        for (pc, instruction) in source.code.iter().copied().enumerate() {
            code.push(lower_instruction(
                program,
                &body_map,
                &string_map,
                &source.name,
                pc,
                instruction,
            )?);
        }
        let signature = signatures.get_mut(*old).and_then(Option::take).ok_or(
            BuildError::InvalidCompilerProgram("reachable body has no portable signature"),
        )?;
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
    let image = Image::new(entry, strings, bodies).map_err(BuildError::InvalidPortableImage)?;
    wizrt::encode(&image).map_err(BuildError::Encoding)
}

struct PortableSignature {
    parameters: Vec<ValueType>,
    result: ValueType,
}

fn portable_signatures(
    checked: &Checked,
    program: &crate::vm::Program,
    reachable: &[usize],
) -> Result<Vec<Option<PortableSignature>>, BuildError> {
    let mut functions = Vec::new();
    functions
        .try_reserve_exact(program.bodies.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    functions.resize(program.bodies.len(), None);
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

    let mut signatures = Vec::new();
    signatures
        .try_reserve_exact(program.bodies.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    signatures.resize_with(program.bodies.len(), || None);
    for body in reachable {
        let source = program
            .bodies
            .get(*body)
            .ok_or(BuildError::InvalidCompilerProgram(
                "reachable body is out of bounds",
            ))?;
        let Some(function) = functions[*body] else {
            return Err(BuildError::UnsupportedSignature {
                body: owned(&source.name)?,
            });
        };
        let info = checked
            .world()
            .fns
            .get(function)
            .ok_or(BuildError::InvalidCompilerProgram(
                "function signature is out of bounds",
            ))?;
        let mut parameters = Vec::new();
        parameters
            .try_reserve_exact(info.params.len())
            .map_err(|_| BuildError::AllocationFailed)?;
        for parameter in &info.params {
            let Some(parameter) = portable_value_type(&parameter.ty) else {
                return Err(BuildError::UnsupportedSignature {
                    body: owned(&source.name)?,
                });
            };
            parameters.push(parameter);
        }
        let Some(result) = portable_value_type(&info.ret) else {
            return Err(BuildError::UnsupportedSignature {
                body: owned(&source.name)?,
            });
        };
        signatures[*body] = Some(PortableSignature { parameters, result });
    }
    Ok(signatures)
}

/// Portable v1 carries `Int`, `Bool`, `String` and unit only. A function that
/// computes in a fixed-width integer, raw float or `Bytes` domain is refused
/// by name, before any instruction could be narrowed into one v1 does carry.
fn refuse_domains(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    program: &crate::vm::Program,
    reachable: &[usize],
) -> Result<(), BuildError> {
    for (function, body) in program.fns.iter().enumerate() {
        if !reachable.contains(&(body.0 as usize)) {
            continue;
        }
        let Some(info) = checked.world().fns.get(function) else {
            return Err(BuildError::InvalidCompilerProgram(
                "function signature is out of bounds",
            ));
        };
        let Some(unit) = (info.module.0 as usize)
            .checked_sub(crate::check::world::STD_MODULES)
            .and_then(|index| units.get(index))
        else {
            continue;
        };
        let inside =
            |span: crate::span::Span| span.start >= info.span.start && span.end <= info.span.end;
        let found = checked
            .tables(info.module)
            .expr_tys
            .iter()
            .filter(|(expr, _)| inside(unit.ast.expr(**expr).span))
            .filter_map(|(expr, ty)| Some((unit.ast.expr(*expr).span.start, uncarried_domain(ty)?)))
            .min_by_key(|(start, _)| *start);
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

fn uncarried_domain(ty: &Ty) -> Option<&'static str> {
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            Ty::Fixed(kind) => return Some(kind.name()),
            Ty::Raw(kind) => return Some(kind.name()),
            Ty::Bytes => return Some("Bytes"),
            _ => pending.extend(ty.children()),
        }
    }
    None
}

fn portable_value_type(ty: &Ty) -> Option<ValueType> {
    match ty {
        Ty::Int => Some(ValueType::Int),
        Ty::Bool => Some(ValueType::Bool),
        Ty::Str => Some(ValueType::String),
        ty if ty.is_unit() => Some(ValueType::Unit),
        _ => None,
    }
}

fn reachable_bodies(program: &crate::vm::Program, entry: BodyId) -> Result<Vec<usize>, BuildError> {
    let entry = entry.0 as usize;
    if program.bodies.get(entry).is_none() {
        return Err(BuildError::InvalidCompilerProgram(
            "main body is out of bounds",
        ));
    }
    let mut discovered = Vec::new();
    discovered
        .try_reserve_exact(program.bodies.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    discovered.resize(program.bodies.len(), false);
    discovered[entry] = true;

    let mut pending = VecDeque::new();
    pending
        .try_reserve(1)
        .map_err(|_| BuildError::AllocationFailed)?;
    pending.push_back(entry);
    let mut reached = Vec::new();
    reached
        .try_reserve_exact(program.bodies.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    while let Some(body_index) = pending.pop_front() {
        reached.push(body_index);
        let body = program
            .bodies
            .get(body_index)
            .ok_or(BuildError::InvalidCompilerProgram(
                "called body is out of bounds",
            ))?;
        for instruction in &body.code {
            let called = match instruction {
                Op::Call(_, CompilerCallee::Fn(function), _, _, _) => {
                    let body = program.fns.get(function.0 as usize).ok_or(
                        BuildError::InvalidCompilerProgram("called function is out of bounds"),
                    )?;
                    Some(body.0 as usize)
                }
                _ => None,
            };
            if let Some(called) = called {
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
    }
    Ok(reached)
}

fn dense_body_map(length: usize, bodies: &[usize]) -> Result<Vec<Option<u32>>, BuildError> {
    let mut map = Vec::new();
    map.try_reserve_exact(length)
        .map_err(|_| BuildError::AllocationFailed)?;
    map.resize(length, None);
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
    program: &crate::vm::Program,
    bodies: &[usize],
) -> Result<(Vec<String>, Vec<Option<u32>>), BuildError> {
    let mut used = Vec::new();
    used.try_reserve_exact(program.strings.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    used.resize(program.strings.len(), false);
    for body in bodies {
        let body = program
            .bodies
            .get(*body)
            .ok_or(BuildError::InvalidCompilerProgram(
                "reachable body is out of bounds",
            ))?;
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
    let mut indices = Vec::new();
    indices
        .try_reserve_exact(used_count)
        .map_err(|_| BuildError::AllocationFailed)?;
    indices.extend(
        used.iter()
            .enumerate()
            .filter_map(|(index, used)| used.then_some(index)),
    );
    indices.sort_unstable_by(|lhs, rhs| program.strings[*lhs].cmp(&program.strings[*rhs]));

    let mut strings = Vec::new();
    strings
        .try_reserve_exact(indices.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    let mut map = Vec::new();
    map.try_reserve_exact(program.strings.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    map.resize(program.strings.len(), None);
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

fn lower_instruction(
    program: &crate::vm::Program,
    body_map: &[Option<u32>],
    string_map: &[Option<u32>],
    body: &str,
    pc: usize,
    instruction: Op,
) -> Result<Instruction, BuildError> {
    use Instruction as I;
    Ok(match instruction {
        Op::Int(dst, value) => I::Int { dst, value },
        Op::Bool(dst, value) => I::Bool { dst, value },
        Op::Str(dst, string) => I::String {
            dst,
            string: string_map.get(string as usize).copied().flatten().ok_or(
                BuildError::InvalidCompilerProgram("used string has no portable index"),
            )?,
        },
        Op::Unit(dst) => I::Unit { dst },
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => I::Copy { dst, src },
        Op::Assign(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => I::Move { dst, src },
        Op::Release(register) => I::Release { register },
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow,
            },
        ) => I::Copy { dst, src },
        Op::Load(
            dst,
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => I::Move { dst, src },
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Copy,
            },
        ) => I::Copy { dst, src },
        Op::Store(
            Place {
                root: Root::Local(dst),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(src),
                        path: 0,
                    },
                mode: OperandMode::Move,
            },
        ) => I::Move { dst, src },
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
        Op::Jump(target) => I::Jump { target },
        Op::JumpIfFalse(condition, target) => I::JumpIfFalse { condition, target },
        Op::JumpIfTrue(condition, target) => I::JumpIfTrue { condition, target },
        Op::Call(dst, callee, arguments, count, writebacks) => {
            if !program
                .writebacks
                .get(writebacks as usize)
                .is_some_and(Vec::is_empty)
            {
                return unsupported(body, pc, "call with inout writeback");
            }
            let callee = lower_callee(program, body_map, body, pc, callee)?;
            I::Call {
                dst,
                callee,
                arguments,
                count,
            }
        }
        Op::Return(src) => I::Return { src },
        Op::Cleanup(_, cleanup)
            if program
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
            return unsupported(body, pc, instruction_name(unsupported_instruction));
        }
    })
}

fn lower_callee(
    program: &crate::vm::Program,
    body_map: &[Option<u32>],
    body: &str,
    pc: usize,
    callee: CompilerCallee,
) -> Result<Callee, BuildError> {
    match callee {
        CompilerCallee::Fn(function) => {
            let called = program.fns.get(function.0 as usize).copied().ok_or(
                BuildError::InvalidCompilerProgram("called function is out of bounds"),
            )?;
            Ok(Callee::Body(mapped_body(body_map, called)?))
        }
        CompilerCallee::Dictionary(_) => {
            unsupported(body, pc, "dictionary call outside portable v1")
        }
        CompilerCallee::Builtin(builtin) => match program
            .builtins
            .get(builtin.0 as usize)
            .map(|builtin| &builtin.kind)
        {
            Some(CompilerBuiltin::Print) => Ok(Callee::Builtin(Builtin::Print)),
            Some(CompilerBuiltin::IoEprint) => Ok(Callee::Builtin(Builtin::Eprint)),
            Some(CompilerBuiltin::Panic) => Ok(Callee::Builtin(Builtin::Panic)),
            Some(_) => unsupported(body, pc, "builtin outside the portable runtime"),
            None => Err(BuildError::InvalidCompilerProgram(
                "called builtin is out of bounds",
            )),
        },
        _ => unsupported(body, pc, "indirect or aggregate call"),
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

fn unsupported<T>(body: &str, pc: usize, instruction: &'static str) -> Result<T, BuildError> {
    Err(BuildError::UnsupportedInstruction {
        body: owned(body)?,
        pc,
        instruction,
    })
}

fn owned(source: &str) -> Result<String, BuildError> {
    let mut value = String::new();
    value
        .try_reserve_exact(source.len())
        .map_err(|_| BuildError::AllocationFailed)?;
    value.push_str(source);
    Ok(value)
}

fn instruction_name(instruction: Op) -> &'static str {
    match instruction {
        Op::Decompose(..) => "Decompose",
        Op::Float(..) => "floating-point literal",
        Op::Number(..) => "fixed-width integer or raw float literal",
        Op::FnRef(..) | Op::BuiltinRef(..) | Op::StructCtorRef(..) | Op::VariantRef(..) => {
            "function or constructor value"
        }
        Op::ConstRef(..) => "constant reference",
        Op::Load(
            _,
            Operand {
                place:
                    Place {
                        root: Root::Capture(_),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
            },
        )
        | Op::Store(
            Place {
                root: Root::Capture(_),
                path: 0,
            },
            Operand {
                place:
                    Place {
                        root: Root::Local(_),
                        path: 0,
                    },
                mode: OperandMode::Copy | OperandMode::Move,
            },
        ) => "captured binding",
        Op::AddFloat(..)
        | Op::SubFloat(..)
        | Op::MulFloat(..)
        | Op::DivFloat(..)
        | Op::RemFloat(..)
        | Op::NegFloat(..) => "floating-point operation",
        Op::Numeric(..) | Op::NumericUnary(..) => "fixed-width, raw float, or bit operator",
        Op::JumpIfIntGe(..) | Op::IncrementInt(..) => "range-loop operation",
        Op::Cleanup(..) => "resource cleanup",
        Op::List(..) | Op::Tuple(..) | Op::Set(..) | Op::Deque(..) | Op::MapLit(..) => {
            "aggregate construction"
        }
        Op::Closure(..) => "closure construction",
        Op::ReadPath(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
        | Op::WritePath(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
        | Op::TupleWrite(..)
        | Op::CheckPlace(..) => "aggregate projection",
        Op::Concat(..) | Op::Format(..) => "string formatting",
        Op::IsVariant(..)
        | Op::Some(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
        | Op::None(..) => "enum operation",
        Op::IterLen(..)
        | Op::IterAdvance(..)
        | Op::IterElem(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
            _,
        ) => "aggregate iteration",
        Op::Spawn(..) | Op::ScopeEnter | Op::ScopeExit => "structured concurrency",
        Op::Call(..) | Op::CallDefault(..) => "unsupported call",
        Op::Int(..)
        | Op::Bool(..)
        | Op::Str(..)
        | Op::Unit(..)
        | Op::Assign(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
        | Op::Release(..)
        | Op::Load(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Borrow | OperandMode::Move,
                ..
            },
        )
        | Op::Store(
            _,
            Operand {
                mode: OperandMode::Copy | OperandMode::Move,
                ..
            },
        )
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
        | Op::JumpIfFalse(..)
        | Op::JumpIfTrue(..)
        | Op::Return(..)
        | Op::Panic(..)
        | Op::Unreachable => "portable instruction",
        Op::Assign(..)
        | Op::Store(..)
        | Op::ReadPath(..)
        | Op::WritePath(..)
        | Op::Some(..)
        | Op::IterElem(..) => "invalid operand domain",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

impl std::fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preparation(error) => write!(formatter, "cannot prepare program: {error}"),
            Self::AllocationFailed => {
                formatter.write_str("cannot allocate portable bytecode storage")
            }
            Self::MissingMain => formatter.write_str("program has no `fn main()`"),
            Self::UnsupportedEntryCapability => formatter.write_str(
                "portable bytecode v1 cannot encode the host-provided `Caps` this entry takes: \
                 `wzi run` executes this program, a zero-parameter `fn main()` remains portable, \
                 and the portable capability ABI is later versioned v0.3 work",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::types::{FnId, ModuleId};
    use crate::span::Span;
    use crate::vm::code::Body as CompilerBody;

    fn body(name: &str, registers: u32, code: Vec<Op>) -> CompilerBody {
        CompilerBody {
            failure_metadata: None,
            name: name.into(),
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
            scalar_types: vec![None; registers as usize],
            scalar_results: vec![None; code.len()],
            result_ownership: code
                .iter()
                .map(|op| {
                    if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                        crate::vm::code::OwnershipClass::Counted
                    } else {
                        crate::vm::code::OwnershipClass::None
                    }
                })
                .collect(),
            result_scalar: Some(ScalarType::Unit),

            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }
    }

    fn allocation_layout(permuted: bool) -> (crate::vm::Program, BodyId) {
        let helper_a = body(
            "helper_a",
            1,
            vec![Op::Int(0, 7), Op::Release(0), Op::Unit(0), Op::Return(0)],
        );
        let helper_b = body(
            "helper_b",
            1,
            vec![
                Op::Bool(0, true),
                Op::Release(0),
                Op::Unit(0),
                Op::Return(0),
            ],
        );
        if permuted {
            let entry = body(
                "main",
                5,
                vec![
                    Op::Str(0, 1),
                    Op::Call(1, CompilerCallee::Fn(FnId(1)), 0, 0, 0),
                    Op::Str(2, 0),
                    Op::Call(3, CompilerCallee::Fn(FnId(2)), 0, 0, 0),
                    Op::Unit(4),
                    Op::Return(4),
                ],
            );
            (
                crate::vm::Program {
                    bodies: vec![helper_b, entry, helper_a],
                    fns: vec![BodyId(1), BodyId(2), BodyId(0)],
                    strings: vec!["a".into(), "z".into(), "a".into()],
                    ..crate::vm::Program::default()
                },
                BodyId(1),
            )
        } else {
            let entry = body(
                "main",
                5,
                vec![
                    Op::Str(0, 0),
                    Op::Call(1, CompilerCallee::Fn(FnId(1)), 0, 0, 0),
                    Op::Str(2, 2),
                    Op::Call(3, CompilerCallee::Fn(FnId(2)), 0, 0, 0),
                    Op::Unit(4),
                    Op::Return(4),
                ],
            );
            (
                crate::vm::Program {
                    bodies: vec![entry, helper_a, helper_b],
                    fns: vec![BodyId(0), BodyId(1), BodyId(2)],
                    strings: vec!["z".into(), "a".into(), "a".into()],
                    ..crate::vm::Program::default()
                },
                BodyId(0),
            )
        }
    }

    #[test]
    fn artifact_bytes_ignore_body_string_and_duplicate_pool_allocation() {
        let (first, first_entry) = allocation_layout(false);
        let (second, second_entry) = allocation_layout(true);
        let signatures = |length: usize| {
            (0..length)
                .map(|_| {
                    Some(PortableSignature {
                        parameters: Vec::new(),
                        result: ValueType::Unit,
                    })
                })
                .collect()
        };
        let first_reachable = reachable_bodies(&first, first_entry).unwrap();
        let second_reachable = reachable_bodies(&second, second_entry).unwrap();
        let first = build_program(
            &first,
            first_entry,
            first_reachable,
            signatures(first.bodies.len()),
        )
        .unwrap();
        let second = build_program(
            &second,
            second_entry,
            second_reachable,
            signatures(second.bodies.len()),
        )
        .unwrap();
        assert_eq!(first, second);

        let image = wizrt::decode(&first).unwrap();
        assert_eq!(image.entry(), 0);
        assert_eq!(image.strings(), ["a", "z"]);
    }
}
