use std::rc::Rc;

use crate::value::{RawWidth, Value, Width};

pub type T = Rc<Term>;

/// `[G-PROGRAM]`, for the sequential fragment: data, function and closure bodies, constants and the entry.
#[derive(Debug)]
pub struct Program {
    pub data: Vec<Data>,
    pub code: Vec<Code>,
    pub consts: Vec<Constant>,
    /// Each source site, already rendered as `path:line:column`.
    pub sites: Vec<Rc<str>>,
    pub entry: u32,
    pub result: u32,
    pub option: u32,
    pub range: u32,
    /// The prelude's `Stride`, where the prelude publishes one.
    pub stride: Option<u32>,
    pub desc: u32,
    pub parse_error: u32,
    pub fs_error: u32,
    pub capabilities: CapabilityTypes,
    pub files: FileTypes,
    pub bindings: Vec<crate::foreign::Binding>,
    pub process: crate::machine::process::Types,
    pub net: crate::machine::net::Types,
    pub fault_kind: u32,
    pub utf8_error: u32,
    /// What the root `[E-ROOT]` makes for an entry that takes one holds: its ground effects, sorted.
    pub root: Rc<[String]>,
    pub bounds: Vec<(String, String)>,
    /// The prelude's graph domains, which spec/03 shows by their slots, where the prelude has them.
    pub domains: Option<Domains>,
}

/// The `Arena` and `Graph` datatypes and the positions of the fields their `Show` reads.
#[derive(Clone, Copy, Debug)]
pub struct Domains {
    pub arena: u32,
    pub graph: u32,
    pub tag: u32,
    pub marks: u32,
    pub values: u32,
    pub nodes: u32,
    pub links: u32,
    pub ends: u32,
}

#[derive(Debug)]
pub struct Data {
    pub name: Rc<str>,
    pub ctors: Vec<Ctor>,
    /// A struct shows its name and parentheses even with no fields; a variant shows its name alone.
    pub structure: bool,
    pub resource: bool,
    /// `Close[d]` of a resource datatype.
    pub close: Option<Closer>,
}

#[derive(Debug)]
pub struct Ctor {
    pub name: Rc<str>,
    /// The labels a value shows, empty for a positional variant.
    pub labels: Vec<Rc<str>>,
}

/// A declared function or a closure: its parameters land in `params[i].slot` at entry.
#[derive(Debug)]
pub struct Code {
    pub name: Rc<str>,
    pub params: Vec<Param>,
    pub slots: u32,
    /// A recursive instance has a frame before its body is demanded by an admitted call.
    pub body: Option<T>,
    /// What a frame that has run nothing leaves.
    pub site: Site,
    /// The body, whose end closes the parameters.
    pub end: Site,
    /// `[S-CLOSE]`: the retiring argument's slot when this is `Close[d]`.
    pub retiring: Option<u32>,
    /// A task's thunk: each linear capture and the slot it moves into when the task starts.
    pub entry: Vec<(u32, u32)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Param {
    pub slot: u32,
    pub mode: Mode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Value,
    Read,
    Inout,
}

#[derive(Debug)]
pub struct Constant {
    pub init: T,
    pub slots: u32,
    /// Every constant the initializer depends on, in `K` order.
    pub deps: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Site(pub u32);

/// `[G-TERM]`.
#[derive(Debug)]
pub enum Term {
    Value(Value),
    Read(Rc<Place>),
    Move(Rc<Place>),
    Tuple(Vec<T>),
    List(Vec<T>),
    /// `[R-MAP]`: pairs in written order; its site is where a displaced value's cleanup runs.
    Map(Vec<(T, T)>, Site),
    /// Children in written order, each with the field it fills.
    Ctor(u32, u32, Vec<(u32, T)>),
    Unary(UnOp, T, Site),
    Binary(BinOp, T, T, Site),
    Field(T, u32, Site),
    Range(T, T, bool),
    If(T, T, T),
    Match(T, Vec<Arm>),
    Block(Vec<Stmt>, T, Site),
    Closure(u32, Vec<Capture>),
    Call(Callee, Vec<Arg>, Site),
    Primitive(Prim, Vec<Arg>, Site),
    Return(T, Site),
    Break(Site),
    Continue(Site),
    Loop(Loop, T, Site),
    Const(u32),
    /// A constant's read or a default argument: what fails inside it unwinds the reader from this site.
    Inline(T, Site),
    /// `spawn(e)`: the thunk closure, made in the parent, which the child enters.
    Spawn(T, Site),
    Scope(T, Site),
    /// `supervise(p?, e)`: the policy and the thunk closure.
    Supervise(Option<T>, T, Site),
}

#[derive(Debug)]
pub struct Arm {
    pub pat: Pat,
    pub guard: Option<T>,
    pub body: T,
    pub site: Site,
    /// The body, whose end closes what the pattern bound.
    pub end: Site,
}

#[derive(Debug)]
pub enum Stmt {
    Bind(Pat, T, Site),
    Assign(Rc<Place>, Option<BinOp>, T, Site),
    Evaluate(T, Site),
}

#[derive(Debug)]
pub enum Loop {
    Iterate { pat: Pat, iterable: T, linear: bool },
    Pretest(T),
    Infinite,
}

/// `[G-PATTERN]`, with a constructor's sub-patterns in declaration order.
#[derive(Clone, Debug)]
pub enum Pat {
    Wild,
    Bind { slot: u32, position: u32 },
    Literal(Value),
    Tuple(Vec<Self>),
    Ctor(u32, u32, Vec<Self>),
    IntRange(i128, i128, bool),
    Or(Vec<Self>),
}

impl Pat {
    pub fn temporary(slot: u32) -> Self {
        Self::Bind {
            slot,
            position: slot,
        }
    }
}

/// `[G-PLACE]`: a root and a path whose index expressions are evaluated before the place forms.
#[derive(Clone, Debug)]
pub struct Place {
    pub root: Root,
    pub path: Vec<Proj>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Root {
    Local(u32),
    Capture(u32),
}

#[derive(Clone, Debug)]
pub enum Proj {
    Field(u32),
    Index(T, Site),
    /// A map entry: as a place it must be present; read last, it answers `V?`.
    Key(T, Site),
}

#[derive(Debug)]
pub enum Callee {
    Fn(u32),
    Value(T),
}

/// An argument in written order, with the parameter it fills.
#[derive(Debug)]
pub struct Arg {
    pub param: u32,
    pub kind: ArgKind,
}

#[derive(Debug)]
pub enum ArgKind {
    Value(T),
    Loan(Rc<Place>),
    OwnedRead(T),
    /// The place, and whether its type is `Copy`, so the call copies it in rather than taking it.
    Inout(Rc<Place>, bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Capture {
    pub from: Root,
    /// Shared with the creating frame: a nonescaping closure's cell, or an escaping closure's own.
    pub cell: bool,
    pub escaping: bool,
    /// A linear `Transfer` capture of a thunk: taken from its place, not copied (`[R-SPAWN]`).
    pub moved: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinOp {
    pub fn spelling(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CapabilityTypes {
    pub revoker: u32,
    pub denial: u32,
    pub enforcer: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct FileTypes {
    pub file: u32,
    pub metadata: u32,
    pub kind: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Closer {
    Function(u32),
    File,
    Process,
    Net,
    Revoker,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileOp {
    OpenDir { write: bool },
    ReadText,
    WriteText,
    ReadBytes,
    WriteBytes,
    Exists,
    ListDir,
    Stat,
    Lstat,
    Canonical,
    CanonicalEntry,
    Mkdir,
    MkdirAll,
    RemoveFile,
    RemoveDir,
    RemoveDirAll,
    RenameReplace,
    Replace,
    OpenRead,
    OpenEntry,
    OpenWrite,
    OpenAppend,
    CreateNew,
    CreatePrivate,
    FileRead,
    FileWrite,
    FileSync,
    FileStat,
    TryLock,
    FileRelease,
}

/// The primitives of `[P-PURE]` and `[P-HOST]` this machine defines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prim {
    Print,
    Eprint,
    Write,
    Panic,
    Exit,
    Args,
    /// `env.executable()`.
    Executable,
    /// `env.var(name)`, the ambient read of one variable.
    EnvVar,
    FsRead,
    FsWrite,
    FsReadBytes,
    FsWriteBytes,
    FsExists,
    FsList,
    /// `fs.canonical(path)`, or with `false` `fs.canonical_entry(path)`.
    FsCanonical(bool),
    /// `io.is_terminal(stream)`.
    IsTerminal,
    Revocable,
    Revoke,
    Files(FileOp),
    Component(u32, crate::foreign::ComponentOp),
    NativeTwin(u32),
    NativeCall,
    Process(crate::machine::process::Op),
    Net(crate::machine::net::Op),
    /// Interpolation: one value shown, then the pieces joined.
    Show(Format),
    Concat,
    Integer(Family, IntOp),
    /// `T(x)` and `x.checked_t()` to an integer domain, `None` for `Int`, from an integer or a `Float`.
    Convert(Option<Width>, bool),
    /// `Float(x)` from an integer, the nearest binary64 value, or from a raw float, which must be finite;
    /// checked, a raw float that is not answers `None`.
    ToFloat(bool),
    /// `Float32(x)` and `Float64(x)` from a `Float` or the other raw width.
    ToRaw(RawWidth),
    ToBits,
    FromBits,
    TotalKey,
    /// `checked_add` ... `checked_rem` of two `Float`s.
    CheckedFloat(BinOp),
    CheckedSqrt,
    ParseFloat,
    ParseFloat32,
    /// `bytes.read_T_E`, `write_T_E` and `push_T_E`.
    Number(Access, Encoding, Endian),
    Sqrt,
    Abs,
    Min,
    Max,
    CountOnes,
    ListNew,
    ListPush,
    ListPop,
    ListLen,
    ListContains,
    ListSwap,
    ListSort,
    ListSorted,
    ListGet,
    ListJoin,
    ListConcat,
    ListIndexOf,
    ListMin,
    ListMax,
    ListInsertionPoint,
    MapNew,
    MapLen,
    MapContainsKey,
    MapRemove,
    MapKeys,
    MapValues,
    MapFirst,
    SetNew,
    SetAdd,
    SetRemove,
    SetLen,
    SetContains,
    SetUnion,
    SetIntersect,
    SetDifference,
    DequeNew,
    DequePushFront,
    DequePushBack,
    DequePopFront,
    DequePopBack,
    DequeFront,
    DequeBack,
    DequeLen,
    HeapNew,
    HeapPush,
    HeapPop,
    HeapPeek,
    HeapLen,
    StrSlice,
    StrByteSlice,
    BytesNew,
    ReadLine,
    ReadBytes,
    ReadUntil,
    WriteBytes,
    Flush,
    Sleep,
    Monotonic,
    Now,
    RandomInt,
    RandomFloat,
    /// A capability narrowed from the root.
    Mint(Mint),
    /// An ambient primitive called through the capability that holds its effect, its first argument.
    Through(Held),
    EnvOnly,
    EnvGet,
    EnvNames,
    SecretWrap,
    SecretWrapBytes,
    SecretEqual,
    SecretExpose,
    SecretExposeBytes,
    /// `secrets.token`, `bytes` or `int`, and whether a `secrets.Source` is its first argument.
    SecretDraw(Draw, bool),
    /// `delegate(c)`: `ctor(Delegated, c)` of this datatype.
    Delegate(u32),
    Receive,
    BytesLen,
    BytesGet,
    BytesPush,
    BytesConcat,
    ListToBytes,
    EncodeUtf8,
    DecodeUtf8,
    StrCodePoint,
    StrParseInt,
    StrLen,
    StrByteCount,
    StrChars,
    StrLines,
    StrSplit,
    StrTrim,
    StrContains,
    StrStartsWith,
    StrEndsWith,
    StrReplace,
    StrToUpper,
    StrToLower,
    StrRepeat,
    StrIsAsciiDigit,
    StrIsAsciiAlpha,
    StrIsAsciiAlphanumeric,
    StrIsAsciiSpace,
    StrIsAlpha,
    StrIsSpace,
    IntCharacter,
    OptUnwrap,
    OptIsSome,
    OptIsNone,
    ResUnwrap,
    ResUnwrapOr,
    ResIsOk,
    ResIsErr,
    ChanNew,
    ChanSend,
    ChanReceive,
    ChanClose,
    /// `join`, which moves the result out of the handle.
    TaskJoin,
    TaskCancel,
    FaultKind,
    FaultMessage,
    FaultSummary,
    FaultReport,
    FaultSite,
    FaultRestarts,
    FaultSuppressed,
    FaultPropagate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Read,
    Write,
    Push,
}

/// What a number at an offset is: an integer of a domain, or a raw float's bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Int(Option<Width>),
    Raw(RawWidth),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Endian {
    Little,
    Big,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mint {
    Console,
    Vars,
    Clock,
    Source,
    Secrets,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Draw {
    Token,
    Bytes,
    Int,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Held {
    Print,
    Eprint,
    Write,
    WriteBytes,
    Flush,
    ReadLine,
    ReadBytes,
    ReadUntil,
    IsTerminal,
    Sleep,
    Monotonic,
    Now,
    RandomInt,
    RandomFloat,
}

impl Held {
    pub fn ambient(self) -> Prim {
        match self {
            Self::Print => Prim::Print,
            Self::Eprint => Prim::Eprint,
            Self::Write => Prim::Write,
            Self::WriteBytes => Prim::WriteBytes,
            Self::Flush => Prim::Flush,
            Self::ReadLine => Prim::ReadLine,
            Self::ReadBytes => Prim::ReadBytes,
            Self::ReadUntil => Prim::ReadUntil,
            Self::IsTerminal => Prim::IsTerminal,
            Self::Sleep => Prim::Sleep,
            Self::Monotonic => Prim::Monotonic,
            Self::Now => Prim::Now,
            Self::RandomInt => Prim::RandomInt,
            Self::RandomFloat => Prim::RandomFloat,
        }
    }

    /// The capability that holds the call's effect.
    pub fn holder(self) -> Mint {
        match self {
            Self::Sleep | Self::Monotonic | Self::Now => Mint::Clock,
            Self::RandomInt | Self::RandomFloat => Mint::Source,
            _ => Mint::Console,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Checked,
    Wrapping,
    Saturating,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IntOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    Abs,
    Shl,
    Shr,
    Pow,
}

/// A hole's format spec, `[align][sign][0][width][,][.precision][kind]`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Format {
    pub align: Option<Align>,
    pub plus: bool,
    pub zero: bool,
    pub width: Option<u32>,
    pub comma: bool,
    pub precision: Option<u32>,
    pub kind: Option<FormatKind>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormatKind {
    HexLower,
    HexUpper,
    Binary,
    Scientific,
    Percent,
}
