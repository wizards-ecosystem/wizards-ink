//! `[E-*]` of `docs/formal/core.md`: a checked program as the Core terms the oracle runs.
//! It reads what the program says, never the checker's ownership products (`drops`,
//! `unwind_drops`, `pre_call_drops`, `writeback_drops`, `linear_temps`, `linear_exprs`,
//! `linear_pats`): the machine derives every cleanup from its own store and the rules.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use wizc::ast::{self, ExprId, ExprKind, PatId, PatKind, StmtKind, StrPart};
use wizc::check::traits::Trait;
use wizc::check::types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use wizc::check::world::{Builtin, CapOp, Close, DELEGATED, STD_MODULES, World};
use wizc::check::{
    ArgSource, CallRes, CallTarget, CaptureSource, Checked, IndexKind, ModuleTables, NameRes,
    PatRes,
};
use wizc::numeric::{self, IntKind, Target};
use wizc::project::ModuleData;
use wizc::span::Span;
use wizcore::Rule;
use wizcore::term::{
    Align, Arg, ArgKind, Arm, BinOp, Callee, Capture, Code, Constant, Ctor, Data, Family, Format,
    Held, IntOp, Loop, Mint, Mode, Param, Pat, Place, Prim, Program, Proj, Radix, Root, Site, Stmt,
    T, Term, UnOp,
};
use wizcore::value::{Value, Width};

/// A construct or primitive the oracle does not cover yet, by name.
#[derive(Debug)]
pub(super) struct Outside(pub(super) String);

pub(super) struct Elaborated {
    pub(super) program: Program,
    pub(super) fired: BTreeSet<Rule>,
}

type Done<V> = Result<V, Outside>;

fn outside<V>(what: impl Into<String>) -> Done<V> {
    Err(Outside(what.into()))
}

fn term(term: Term) -> T {
    Rc::new(term)
}

fn unit() -> T {
    term(Term::Value(Value::unit()))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DataKey {
    Struct(StructId),
    Enum(EnumId),
}

enum Job {
    Function(FnId, u32),
    Closure {
        module: ModuleId,
        expr: ExprId,
        generics: Rc<[bool]>,
        code: u32,
        captures: Vec<Option<Ty>>,
        thunk: bool,
    },
}

/// One body being elaborated: its module's tables, the resource bits of its type parameters,
/// the next slot free for elaboration's own owners, and the result `try` returns into. A closure
/// body knows its captures' types; a task's thunk moves its linear captures into slots of its own.
struct Body<'checked> {
    module: ModuleId,
    key: ExprId,
    ast: &'checked ast::Module,
    tables: &'checked ModuleTables,
    generics: Rc<[bool]>,
    next_slot: u32,
    result: Ty,
    constants: Vec<u32>,
    default: bool,
    captures: Vec<Option<Ty>>,
    moved: HashMap<u32, u32>,
    /// The receiver of an optional access or call, bound to the payload of its `Some`.
    bound: HashMap<ExprId, (u32, Ty)>,
}

impl Body<'_> {
    fn capture(&self, index: u32) -> Root {
        match self.moved.get(&index) {
            Some(slot) => Root::Local(*slot),
            None => Root::Capture(index),
        }
    }
}

impl Body<'_> {
    fn fresh(&mut self) -> u32 {
        self.next_slot += 1;
        self.next_slot - 1
    }
}

struct Elaborator<'checked> {
    checked: &'checked Checked,
    world: &'checked World,
    modules: &'checked [ModuleData],
    shown: Vec<String>,
    data: Vec<Data>,
    data_of: HashMap<DataKey, u32>,
    code: Vec<Option<Code>>,
    code_of: HashMap<FnId, u32>,
    jobs: VecDeque<Job>,
    consts: Vec<Option<Constant>>,
    const_of: HashMap<ConstId, u32>,
    sites: Vec<Rc<str>>,
    site_of: HashMap<(ModuleId, u32), u32>,
    fired: BTreeSet<Rule>,
}

pub(super) fn elaborate(checked: &Checked, modules: &[ModuleData]) -> Done<Elaborated> {
    let Some(main) = checked.main_entry() else {
        return outside("no main");
    };
    let world = checked.world();
    let mut elaborator = Elaborator {
        checked,
        world,
        modules,
        shown: shown_paths(checked, modules),
        data: Vec::new(),
        data_of: HashMap::new(),
        code: Vec::new(),
        code_of: HashMap::new(),
        jobs: VecDeque::new(),
        consts: Vec::new(),
        const_of: HashMap::new(),
        sites: Vec::new(),
        site_of: HashMap::new(),
        fired: BTreeSet::new(),
    };
    elaborator.fire(Rule::EProgram);
    let result = elaborator.data_enum(world.result);
    let option = elaborator.data_enum(world.option);
    let range = elaborator.data_struct(world.range)?;
    let stride = match world.stride() {
        Some(stride) => Some(elaborator.data_struct(stride)?),
        None => None,
    };
    let desc = elaborator.data_enum(world.desc);
    let parse_error = elaborator.data_enum(world.parse_error);
    let fs_error = elaborator.data_enum(world.fs_error);
    let utf8_error = elaborator.data_struct(world.utf8_error)?;
    let entry = elaborator.code_for(main.function);
    while let Some(job) = elaborator.jobs.pop_front() {
        let (code, body) = match job {
            Job::Function(id, code) => (code, elaborator.function(id)?),
            Job::Closure {
                module,
                expr,
                generics,
                code,
                captures,
                thunk,
            } => (
                code,
                elaborator.closure(module, expr, generics, captures, thunk)?,
            ),
        };
        elaborator.code[code as usize] = Some(body);
    }
    elaborator.fire(Rule::GProgram);
    let Elaborator {
        data,
        code,
        consts,
        sites,
        fired,
        ..
    } = elaborator;
    Ok(Elaborated {
        program: Program {
            data,
            code: code
                .into_iter()
                .map(|code| code.expect("every queued body is elaborated"))
                .collect(),
            consts: consts
                .into_iter()
                .map(|constant| constant.expect("every constant is elaborated where it is named"))
                .collect(),
            sites,
            entry,
            result,
            option,
            range,
            stride,
            desc,
            parse_error,
            fs_error,
            utf8_error,
            root: ground_effects(checked, main.function),
        },
        fired,
    })
}

/// `[E-ROOT]`'s root of an open launch: the entry's ground effects from its static summary, as a sorted set.
fn ground_effects(checked: &Checked, entry: FnId) -> Rc<[String]> {
    let world = checked.world();
    let effects: BTreeSet<String> = checked.effects().fns[entry.0 as usize]
        .ground
        .iter()
        .map(|id| world.effects.path(id).to_string())
        .collect();
    effects.into_iter().collect()
}

/// Each module shown by a path that does not depend on the checkout, as the engines show it.
fn shown_paths(checked: &Checked, modules: &[ModuleData]) -> Vec<String> {
    let entry = checked.entry().0 as usize - STD_MODULES;
    let root = modules
        .get(entry)
        .map(|module| Path::new(&module.path))
        .filter(|path| path.is_absolute())
        .and_then(Path::parent)
        .map(|directory| {
            let package = ["src", "tests"]
                .iter()
                .any(|name| directory.file_name().is_some_and(|file| file == *name));
            match directory.parent() {
                Some(root) if package => root,
                _ => directory,
            }
        });
    modules
        .iter()
        .map(|module| {
            let path = Path::new(&module.path);
            if !path.is_absolute() {
                return module.path.clone();
            }
            match root.and_then(|root| path.strip_prefix(root).ok()) {
                Some(inside) => inside
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
                None => module.name.clone(),
            }
        })
        .collect()
}

fn position(path: &str, source: &str, start: usize) -> String {
    let head = &source[..start];
    let lines =
        head.matches('\n').count() + head.matches('\r').count() - head.matches("\r\n").count();
    let line_start = head.rfind(['\n', '\r']).map_or(0, |end| end + 1);
    let column = head[line_start..].chars().count() + 1;
    format!("{path}:{}:{column}", lines + 1)
}

fn width(kind: IntKind) -> Done<Option<Width>> {
    Ok(Some(match kind {
        IntKind::I64 => return Ok(None),
        IntKind::I8 => Width::I8,
        IntKind::I16 => Width::I16,
        IntKind::I32 => Width::I32,
        IntKind::I128 => Width::I128,
        IntKind::U8 => Width::U8,
        IntKind::U16 => Width::U16,
        IntKind::U32 => Width::U32,
        IntKind::U64 => Width::U64,
        IntKind::U128 => return outside("Uint128"),
    }))
}

fn exact(value: numeric::Exact) -> Done<i128> {
    let magnitude = i128::try_from(value.magnitude()).or_else(|_| outside("Uint128 literal"))?;
    Ok(if value.is_negative() {
        -magnitude
    } else {
        magnitude
    })
}

fn integer(ty: Option<&Ty>, value: numeric::Exact) -> Done<Value> {
    let value = exact(value)?;
    Ok(match ty {
        Some(Ty::Fixed(kind)) => Value::of_integer(width(*kind)?, value),
        Some(Ty::Raw(_)) => return outside("a raw float"),
        _ => Value::Int(i64::try_from(value).or_else(|_| outside("an Int literal past Int"))?),
    })
}

fn binop(op: ast::BinOp) -> Option<BinOp> {
    Some(match op {
        ast::BinOp::Add => BinOp::Add,
        ast::BinOp::Sub => BinOp::Sub,
        ast::BinOp::Mul => BinOp::Mul,
        ast::BinOp::Div => BinOp::Div,
        ast::BinOp::Rem => BinOp::Rem,
        ast::BinOp::BitAnd => BinOp::BitAnd,
        ast::BinOp::BitOr => BinOp::BitOr,
        ast::BinOp::BitXor => BinOp::BitXor,
        ast::BinOp::Shl => BinOp::Shl,
        ast::BinOp::Shr => BinOp::Shr,
        ast::BinOp::Eq => BinOp::Eq,
        ast::BinOp::Ne => BinOp::Ne,
        ast::BinOp::Lt => BinOp::Lt,
        ast::BinOp::Le => BinOp::Le,
        ast::BinOp::Gt => BinOp::Gt,
        ast::BinOp::Ge => BinOp::Ge,
        ast::BinOp::And | ast::BinOp::Or | ast::BinOp::OrElse => return None,
    })
}

fn family(family: numeric::Family) -> Family {
    match family {
        numeric::Family::Checked => Family::Checked,
        numeric::Family::Wrapping => Family::Wrapping,
        numeric::Family::Saturating => Family::Saturating,
    }
}

fn int_op(op: numeric::IntOp) -> IntOp {
    match op {
        numeric::IntOp::Add => IntOp::Add,
        numeric::IntOp::Sub => IntOp::Sub,
        numeric::IntOp::Mul => IntOp::Mul,
        numeric::IntOp::Div => IntOp::Div,
        numeric::IntOp::Rem => IntOp::Rem,
        numeric::IntOp::Neg => IntOp::Neg,
        numeric::IntOp::Abs => IntOp::Abs,
        numeric::IntOp::Shl => IntOp::Shl,
        numeric::IntOp::Shr => IntOp::Shr,
        numeric::IntOp::Pow => IntOp::Pow,
    }
}

/// The primitive a builtin is, when this oracle defines it.
fn primitive(kind: Builtin) -> Done<Prim> {
    Ok(match kind {
        Builtin::Print => Prim::Print,
        Builtin::IoEprint => Prim::Eprint,
        Builtin::IoWrite => Prim::Write,
        Builtin::Panic => Prim::Panic,
        Builtin::Exit => Prim::Exit,
        Builtin::EnvArgs => Prim::Args,
        Builtin::FsReadText => Prim::FsRead,
        Builtin::FsWriteText => Prim::FsWrite,
        Builtin::FsExists => Prim::FsExists,
        Builtin::FsListDir => Prim::FsList,
        Builtin::Integer(kind, op) => Prim::Integer(family(kind), int_op(op)),
        Builtin::Convert {
            to: Target::Int(kind),
            checked,
        } => Prim::Convert(width(kind)?, checked),
        Builtin::Convert {
            to: Target::Float,
            checked: false,
        } => Prim::ToFloat,
        Builtin::Sqrt => Prim::Sqrt,
        Builtin::AbsInt | Builtin::AbsFloat => Prim::Abs,
        Builtin::MinInt | Builtin::MinFloat => Prim::Min,
        Builtin::MaxInt | Builtin::MaxFloat => Prim::Max,
        Builtin::MapNew => Prim::MapNew,
        Builtin::MapLen => Prim::MapLen,
        Builtin::MapContainsKey => Prim::MapContainsKey,
        Builtin::MapRemove => Prim::MapRemove,
        Builtin::MapKeys => Prim::MapKeys,
        Builtin::MapValues => Prim::MapValues,
        Builtin::MapFirst => Prim::MapFirst,
        Builtin::SetNew => Prim::SetNew,
        Builtin::SetAdd => Prim::SetAdd,
        Builtin::SetRemove => Prim::SetRemove,
        Builtin::SetLen => Prim::SetLen,
        Builtin::SetContains => Prim::SetContains,
        Builtin::SetUnion => Prim::SetUnion,
        Builtin::SetIntersect => Prim::SetIntersect,
        Builtin::SetDifference => Prim::SetDifference,
        Builtin::DequeNew => Prim::DequeNew,
        Builtin::DequePushFront => Prim::DequePushFront,
        Builtin::DequePushBack => Prim::DequePushBack,
        Builtin::DequePopFront => Prim::DequePopFront,
        Builtin::DequePopBack => Prim::DequePopBack,
        Builtin::DequeFront => Prim::DequeFront,
        Builtin::DequeBack => Prim::DequeBack,
        Builtin::DequeLen => Prim::DequeLen,
        Builtin::HeapNew => Prim::HeapNew,
        Builtin::HeapPush => Prim::HeapPush,
        Builtin::HeapPop => Prim::HeapPop,
        Builtin::HeapPeek => Prim::HeapPeek,
        Builtin::HeapLen => Prim::HeapLen,
        Builtin::StrSlice => Prim::StrSlice,
        Builtin::StrByteSlice => Prim::StrByteSlice,
        Builtin::BytesNew => Prim::BytesNew,
        Builtin::IoReadLine => Prim::ReadLine,
        Builtin::IoReadBytes => Prim::ReadBytes,
        Builtin::IoWriteBytes => Prim::WriteBytes,
        Builtin::IoFlush => Prim::Flush,
        Builtin::TimeMonotonicMs => Prim::Monotonic,
        Builtin::RandomInt => Prim::RandomInt,
        Builtin::Cap(CapOp::IoConsole) => Prim::Mint(Mint::Console),
        Builtin::Cap(CapOp::EnvVars) => Prim::Mint(Mint::Vars),
        Builtin::Cap(CapOp::TimeClock) => Prim::Mint(Mint::Clock),
        Builtin::Cap(CapOp::RandomSource) => Prim::Mint(Mint::Source),
        Builtin::Cap(CapOp::IoPrint) => Prim::Through(Held::Print),
        Builtin::Cap(CapOp::IoEprint) => Prim::Through(Held::Eprint),
        Builtin::Cap(CapOp::IoWrite) => Prim::Through(Held::Write),
        Builtin::Cap(CapOp::IoWriteBytes) => Prim::Through(Held::WriteBytes),
        Builtin::Cap(CapOp::IoFlush) => Prim::Through(Held::Flush),
        Builtin::Cap(CapOp::IoReadLine) => Prim::Through(Held::ReadLine),
        Builtin::Cap(CapOp::IoReadBytes) => Prim::Through(Held::ReadBytes),
        Builtin::Cap(CapOp::TimeMonotonic) => Prim::Through(Held::Monotonic),
        Builtin::Cap(CapOp::RandomInt) => Prim::Through(Held::RandomInt),
        Builtin::Cap(CapOp::EnvOnly) => Prim::EnvOnly,
        Builtin::Cap(CapOp::EnvGet) => Prim::EnvGet,
        Builtin::Cap(CapOp::EnvNames) => Prim::EnvNames,
        Builtin::Cap(CapOp::Receive) => Prim::Receive,
        Builtin::BytesLen => Prim::BytesLen,
        Builtin::BytesGet => Prim::BytesGet,
        Builtin::BytesPush => Prim::BytesPush,
        Builtin::BytesConcat => Prim::BytesConcat,
        Builtin::ListToBytes => Prim::ListToBytes,
        Builtin::StrEncodeUtf8 => Prim::EncodeUtf8,
        Builtin::BytesDecodeUtf8 => Prim::DecodeUtf8,
        Builtin::StrCodePoint => Prim::StrCodePoint,
        Builtin::StrParseInt => Prim::StrParseInt,
        Builtin::CountOnes => Prim::CountOnes,
        Builtin::ListNew => Prim::ListNew,
        Builtin::ListPush => Prim::ListPush,
        Builtin::ListPop => Prim::ListPop,
        Builtin::ListLen => Prim::ListLen,
        Builtin::ListContains => Prim::ListContains,
        Builtin::ListSwap => Prim::ListSwap,
        Builtin::ListSort => Prim::ListSort,
        Builtin::ListSorted => Prim::ListSorted,
        Builtin::ListGet => Prim::ListGet,
        Builtin::ListJoin => Prim::ListJoin,
        Builtin::ListConcat => Prim::ListConcat,
        Builtin::ListIndexOf => Prim::ListIndexOf,
        Builtin::ListMin => Prim::ListMin,
        Builtin::ListMax => Prim::ListMax,
        Builtin::ListInsertionPoint => Prim::ListInsertionPoint,
        Builtin::StrLen => Prim::StrLen,
        Builtin::StrByteCount => Prim::StrByteCount,
        Builtin::StrChars => Prim::StrChars,
        Builtin::StrLines => Prim::StrLines,
        Builtin::StrSplit => Prim::StrSplit,
        Builtin::StrTrim => Prim::StrTrim,
        Builtin::StrContains => Prim::StrContains,
        Builtin::StrStartsWith => Prim::StrStartsWith,
        Builtin::StrEndsWith => Prim::StrEndsWith,
        Builtin::StrReplace => Prim::StrReplace,
        Builtin::StrToUpper => Prim::StrToUpper,
        Builtin::StrToLower => Prim::StrToLower,
        Builtin::StrRepeat => Prim::StrRepeat,
        Builtin::StrIsAsciiDigit => Prim::StrIsAsciiDigit,
        Builtin::StrIsAsciiAlpha => Prim::StrIsAsciiAlpha,
        Builtin::StrIsAsciiAlphanumeric => Prim::StrIsAsciiAlphanumeric,
        Builtin::StrIsAsciiSpace => Prim::StrIsAsciiSpace,
        Builtin::IntCharacter => Prim::IntCharacter,
        Builtin::OptUnwrap => Prim::OptUnwrap,
        Builtin::OptUnwrapOr => Prim::OptUnwrapOr,
        Builtin::OptIsSome => Prim::OptIsSome,
        Builtin::OptIsNone => Prim::OptIsNone,
        Builtin::ResUnwrap => Prim::ResUnwrap,
        Builtin::ResUnwrapOr => Prim::ResUnwrapOr,
        Builtin::ResIsOk => Prim::ResIsOk,
        Builtin::ResIsErr => Prim::ResIsErr,
        Builtin::ChanNew => Prim::ChanNew,
        Builtin::ChanSend => Prim::ChanSend,
        Builtin::ChanReceive => Prim::ChanReceive,
        Builtin::ChanClose => Prim::ChanClose,
        Builtin::TaskJoin => Prim::TaskJoin(false),
        Builtin::FaultMessage => Prim::FaultMessage,
        Builtin::FaultSummary => Prim::FaultSummary,
        Builtin::FaultReport => Prim::FaultReport,
        Builtin::FaultSite => Prim::FaultSite,
        Builtin::FaultRestarts => Prim::FaultRestarts,
        Builtin::FaultSuppressed => Prim::FaultSuppressed,
        Builtin::FaultPropagate => Prim::FaultPropagate,
        other => return outside(format!("builtin {other:?}")),
    })
}

fn substitute(ty: &Ty, args: &[Ty]) -> Ty {
    let each = |items: &[Ty]| items.iter().map(|item| substitute(item, args)).collect();
    match ty {
        Ty::Param(index) => args.get(*index as usize).cloned().unwrap_or(Ty::Error),
        Ty::Tuple(items) => Ty::Tuple(each(items)),
        Ty::List(item) => Ty::List(Box::new(substitute(item, args))),
        Ty::Deque(item) => Ty::Deque(Box::new(substitute(item, args))),
        Ty::Set(item) => Ty::Set(Box::new(substitute(item, args))),
        Ty::Heap(item) => Ty::Heap(Box::new(substitute(item, args))),
        Ty::Task(item) => Ty::Task(Box::new(substitute(item, args))),
        Ty::Map(key, value) => Ty::Map(
            Box::new(substitute(key, args)),
            Box::new(substitute(value, args)),
        ),
        Ty::Struct(id, inner) => Ty::Struct(*id, each(inner)),
        Ty::Enum(id, inner) => Ty::Enum(*id, each(inner)),
        other => other.clone(),
    }
}

impl<'checked> Elaborator<'checked> {
    fn fire(&mut self, rule: Rule) {
        self.fired.insert(rule);
    }

    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.modules[module.0 as usize - STD_MODULES].ast()
    }

    fn site(&mut self, module: ModuleId, span: Span) -> Site {
        if let Some(site) = self.site_of.get(&(module, span.start)) {
            return Site(*site);
        }
        let index = module.0 as usize - STD_MODULES;
        let unit = &self.modules[index];
        let start = unit.ast().shown_span(span).start as usize;
        let shown = position(&self.shown[index], &unit.source, start);
        self.sites.push(Rc::from(shown));
        let site = self.sites.len() as u32 - 1;
        self.site_of.insert((module, span.start), site);
        Site(site)
    }

    /// `Linear(tau)` of `[S-TRAITS]`, computed from `Delta`: a resource, or anything that can hold one.
    fn linear(&mut self, ty: &Ty, generics: &[bool]) -> bool {
        self.fire(Rule::EType);
        self.fire(Rule::GType);
        self.linear_in(ty, generics, &mut Vec::new())
    }

    fn linear_in(&self, ty: &Ty, generics: &[bool], seen: &mut Vec<Ty>) -> bool {
        match ty {
            Ty::Param(index) => generics.get(*index as usize).copied().unwrap_or(false),
            Ty::Tuple(items) => items
                .iter()
                .any(|item| self.linear_in(item, generics, seen)),
            Ty::List(item) | Ty::Deque(item) | Ty::Task(item) | Ty::Map(_, item) => {
                self.linear_in(item, generics, seen)
            }
            Ty::Struct(id, args) => {
                let info = self.world.struct_info(*id);
                if info.resource {
                    return true;
                }
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                info.fields
                    .iter()
                    .any(|(_, field)| self.linear_in(&substitute(field, args), generics, seen))
            }
            Ty::Enum(id, args) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                self.world
                    .enum_info(*id)
                    .variants
                    .iter()
                    .any(|(_, payload)| {
                        payload
                            .iter()
                            .any(|field| self.linear_in(&substitute(field, args), generics, seen))
                    })
            }
            _ => false,
        }
    }

    fn copy(&mut self, body: &Body<'_>, ty: Option<&Ty>) -> bool {
        let generics = Rc::clone(&body.generics);
        ty.is_none_or(|ty| !self.linear(ty, &generics))
    }

    fn data_struct(&mut self, id: StructId) -> Done<u32> {
        if let Some(data) = self.data_of.get(&DataKey::Struct(id)) {
            return Ok(*data);
        }
        let info = self.world.struct_info(id);
        let index = self.data.len() as u32;
        self.data_of.insert(DataKey::Struct(id), index);
        self.data.push(Data {
            name: Rc::from(info.name.as_str()),
            ctors: vec![Ctor {
                name: Rc::from(info.name.as_str()),
                labels: info
                    .fields
                    .iter()
                    .map(|(name, _)| Rc::from(name.as_str()))
                    .collect(),
            }],
            structure: true,
            resource: info.resource,
            close: None,
        });
        if info.resource {
            let close = match info.close {
                Some(Close::Fn(close)) => self.code_for(close),
                Some(Close::Builtin(_)) => return outside("a compiler-owned resource"),
                None => return outside("a resource without its close"),
            };
            self.data[index as usize].close = Some(close);
        }
        Ok(index)
    }

    fn data_enum(&mut self, id: EnumId) -> u32 {
        if let Some(data) = self.data_of.get(&DataKey::Enum(id)) {
            return *data;
        }
        let info = self.world.enum_info(id);
        let index = self.data.len() as u32;
        self.data_of.insert(DataKey::Enum(id), index);
        self.data.push(Data {
            name: Rc::from(info.name.as_str()),
            ctors: info
                .variants
                .iter()
                .enumerate()
                .map(|(variant, (name, _))| Ctor {
                    name: Rc::from(name.as_str()),
                    labels: info
                        .variant_labels(variant as u32)
                        .iter()
                        .map(|label| Rc::from(label.as_str()))
                        .collect(),
                })
                .collect(),
            structure: false,
            resource: false,
            close: None,
        });
        index
    }

    fn code_for(&mut self, id: FnId) -> u32 {
        if let Some(code) = self.code_of.get(&id) {
            return *code;
        }
        let code = self.code.len() as u32;
        self.code.push(None);
        self.code_of.insert(id, code);
        self.jobs.push_back(Job::Function(id, code));
        code
    }

    fn scope_for(
        &self,
        module: ModuleId,
        key: ExprId,
        generics: Rc<[bool]>,
        result: Ty,
    ) -> Body<'checked> {
        let tables = self.checked.tables(module);
        Body {
            module,
            key,
            ast: self.ast(module),
            tables,
            generics,
            next_slot: tables.bodies.get(&key).map_or(0, |info| info.slots),
            result,
            constants: Vec::new(),
            default: false,
            captures: Vec::new(),
            moved: HashMap::new(),
            bound: HashMap::new(),
        }
    }

    fn function(&mut self, id: FnId) -> Done<Code> {
        let info = self.world.fn_info(id);
        if !info.witnesses.is_empty() {
            return outside("an interface bound");
        }
        let generics: Rc<[bool]> = info
            .bounds
            .iter()
            .map(|bounds| !bounds.contains(&Trait::Copy))
            .collect();
        let mut body = self.scope_for(info.module, info.body, generics, info.return_type.clone());
        let mut params = Vec::with_capacity(info.params.len());
        let mut prologue = Vec::new();
        for param in &info.params {
            let mode = if param.inout {
                Mode::Inout
            } else if param.read {
                Mode::Read
            } else {
                Mode::Value
            };
            let slot = self.parameter(&mut body, param.pattern, &mut prologue)?;
            params.push(Param { slot, mode });
        }
        let retiring = info.params.first().and_then(|param| match &param.ty {
            Ty::Struct(owner, _)
                if !param.inout
                    && !param.read
                    && self.world.struct_info(*owner).close == Some(Close::Fn(id)) =>
            {
                params.first().map(|param| param.slot)
            }
            _ => None,
        });
        let span = self.ast(info.module).expr(info.body).span;
        let inner = self.expr(&mut body, info.body)?;
        let site = self.site(info.module, info.span);
        let body_term = if prologue.is_empty() {
            inner
        } else {
            let at = self.site(info.module, span);
            term(Term::Block(prologue, inner, at))
        };
        Ok(Code {
            name: Rc::from(info.name.as_str()),
            params,
            slots: body.next_slot,
            body: body_term,
            site,
            retiring,
            entry: Vec::new(),
        })
    }

    fn closure(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        generics: Rc<[bool]>,
        captures: Vec<Option<Ty>>,
        thunk: bool,
    ) -> Done<Code> {
        let ast = self.ast(module);
        let ExprKind::Closure { params, body, .. } = &ast.expr(expr).kind else {
            return outside("a closure that is no closure");
        };
        let result = match self.checked.tables(module).expr_tys.get(&expr) {
            Some(Ty::Fn(_, result, _)) => (**result).clone(),
            _ => Ty::Error,
        };
        let mut scope = self.scope_for(module, expr, generics, result);
        let mut entry = Vec::new();
        if thunk {
            let generics = Rc::clone(&scope.generics);
            for (index, ty) in captures.iter().enumerate() {
                if ty.as_ref().is_some_and(|ty| self.linear(ty, &generics)) {
                    let slot = scope.fresh();
                    scope.moved.insert(index as u32, slot);
                    entry.push((index as u32, slot));
                }
            }
        }
        scope.captures = captures;
        let mut slots = Vec::with_capacity(params.len());
        let mut prologue = Vec::new();
        for param in params {
            let slot = self.parameter(&mut scope, param.pat, &mut prologue)?;
            slots.push(Param {
                slot,
                mode: Mode::Value,
            });
        }
        let inner = self.expr(&mut scope, *body)?;
        let site = self.site(module, ast.expr(expr).span);
        let body_term = if prologue.is_empty() {
            inner
        } else {
            term(Term::Block(prologue, inner, site))
        };
        Ok(Code {
            name: Rc::from("fn(..)"),
            params: slots,
            slots: scope.next_slot,
            body: body_term,
            site,
            retiring: None,
            entry,
        })
    }

    /// A parameter lands in its binding's slot, or in a fresh one its pattern then destructures.
    fn parameter(
        &mut self,
        body: &mut Body<'_>,
        pat: PatId,
        prologue: &mut Vec<Stmt>,
    ) -> Done<u32> {
        if let Some(PatRes::Binding(slot)) = body.tables.pattern_resolutions.get(&pat)
            && matches!(body.ast.pat(pat).kind, PatKind::Path { args: None, .. })
        {
            return Ok(*slot);
        }
        let slot = body.fresh();
        let pattern = self.pattern(body, pat)?;
        let site = self.site(body.module, body.ast.pat(pat).span);
        prologue.push(Stmt::Bind(
            pattern,
            term(Term::Move(Rc::new(Place {
                root: Root::Local(slot),
                path: Vec::new(),
            }))),
            site,
        ));
        Ok(slot)
    }

    fn constant(&mut self, id: ConstId) -> Done<u32> {
        if let Some(constant) = self.const_of.get(&id) {
            return Ok(*constant);
        }
        let index = self.consts.len() as u32;
        self.consts.push(None);
        self.const_of.insert(id, index);
        let info = self.world.const_info(id);
        let mut body = self.scope_for(info.module, info.value, Rc::from([]), Ty::Error);
        let init = self.expr(&mut body, info.value)?;
        let mut deps = Vec::new();
        for named in &body.constants {
            if let Some(Some(constant)) = self.consts.get(*named as usize) {
                for dep in &constant.deps {
                    if !deps.contains(dep) {
                        deps.push(*dep);
                    }
                }
            }
            if !deps.contains(named) {
                deps.push(*named);
            }
        }
        self.consts[index as usize] = Some(Constant {
            init,
            slots: body.next_slot,
            deps,
        });
        Ok(index)
    }

    fn ty(body: &Body<'_>, expr: ExprId) -> Option<Ty> {
        if let Some((_, ty)) = body.bound.get(&expr) {
            return Some(ty.clone());
        }
        body.tables.expr_tys.get(&expr).cloned()
    }

    fn expr(&mut self, body: &mut Body<'_>, id: ExprId) -> Done<T> {
        self.fire(Rule::EExpr);
        self.fire(Rule::GTerm);
        let ast = body.ast;
        let expr = ast.expr(id);
        let site = self.site(body.module, expr.span);
        if let Some((slot, _)) = body.bound.get(&id) {
            let payload = Place {
                root: Root::Local(*slot),
                path: Vec::new(),
            };
            return Ok(self.read_or_move(body, id, payload));
        }
        if matches!(Self::ty(body, id), Some(Ty::Raw(_))) {
            return outside("a raw float");
        }
        Ok(match &expr.kind {
            ExprKind::Missing(_) | ExprKind::Hole => return outside("a hole"),
            ExprKind::Break => term(Term::Break),
            ExprKind::Continue => term(Term::Continue),
            ExprKind::Return(value) => {
                let value = match value {
                    Some(value) => self.operand(body, *value)?,
                    None => unit(),
                };
                term(Term::Return(value))
            }
            ExprKind::Int(value) => {
                self.fire(Rule::GValue);
                term(Term::Value(integer(Self::ty(body, id).as_ref(), *value)?))
            }
            ExprKind::Float(literal) => {
                self.fire(Rule::GValue);
                term(Term::Value(Value::Float(literal.double)))
            }
            ExprKind::Bool(value) => {
                self.fire(Rule::GValue);
                term(Term::Value(Value::Bool(*value)))
            }
            ExprKind::Str(parts) => self.string(body, parts)?,
            ExprKind::Name(_) => self.name(body, id)?,
            ExprKind::Field { base, optional, .. } => {
                if body.tables.name_resolutions.contains_key(&id) {
                    self.name(body, id)?
                } else if *optional {
                    let Some(field) = body.tables.field_resolutions.get(&id).copied() else {
                        return outside("an unresolved field");
                    };
                    let member =
                        match &Self::payload(self.world.option, Self::ty(body, *base).as_ref()) {
                            Some(Ty::Struct(owner, args)) => self
                                .world
                                .struct_info(*owner)
                                .fields
                                .get(field as usize)
                                .map(|(_, ty)| substitute(ty, args)),
                            _ => None,
                        };
                    let Some(member) = member else {
                        return outside("an optional access to no struct field");
                    };
                    let flattens = self.flattens(&member)?;
                    self.optional(body, id, *base, flattens, |elaborator, body| {
                        let Some(mut place) = elaborator.place(body, *base)? else {
                            return outside("an optional receiver that is not bound");
                        };
                        place.path.push(Proj::Field(field));
                        Ok(elaborator.read_or_move(body, id, place))
                    })?
                } else if let Some(place) = self.place(body, id)? {
                    self.read_or_move(body, id, place)
                } else {
                    if !self.copy(body, Self::ty(body, *base).as_ref()) {
                        return outside("a field of a temporary that holds a resource");
                    }
                    let Some(field) = body.tables.field_resolutions.get(&id) else {
                        return outside("an unresolved field");
                    };
                    let base = self.expr(body, *base)?;
                    term(Term::Field(base, *field))
                }
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                self.fire(Rule::ESugar);
                if *optional {
                    let member = match body
                        .tables
                        .call_resolutions
                        .get(&id)
                        .map(|call| &call.target)
                    {
                        Some(CallTarget::Fn(function)) => {
                            Some(self.world.fn_info(*function).return_type.clone())
                        }
                        Some(CallTarget::Builtin(builtin)) => {
                            Some(self.world.builtin(*builtin).return_type.clone())
                        }
                        _ => None,
                    };
                    let Some(member) = member else {
                        return outside("an optional call of no named function");
                    };
                    let flattens = self.flattens(&member)?;
                    self.optional(body, id, *base, flattens, |elaborator, body| {
                        elaborator.call(body, id, Some(*base), None, args)
                    })?
                } else {
                    self.call(body, id, Some(*base), None, args)?
                }
            }
            ExprKind::Call { callee, args, .. } => {
                self.call(body, id, None, Some(*callee), args)?
            }
            ExprKind::Index { base, index } => {
                if let Some(place) = self.place(body, id)? {
                    self.read_or_move(body, id, place)
                } else {
                    if body.tables.index_kind.get(&id) == Some(&IndexKind::ListSlice) {
                        let base = self.operand(body, *base)?;
                        let window = self.operand(body, *index)?;
                        let args = [base, window]
                            .into_iter()
                            .enumerate()
                            .map(|(param, value)| Arg {
                                param: param as u32,
                                kind: ArgKind::Value(value),
                            })
                            .collect();
                        return Ok(term(Term::Primitive(Prim::ListSlice, args, site)));
                    }
                    if body.tables.index_kind.get(&id) != Some(&IndexKind::ListIndex) {
                        return outside("an index of something other than a list");
                    }
                    if !self.copy(body, Self::ty(body, *base).as_ref()) {
                        return outside("an index of a temporary that holds a resource");
                    }
                    let base = self.expr(body, *base)?;
                    let index = self.operand(body, *index)?;
                    term(Term::Index(base, index, site))
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let start = self.operand(body, *start)?;
                let end = self.operand(body, *end)?;
                term(Term::Range(start, end, *inclusive))
            }
            ExprKind::Unary { op, operand } => {
                let op = match op {
                    ast::UnOp::Neg => UnOp::Neg,
                    ast::UnOp::Not => UnOp::Not,
                    ast::UnOp::BitNot => UnOp::BitNot,
                };
                term(Term::Unary(op, self.operand(body, *operand)?, site))
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(body, id, *op, *lhs, *rhs, site)?,
            ExprKind::Chain { operands, ops } => self.chain(body, operands, ops, site)?,
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition = self.operand(body, *condition)?;
                let then = self.expr(body, *then_branch)?;
                let otherwise = match else_branch {
                    Some(otherwise) => self.expr(body, *otherwise)?,
                    None => unit(),
                };
                term(Term::If(condition, then, otherwise))
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let scrutinee = self.operand(body, *scrutinee)?;
                let mut elaborated = Vec::with_capacity(arms.len());
                for arm in arms {
                    let pat = self.pattern(body, arm.pat)?;
                    let guard = match arm.guard {
                        Some(guard) => Some(self.operand(body, guard)?),
                        None => None,
                    };
                    let arm_site = self.site(body.module, ast.pat(arm.pat).span);
                    elaborated.push(Arm {
                        pat,
                        guard,
                        body: self.expr(body, arm.body)?,
                        site: arm_site,
                    });
                }
                term(Term::Match(scrutinee, elaborated))
            }
            ExprKind::Block(block) => self.block(body, block, site)?,
            ExprKind::Closure { .. } => self.closure_value(body, id, false)?,
            ExprKind::Try(operand) => self.try_term(body, id, *operand)?,
            ExprKind::Spawn(thunk) => {
                term(Term::Spawn(self.closure_value(body, *thunk, true)?, site))
            }
            ExprKind::Scope { body: inner } => term(Term::Scope(self.expr(body, *inner)?, site)),
            ExprKind::Supervise { policy, thunk } => {
                let policy = match policy {
                    Some(policy) => Some(self.operand(body, *policy)?),
                    None => None,
                };
                let thunk = self.closure_value(body, *thunk, true)?;
                term(Term::Supervise(policy, thunk, site))
            }
            ExprKind::List(items) => {
                let mut elaborated = Vec::with_capacity(items.len());
                for item in items {
                    elaborated.push(self.operand(body, *item)?);
                }
                term(Term::List(elaborated))
            }
            ExprKind::MapLit(pairs) => {
                let mut elaborated = Vec::with_capacity(pairs.len());
                for (key, value) in pairs {
                    let key = self.operand(body, *key)?;
                    elaborated.push((key, self.operand(body, *value)?));
                }
                term(Term::Map(elaborated, site))
            }
            ExprKind::Tuple(items) if items.is_empty() => unit(),
            ExprKind::Tuple(items) => {
                let mut elaborated = Vec::with_capacity(items.len());
                for item in items {
                    elaborated.push(self.operand(body, *item)?);
                }
                term(Term::Tuple(elaborated))
            }
        })
    }

    /// An expression in value position: `[E-PLACE]` reads a `Copy` place and moves any other.
    fn payload(option: EnumId, ty: Option<&Ty>) -> Option<Ty> {
        match ty {
            Some(Ty::Enum(found, args)) if *found == option => args.first().cloned(),
            _ => None,
        }
    }

    /// Whether an optional chain's member is itself an `Option`, which spec/03 flattens; a member whose
    /// type a type parameter decides is outside, since a body is elaborated once for every instance.
    fn flattens(&self, member: &Ty) -> Done<bool> {
        match member {
            Ty::Enum(found, _) => Ok(*found == self.world.option),
            Ty::Param(_) => outside("an optional chain whose member type is a type parameter"),
            _ => Ok(false),
        }
    }

    /// `[E-EXPR]`'s optional field or call: one `match` on the receiver, `None => None` and
    /// `Some(x) => Some(...)` with `x` in the receiver's place, or the member itself when it is an `Option`.
    fn optional(
        &mut self,
        body: &mut Body<'_>,
        id: ExprId,
        base: ExprId,
        flattens: bool,
        inner: impl FnOnce(&mut Self, &mut Body<'_>) -> Done<T>,
    ) -> Done<T> {
        let option = self.world.option;
        let Some(payload) = Self::payload(option, Self::ty(body, base).as_ref()) else {
            return outside("an optional receiver that is no Option");
        };
        let scrutinee = self.operand(body, base)?;
        let slot = body.fresh();
        body.bound.insert(base, (slot, payload));
        let value = inner(self, body);
        body.bound.remove(&base);
        let value = value?;
        let data = self.data_enum(option);
        let site = self.site(body.module, body.ast.expr(id).span);
        Ok(term(Term::Match(
            scrutinee,
            vec![
                Arm {
                    pat: Pat::Ctor(data, 0, vec![Pat::Bind(slot)]),
                    guard: None,
                    body: if flattens {
                        value
                    } else {
                        term(Term::Ctor(data, 0, vec![(0, value)]))
                    },
                    site,
                },
                Arm {
                    pat: Pat::Ctor(data, 1, Vec::new()),
                    guard: None,
                    body: term(Term::Ctor(data, 1, Vec::new())),
                    site,
                },
            ],
        )))
    }

    fn operand(&mut self, body: &mut Body<'_>, id: ExprId) -> Done<T> {
        self.expr(body, id)
    }

    fn read_or_move(&mut self, body: &Body<'_>, id: ExprId, place: Place) -> T {
        self.fire(Rule::EPlace);
        self.fire(Rule::GPlace);
        if matches!(place.path.last(), Some(Proj::Key(..))) {
            return term(Term::Read(Rc::new(place)));
        }
        if self.copy(body, Self::ty(body, id).as_ref()) {
            term(Term::Read(Rc::new(place)))
        } else {
            term(Term::Move(Rc::new(place)))
        }
    }

    fn name(&mut self, body: &mut Body<'_>, id: ExprId) -> Done<T> {
        let Some(resolution) = body.tables.name_resolutions.get(&id).copied() else {
            return outside("an unresolved name");
        };
        Ok(match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                if body.default {
                    return outside("a default naming a local");
                }
                let place = self.place(body, id)?.expect("a local is a place");
                self.read_or_move(body, id, place)
            }
            NameRes::Const(constant) => {
                let index = self.constant(constant)?;
                body.constants.push(index);
                term(Term::Const(index))
            }
            NameRes::Fn(function) => {
                if !self.world.fn_info(function).witnesses.is_empty() {
                    return outside("a function with an interface bound as a value");
                }
                self.fire(Rule::GValue);
                term(Term::Value(Value::Fn(self.code_for(function))))
            }
            NameRes::Variant(enumeration, variant) => {
                if !self.world.enum_info(enumeration).variants[variant as usize]
                    .1
                    .is_empty()
                {
                    return outside("a variant constructor as a value");
                }
                let data = self.data_enum(enumeration);
                term(Term::Ctor(data, variant, Vec::new()))
            }
            NameRes::Builtin(_) => return outside("a builtin as a value"),
            NameRes::StructCtor(_) => return outside("a constructor as a value"),
        })
    }

    /// `[E-PLACE]`: a local, or a field or list index of a place.
    fn place(&mut self, body: &mut Body<'_>, id: ExprId) -> Done<Option<Place>> {
        if let Some((slot, _)) = body.bound.get(&id) {
            return Ok(Some(Place {
                root: Root::Local(*slot),
                path: Vec::new(),
            }));
        }
        let expr = body.ast.expr(id);
        Ok(match &expr.kind {
            ExprKind::Name(_) => match body.tables.name_resolutions.get(&id) {
                Some(NameRes::Local(slot)) => Some(Place {
                    root: Root::Local(*slot),
                    path: Vec::new(),
                }),
                Some(NameRes::Capture(index)) => Some(Place {
                    root: body.capture(*index),
                    path: Vec::new(),
                }),
                _ => None,
            },
            ExprKind::Field {
                base,
                optional: false,
                ..
            } if !body.tables.name_resolutions.contains_key(&id) => {
                let Some(field) = body.tables.field_resolutions.get(&id).copied() else {
                    return outside("an unresolved field");
                };
                self.place(body, *base)?.map(|mut place| {
                    place.path.push(Proj::Field(field));
                    place
                })
            }
            ExprKind::Index { base, index }
                if body.tables.index_kind.get(&id) == Some(&IndexKind::MapKey) =>
            {
                let Some(mut place) = self.place(body, *base)? else {
                    return outside("a key of a temporary map");
                };
                let site = self.site(body.module, expr.span);
                let key = self.operand(body, *index)?;
                place.path.push(Proj::Key(key, site));
                Some(place)
            }
            ExprKind::Index { base, .. }
                if body.tables.index_kind.get(&id) == Some(&IndexKind::ListSlice)
                    && !matches!(Self::ty(body, *base), Some(Ty::Bytes)) =>
            {
                None
            }
            ExprKind::Index { base, index } => {
                let Some(mut place) = self.place(body, *base)? else {
                    return Ok(None);
                };
                if !matches!(
                    body.tables.index_kind.get(&id),
                    Some(&IndexKind::ListIndex | &IndexKind::ListSlice)
                ) {
                    return outside("an index of something other than a list");
                }
                let site = self.site(body.module, expr.span);
                let index = self.operand(body, *index)?;
                place.path.push(Proj::Index(index, site));
                Some(place)
            }
            _ => None,
        })
    }

    fn string(&mut self, body: &mut Body<'_>, parts: &[StrPart]) -> Done<T> {
        self.fire(Rule::ESugar);
        if let [StrPart::Text(text)] = parts {
            self.fire(Rule::GValue);
            return Ok(term(Term::Value(Value::str(text))));
        }
        if parts.is_empty() {
            return Ok(term(Term::Value(Value::str(""))));
        }
        let mut args = Vec::with_capacity(parts.len());
        for (index, part) in parts.iter().enumerate() {
            let piece = match part {
                StrPart::Text(text) => term(Term::Value(Value::str(text))),
                StrPart::Hole { expr, format, .. } => {
                    let format = match format {
                        Some(spec) => self.format(spec)?,
                        None => Format::default(),
                    };
                    let shown = self.operand(body, *expr)?;
                    let site = self.site(body.module, body.ast.expr(*expr).span);
                    term(Term::Primitive(
                        Prim::Show(format),
                        vec![Arg {
                            param: 0,
                            kind: ArgKind::Value(shown),
                        }],
                        site,
                    ))
                }
            };
            args.push(Arg {
                param: index as u32,
                kind: ArgKind::Value(piece),
            });
        }
        let site = Site(0);
        Ok(term(Term::Primitive(Prim::Concat, args, site)))
    }

    fn format(&mut self, spec: &ast::FormatSpec) -> Done<Format> {
        self.fire(Rule::ESugar);
        let radix = match spec.kind {
            None => None,
            Some(ast::FmtKind::HexLower) => Some(Radix::HexLower),
            Some(ast::FmtKind::HexUpper) => Some(Radix::HexUpper),
            Some(ast::FmtKind::Binary) => Some(Radix::Binary),
            Some(ast::FmtKind::Scientific | ast::FmtKind::Percent) => {
                return outside("a scientific or percent format");
            }
        };
        Ok(Format {
            align: spec.align.map(|align| match align {
                ast::Align::Left => Align::Left,
                ast::Align::Right => Align::Right,
                ast::Align::Center => Align::Center,
            }),
            plus: spec.plus,
            zero: spec.zero,
            width: spec.width,
            comma: spec.comma,
            precision: spec.precision,
            radix,
        })
    }

    fn binary(
        &mut self,
        body: &mut Body<'_>,
        id: ExprId,
        op: ast::BinOp,
        lhs: ExprId,
        rhs: ExprId,
        site: Site,
    ) -> Done<T> {
        let left = self.operand(body, lhs)?;
        let right = self.operand(body, rhs)?;
        Ok(match op {
            ast::BinOp::And => term(Term::If(left, right, term(Term::Value(Value::Bool(false))))),
            ast::BinOp::Or => term(Term::If(left, term(Term::Value(Value::Bool(true))), right)),
            ast::BinOp::OrElse => {
                let option = self.data_enum(self.world.option);
                let slot = body.fresh();
                let payload = Place {
                    root: Root::Local(slot),
                    path: Vec::new(),
                };
                let taken = self.read_or_move(body, id, payload);
                let arm_site = self.site(body.module, body.ast.expr(lhs).span);
                term(Term::Match(
                    left,
                    vec![
                        Arm {
                            pat: Pat::Ctor(option, 0, vec![Pat::Bind(slot)]),
                            guard: None,
                            body: taken,
                            site: arm_site,
                        },
                        Arm {
                            pat: Pat::Ctor(option, 1, Vec::new()),
                            guard: None,
                            body: right,
                            site: arm_site,
                        },
                    ],
                ))
            }
            op => term(Term::Binary(
                binop(op).expect("an ordinary operator"),
                left,
                right,
                site,
            )),
        })
    }

    /// An ordering chain: each operand once, left to right, none after a false comparison.
    fn chain(
        &mut self,
        body: &mut Body<'_>,
        operands: &[ExprId],
        ops: &[ast::BinOp],
        site: Site,
    ) -> Done<T> {
        let mut slots = Vec::with_capacity(operands.len());
        let mut binds = Vec::with_capacity(operands.len());
        for operand in operands {
            let slot = body.fresh();
            let value = self.operand(body, *operand)?;
            let at = self.site(body.module, body.ast.expr(*operand).span);
            binds.push(Stmt::Bind(Pat::Bind(slot), value, at));
            slots.push(slot);
        }
        let read = |slot: u32| {
            term(Term::Read(Rc::new(Place {
                root: Root::Local(slot),
                path: Vec::new(),
            })))
        };
        let mut rest = term(Term::Value(Value::Bool(true)));
        for (index, op) in ops.iter().enumerate().rev() {
            let Some(op) = binop(*op) else {
                return outside("a chain of a short-circuit operator");
            };
            let test = term(Term::Binary(
                op,
                read(slots[index]),
                read(slots[index + 1]),
                site,
            ));
            let tested = term(Term::If(test, rest, term(Term::Value(Value::Bool(false)))));
            let bind = binds.pop().expect("one binding per operand");
            rest = term(Term::Block(vec![bind], tested, site));
        }
        let first = binds.pop().expect("a chain has two operands");
        Ok(term(Term::Block(vec![first], rest, site)))
    }

    fn block(&mut self, body: &mut Body<'_>, block: &ast::Block, site: Site) -> Done<T> {
        let mut statements = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            self.statement(body, statement, &mut statements)?;
        }
        let tail = match block.tail {
            Some(tail) => self.expr(body, tail)?,
            None => unit(),
        };
        Ok(term(Term::Block(statements, tail, site)))
    }

    fn statement(
        &mut self,
        body: &mut Body<'_>,
        statement: &ast::Stmt,
        into: &mut Vec<Stmt>,
    ) -> Done<()> {
        self.fire(Rule::EStmt);
        let site = self.site(body.module, statement.span);
        match &statement.kind {
            StmtKind::RejectedFunction(_) => return outside("a local function"),
            StmtKind::Let { target, value, .. } => {
                if body.default {
                    return outside("a binding inside a default");
                }
                let value = self.operand(body, *value)?;
                let pat = self.pattern(body, *target)?;
                into.push(Stmt::Bind(pat, value, site));
            }
            StmtKind::Assign {
                target,
                op: None,
                value,
            } if matches!(&body.ast.expr(*target).kind, ExprKind::Tuple(items) if !items.is_empty()) =>
            {
                let ExprKind::Tuple(items) = &body.ast.expr(*target).kind else {
                    return outside("a destructuring assignment to no tuple");
                };
                let value = self.operand(body, *value)?;
                let slots: Vec<u32> = items.iter().map(|_| body.fresh()).collect();
                let mut assigned = vec![Stmt::Bind(
                    Pat::Tuple(slots.iter().map(|slot| Pat::Bind(*slot)).collect()),
                    value,
                    site,
                )];
                for (item, slot) in items.iter().zip(&slots) {
                    let Some(place) = self.place(body, *item)? else {
                        return outside("an assignment to something other than a place");
                    };
                    let local = Rc::new(Place {
                        root: Root::Local(*slot),
                        path: Vec::new(),
                    });
                    let part = if self.copy(body, Self::ty(body, *item).as_ref()) {
                        term(Term::Read(local))
                    } else {
                        term(Term::Move(local))
                    };
                    assigned.push(Stmt::Assign(Rc::new(place), None, part));
                }
                into.push(Stmt::Evaluate(
                    term(Term::Block(assigned, unit(), site)),
                    site,
                ));
            }
            StmtKind::Assign { target, op, value } => {
                let Some(place) = self.place(body, *target)? else {
                    return outside("an assignment to something other than a place");
                };
                let op = match op {
                    Some(op) => match binop(*op) {
                        Some(op) => Some((op, site)),
                        None => return outside("a compound short-circuit"),
                    },
                    None => None,
                };
                let value = self.operand(body, *value)?;
                into.push(Stmt::Assign(Rc::new(place), op, value));
            }
            StmtKind::Expr(value) => {
                let value = self.expr(body, *value)?;
                into.push(Stmt::Evaluate(value, site));
            }
            StmtKind::Loop(kind) => {
                let looped = match kind {
                    ast::LoopKind::Iter {
                        pat,
                        iterable,
                        body: inner,
                    } => {
                        match Self::ty(body, *iterable) {
                            Some(
                                Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Deque(_) | Ty::Bytes,
                            ) => {}
                            Some(Ty::Struct(id, _))
                                if id == self.world.range || Some(id) == self.world.stride() => {}
                            _ => {
                                return outside(
                                    "an iteration of something other than a list or range",
                                );
                            }
                        }
                        let iterable = self.operand(body, *iterable)?;
                        let pat = self.pattern(body, *pat)?;
                        let inner = self.expr(body, *inner)?;
                        Term::Loop(Loop::Iterate(pat, iterable), inner)
                    }
                    ast::LoopKind::While {
                        condition,
                        body: inner,
                    } => {
                        let condition = self.operand(body, *condition)?;
                        Term::Loop(Loop::Pretest(condition), self.expr(body, *inner)?)
                    }
                    ast::LoopKind::Infinite { body: inner } => {
                        Term::Loop(Loop::Infinite, self.expr(body, *inner)?)
                    }
                };
                into.push(Stmt::Evaluate(term(looped), site));
            }
            StmtKind::Assert { condition, message } => {
                into.push(Stmt::Evaluate(
                    self.assertion(body, *condition, *message, site)?,
                    site,
                ));
            }
        }
        Ok(())
    }

    /// `assert c, m` is `if(c, (), panic(m))`; with no message a comparison shows both sides.
    fn assertion(
        &mut self,
        body: &mut Body<'_>,
        condition: ExprId,
        message: Option<ExprId>,
        site: Site,
    ) -> Done<T> {
        let panic = |text: T| {
            term(Term::Primitive(
                Prim::Panic,
                vec![Arg {
                    param: 0,
                    kind: ArgKind::Value(text),
                }],
                site,
            ))
        };
        if let Some(message) = message {
            let condition = self.operand(body, condition)?;
            let message = self.operand(body, message)?;
            return Ok(term(Term::If(condition, unit(), panic(message))));
        }
        if let ExprKind::Binary { op, lhs, rhs } = &body.ast.expr(condition).kind
            && op.is_comparison()
        {
            let op = binop(*op).expect("a comparison");
            let (left, right) = (body.fresh(), body.fresh());
            let read = |slot: u32| {
                term(Term::Read(Rc::new(Place {
                    root: Root::Local(slot),
                    path: Vec::new(),
                })))
            };
            let shown = |slot: u32| {
                term(Term::Primitive(
                    Prim::Show(Format::default()),
                    vec![Arg {
                        param: 0,
                        kind: ArgKind::Value(read(slot)),
                    }],
                    site,
                ))
            };
            let text = |text: String| term(Term::Value(Value::str(&text)));
            let message = term(Term::Primitive(
                Prim::Concat,
                [
                    text("assertion failed: ".to_string()),
                    shown(left),
                    text(format!(" {} ", op.spelling())),
                    shown(right),
                ]
                .into_iter()
                .enumerate()
                .map(|(param, piece)| Arg {
                    param: param as u32,
                    kind: ArgKind::Value(piece),
                })
                .collect(),
                site,
            ));
            let lhs = self.operand(body, *lhs)?;
            let rhs = self.operand(body, *rhs)?;
            let test = term(Term::Binary(op, read(left), read(right), site));
            return Ok(term(Term::Block(
                vec![
                    Stmt::Bind(Pat::Bind(left), lhs, site),
                    Stmt::Bind(Pat::Bind(right), rhs, site),
                ],
                term(Term::If(test, unit(), panic(message))),
                site,
            )));
        }
        let condition = self.operand(body, condition)?;
        Ok(term(Term::If(
            condition,
            unit(),
            panic(term(Term::Value(Value::str("assertion failed")))),
        )))
    }

    fn pattern(&mut self, body: &mut Body<'_>, id: PatId) -> Done<Pat> {
        self.fire(Rule::EPattern);
        self.fire(Rule::GPattern);
        let pat = body.ast.pat(id);
        Ok(match &pat.kind {
            PatKind::Missing(_) => return outside("a missing pattern"),
            PatKind::Wildcard(_) => Pat::Wild,
            PatKind::Path { .. } => match body.tables.pattern_resolutions.get(&id) {
                Some(PatRes::Binding(slot)) => Pat::Bind(*slot),
                Some(PatRes::Variant {
                    enumeration,
                    variant,
                    fields,
                }) => {
                    let arity = self.world.enum_info(*enumeration).variants[*variant as usize]
                        .1
                        .len();
                    let data = self.data_enum(*enumeration);
                    Pat::Ctor(data, *variant, self.fields(body, arity, fields)?)
                }
                Some(PatRes::Struct { id: owner, fields }) => {
                    let arity = self.world.struct_info(*owner).fields.len();
                    let data = self.data_struct(*owner)?;
                    Pat::Ctor(data, 0, self.fields(body, arity, fields)?)
                }
                None => return outside("an unresolved pattern"),
            },
            PatKind::Tuple(items) => {
                let mut elaborated = Vec::with_capacity(items.len());
                for item in items {
                    elaborated.push(self.pattern(body, *item)?);
                }
                Pat::Tuple(elaborated)
            }
            PatKind::LitInt(value) => Pat::Literal(integer(body.tables.pat_tys.get(&id), *value)?),
            PatKind::LitBool(value) => Pat::Literal(Value::Bool(*value)),
            PatKind::LitStr(text) => Pat::Literal(Value::str(text)),
            PatKind::Range { lo, hi, inclusive } => {
                Pat::IntRange(exact(*lo)?, exact(*hi)?, *inclusive)
            }
            PatKind::Or(alternatives) => {
                let mut elaborated = Vec::with_capacity(alternatives.len());
                for alternative in alternatives {
                    elaborated.push(self.pattern(body, *alternative)?);
                }
                Pat::Or(elaborated)
            }
        })
    }

    /// Labels reorder into declaration order; a field the pattern does not name is a wildcard.
    fn fields(
        &mut self,
        body: &mut Body<'_>,
        arity: usize,
        fields: &[(u32, PatId)],
    ) -> Done<Vec<Pat>> {
        let mut elaborated = vec![Pat::Wild; arity];
        for (index, pat) in fields {
            elaborated[*index as usize] = self.pattern(body, *pat)?;
        }
        Ok(elaborated)
    }

    /// A closure value; a task's thunk (`[R-SPAWN]`) moves its linear captures and copies the rest.
    fn closure_value(&mut self, body: &Body<'_>, id: ExprId, thunk: bool) -> Done<T> {
        let Some(info) = body.tables.closures.get(&id) else {
            return outside("an unrecorded closure");
        };
        let slot_tys = body.tables.bodies.get(&body.key).map(|info| &info.slot_tys);
        let types: Vec<Option<Ty>> = info
            .captures
            .iter()
            .map(|source| match source {
                CaptureSource::Local(slot) => slot_tys
                    .and_then(|types| types.get(*slot as usize))
                    .cloned(),
                CaptureSource::Capture(index) => {
                    body.captures.get(*index as usize).cloned().flatten()
                }
            })
            .collect();
        let generics = Rc::clone(&body.generics);
        let mut captures = Vec::with_capacity(info.captures.len());
        for (index, source) in info.captures.iter().enumerate() {
            let moved = thunk
                && types[index]
                    .as_ref()
                    .is_some_and(|ty| self.linear(ty, &generics));
            captures.push(Capture {
                from: match source {
                    CaptureSource::Local(slot) => Root::Local(*slot),
                    CaptureSource::Capture(index) => body.capture(*index),
                },
                cell: info.capture_cells.contains(&(index as u32)),
                escaping: info.escaping,
                moved,
            });
        }
        let code = self.code.len() as u32;
        self.code.push(None);
        self.jobs.push_back(Job::Closure {
            module: body.module,
            expr: id,
            generics,
            code,
            captures: types,
            thunk,
        });
        Ok(term(Term::Closure(code, captures)))
    }

    /// `try e` with the function's own error type: `match(e) { Ok(x) => x, Err(y) => return(Err(y)) }`.
    fn try_term(&mut self, body: &mut Body<'_>, id: ExprId, operand: ExprId) -> Done<T> {
        let result = self.world.result;
        let error = match (Self::ty(body, operand).as_ref(), &body.result) {
            (Some(Ty::Enum(found, args)), Ty::Enum(wanted, returned))
                if *found == result && *wanted == result && args.get(1) == returned.get(1) =>
            {
                args.get(1).cloned()
            }
            _ => return outside("try with an error conversion"),
        };
        let data = self.data_enum(result);
        let scrutinee = self.operand(body, operand)?;
        let (ok, err) = (body.fresh(), body.fresh());
        let local = |slot: u32| Place {
            root: Root::Local(slot),
            path: Vec::new(),
        };
        let value = self.read_or_move(body, id, local(ok));
        let error = if self.copy(body, error.as_ref()) {
            term(Term::Read(Rc::new(local(err))))
        } else {
            term(Term::Move(Rc::new(local(err))))
        };
        let site = self.site(body.module, body.ast.expr(id).span);
        Ok(term(Term::Match(
            scrutinee,
            vec![
                Arm {
                    pat: Pat::Ctor(data, 0, vec![Pat::Bind(ok)]),
                    guard: None,
                    body: value,
                    site,
                },
                Arm {
                    pat: Pat::Ctor(data, 1, vec![Pat::Bind(err)]),
                    guard: None,
                    body: term(Term::Return(term(Term::Ctor(data, 1, vec![(0, error)])))),
                    site,
                },
            ],
        )))
    }

    /// A resolved call: written order, each argument by its parameter's mode (`[E-PLACE]`, `[R-CALL]`).
    fn call(
        &mut self,
        body: &mut Body<'_>,
        id: ExprId,
        receiver: Option<ExprId>,
        callee: Option<ExprId>,
        args: &[ast::Arg],
    ) -> Done<T> {
        let Some(resolution) = body.tables.call_resolutions.get(&id) else {
            return outside("an unresolved call");
        };
        let resolution: &CallRes = resolution;
        let site = self.site(body.module, body.ast.expr(id).span);
        if args.iter().any(|arg| arg.label.is_some()) {
            self.fire(Rule::ESugar);
        }
        let modes: Vec<Mode> = match &resolution.target {
            CallTarget::Fn(function) => self
                .world
                .fn_info(*function)
                .params
                .iter()
                .map(|param| {
                    if param.inout {
                        Mode::Inout
                    } else if param.read {
                        Mode::Read
                    } else {
                        Mode::Value
                    }
                })
                .collect(),
            CallTarget::Builtin(builtin) => {
                let signature = self.world.builtin(*builtin);
                (0..signature.params.len())
                    .map(|param| match param {
                        0 if signature.first_inout => Mode::Inout,
                        0 if signature.first_read => Mode::Read,
                        _ => Mode::Value,
                    })
                    .collect()
            }
            _ => vec![Mode::Value; resolution.args.len()],
        };
        let default_module = match &resolution.target {
            CallTarget::Fn(function) => self.world.fn_info(*function).module,
            CallTarget::StructCtor(owner) | CallTarget::StructUpdate(owner) => {
                self.world.struct_info(*owner).module
            }
            _ => body.module,
        };
        let mut ordered: Vec<(usize, u32, ArgSource)> = resolution
            .args
            .iter()
            .enumerate()
            .map(|(param, source)| {
                let order = match source {
                    ArgSource::Receiver => 0,
                    ArgSource::Given(index) => 1 + *index as usize,
                    ArgSource::Default(_) => 1 + args.len() + param,
                };
                (order, param as u32, *source)
            })
            .collect();
        ordered.sort_by_key(|(order, ..)| *order);
        match &resolution.target {
            CallTarget::StructCtor(owner) => {
                let data = self.data_struct(*owner)?;
                let fields = self.values(body, &ordered, receiver, args, default_module)?;
                return Ok(term(Term::Ctor(data, 0, fields)));
            }
            CallTarget::Variant(enumeration, variant) => {
                let data = self.data_enum(*enumeration);
                let fields = self.values(body, &ordered, receiver, args, default_module)?;
                return Ok(term(Term::Ctor(data, *variant, fields)));
            }
            CallTarget::StructUpdate(owner) => {
                return self.update(body, id, *owner, &resolution.args, args, site);
            }
            CallTarget::Requirement { .. } => return outside("an interface requirement call"),
            CallTarget::Fn(_) | CallTarget::Builtin(_) | CallTarget::Value => {}
        }
        let mut elaborated = Vec::with_capacity(ordered.len());
        for (_, param, source) in &ordered {
            let mode = modes.get(*param as usize).copied().unwrap_or(Mode::Value);
            let expr = match source {
                ArgSource::Receiver => receiver.expect("a receiver argument has a receiver"),
                ArgSource::Given(index) => args[*index as usize].value,
                ArgSource::Default(default) => {
                    self.fire(Rule::ESugar);
                    let value = self.default(body, default_module, *default)?;
                    elaborated.push(Arg {
                        param: *param,
                        kind: match mode {
                            Mode::Read => ArgKind::OwnedRead(value),
                            Mode::Value | Mode::Inout => ArgKind::Value(value),
                        },
                    });
                    continue;
                }
            };
            let kind = match mode {
                Mode::Value => ArgKind::Value(self.operand(body, expr)?),
                Mode::Read => {
                    let linear = !self.copy(body, Self::ty(body, expr).as_ref());
                    match (linear, Self::field_path(body, expr)) {
                        (true, true) => {
                            let place = self.place(body, expr)?.expect("a field path is a place");
                            self.fire(Rule::EPlace);
                            ArgKind::Loan(Rc::new(place))
                        }
                        _ => ArgKind::OwnedRead(self.operand(body, expr)?),
                    }
                }
                Mode::Inout => {
                    let Some(place) = self.place(body, expr)? else {
                        return outside("an inout argument that is no place");
                    };
                    self.fire(Rule::EPlace);
                    let ty = resolution
                        .inout_sources
                        .iter()
                        .find(|source| source.param == *param)
                        .map(|source| source.ty.clone())
                        .or_else(|| Self::ty(body, expr));
                    let copy = self.copy(body, ty.as_ref());
                    ArgKind::Inout(Rc::new(place), copy)
                }
            };
            elaborated.push(Arg {
                param: *param,
                kind,
            });
        }
        Ok(match &resolution.target {
            CallTarget::Fn(function) if Some(*function) == self.world.range_reversal => {
                let (
                    Some(stride),
                    [
                        Arg {
                            kind: ArgKind::Value(window),
                            ..
                        },
                    ],
                ) = (self.world.stride(), elaborated.as_slice())
                else {
                    return outside("a reversal of no one range");
                };
                let stride = self.data_struct(stride)?;
                term(Term::Ctor(stride, 0, vec![(0, Rc::clone(window))]))
            }
            CallTarget::Fn(function) => {
                if !self.world.fn_info(*function).witnesses.is_empty() {
                    return outside("an interface bound");
                }
                term(Term::Call(
                    Callee::Fn(self.code_for(*function)),
                    elaborated,
                    site,
                ))
            }
            CallTarget::Builtin(builtin) => {
                let kind = self.world.builtin(*builtin).kind;
                let mut prim = match kind {
                    Builtin::Cap(CapOp::Delegate) => Prim::Delegate(self.data_struct(DELEGATED)?),
                    _ => primitive(kind)?,
                };
                if let Prim::TaskJoin(_) = prim {
                    let handle = receiver.or_else(|| args.first().map(|arg| arg.value));
                    let result = match handle.and_then(|handle| body.tables.expr_tys.get(&handle)) {
                        Some(Ty::Task(result)) => (**result).clone(),
                        _ => return outside("a join of an untyped handle"),
                    };
                    let generics = Rc::clone(&body.generics);
                    prim = Prim::TaskJoin(self.linear(&result, &generics));
                }
                term(Term::Primitive(prim, elaborated, site))
            }
            _ => {
                let Some(callee) = callee else {
                    return outside("a value call with no callee");
                };
                let callee = self.operand(body, callee)?;
                term(Term::Call(Callee::Value(callee), elaborated, site))
            }
        })
    }

    /// Whether an expression is a binding or a field path through one, which a `read` parameter borrows.
    fn field_path(body: &Body<'_>, id: ExprId) -> bool {
        match &body.ast.expr(id).kind {
            ExprKind::Name(_) => matches!(
                body.tables.name_resolutions.get(&id),
                Some(NameRes::Local(_) | NameRes::Capture(_))
            ),
            ExprKind::Field {
                base,
                optional: false,
                ..
            } if !body.tables.name_resolutions.contains_key(&id) => Self::field_path(body, *base),
            _ => false,
        }
    }

    fn values(
        &mut self,
        body: &mut Body<'_>,
        ordered: &[(usize, u32, ArgSource)],
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        default_module: ModuleId,
    ) -> Done<Vec<(u32, T)>> {
        let mut fields = Vec::with_capacity(ordered.len());
        for (_, field, source) in ordered {
            let value = match source {
                ArgSource::Receiver => {
                    self.operand(body, receiver.expect("a receiver argument has a receiver"))?
                }
                ArgSource::Given(index) => self.operand(body, args[*index as usize].value)?,
                ArgSource::Default(default) => self.default(body, default_module, *default)?,
            };
            fields.push((*field, value));
        }
        Ok(fields)
    }

    fn default(&mut self, body: &mut Body<'_>, module: ModuleId, expr: ExprId) -> Done<T> {
        let mut scope = Body {
            module,
            key: body.key,
            ast: self.ast(module),
            tables: self.checked.tables(module),
            generics: Rc::clone(&body.generics),
            next_slot: body.next_slot,
            result: Ty::Error,
            constants: Vec::new(),
            default: true,
            captures: Vec::new(),
            moved: HashMap::new(),
            bound: HashMap::new(),
        };
        let value = self.expr(&mut scope, expr)?;
        body.next_slot = scope.next_slot;
        body.constants.extend(scope.constants);
        Ok(value)
    }

    /// `T(..b, f: e)`: bind the base, then each replacement, then build in field order.
    fn update(
        &mut self,
        body: &mut Body<'_>,
        id: ExprId,
        owner: StructId,
        sources: &[ArgSource],
        args: &[ast::Arg],
        site: Site,
    ) -> Done<T> {
        let info = self.world.struct_info(owner);
        if info.resource {
            return outside("an update of a resource");
        }
        let type_args = match Self::ty(body, id).as_ref() {
            Some(Ty::Struct(_, type_args)) => type_args.clone(),
            _ => Vec::new(),
        };
        let data = self.data_struct(owner)?;
        let Some(base) = args.iter().find(|arg| arg.base) else {
            return outside("an update with no base");
        };
        let base_slot = body.fresh();
        let mut statements = vec![Stmt::Bind(
            Pat::Bind(base_slot),
            self.operand(body, base.value)?,
            site,
        )];
        let mut replaced: Vec<(u32, u32)> = Vec::new();
        let mut given: Vec<(u32, u32)> = sources
            .iter()
            .enumerate()
            .filter_map(|(field, source)| match source {
                ArgSource::Given(index) if *index != 0 => Some((*index, field as u32)),
                _ => None,
            })
            .collect();
        given.sort_unstable();
        for (index, field) in given {
            let slot = body.fresh();
            let value = self.operand(body, args[index as usize].value)?;
            statements.push(Stmt::Bind(Pat::Bind(slot), value, site));
            replaced.push((field, slot));
        }
        let mut fields = Vec::with_capacity(info.fields.len());
        for (field, (_, ty)) in info.fields.iter().enumerate() {
            let field = field as u32;
            let (place, ty) = match replaced.iter().find(|(at, _)| *at == field) {
                Some((_, slot)) => (
                    Place {
                        root: Root::Local(*slot),
                        path: Vec::new(),
                    },
                    substitute(ty, &type_args),
                ),
                None => (
                    Place {
                        root: Root::Local(base_slot),
                        path: vec![Proj::Field(field)],
                    },
                    substitute(ty, &type_args),
                ),
            };
            let taken = if self.copy(body, Some(&ty)) {
                term(Term::Read(Rc::new(place)))
            } else {
                term(Term::Move(Rc::new(place)))
            };
            fields.push((field, taken));
        }
        Ok(term(Term::Block(
            statements,
            term(Term::Ctor(data, 0, fields)),
            site,
        )))
    }
}
