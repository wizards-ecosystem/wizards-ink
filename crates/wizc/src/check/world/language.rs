use std::borrow::Cow;
use std::fmt;
use std::sync::OnceLock;

use crate::bytes::{Endian, Operation};
use crate::check::traits::Trait;
use crate::check::types::materialize::{Ordinary, ordinary};
use crate::check::types::{EnumId, ModuleId, StructId, Ty};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile};
use crate::level::Level;
use crate::numeric::{Family, FloatKind, IntKind, IntOp, Target};
use crate::package::{EntryLine, Line, Syntax, read_line};
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::{Lexed, lex_with};
use crate::syntax::parser::{Fragment, Parsed, parse_fragment};
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;

use super::bootstrap::{OPTION, nominals};
use super::builtins::{Builtin, BuiltinBehavior, STD_EFFECTS, STD_MODULE_NAMES};
use super::capabilities::CapOp;
use super::storage::WorldStorage;
use super::type_lowering::scalar_type;
use super::{EnumInfo, StructInfo};

const PATH: &str = "crates/wizc/src/language.toml";
const SOURCE: &str = include_str!("../../language.toml");

/// Reads a key's words as its variant, and shows each variant as the key that names it: the one
/// table of the keys of an enum, which the exhaustive match of `Display` makes every variant join.
macro_rules! keyed {
    ($ty:ident, $formatter:ident {
        $($variant:ident $({ $field:ident: $value:literal })? = $($word:literal)+,)+
    } $($pattern:pat => $shown:expr,)*) => {
        impl $ty {
            fn keyed(words: &[&str]) -> Option<Self> {
                Some(match words {
                    $([$($word),+] => Self::$variant $({ $field: $value })?,)+
                    _ => return None,
                })
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, $formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                let words: &[&str] = match *self {
                    $(Self::$variant $({ $field: $value })? => &[$($word),+],)+
                    $($pattern => return $shown,)*
                };
                $formatter.write_str(&words.join(" "))
            }
        }
    };
}

/// A `[[function]]` row of the embedded source, indexed by name and module and read on first use.
#[derive(Debug)]
pub struct FunctionEntry {
    pub name: Cow<'static, str>,
    /// The standard module that publishes it; `None` for the prelude.
    pub module: Option<&'static str>,
    line: u32,
    text: &'static str,
    read: OnceLock<FunctionRow>,
}

impl FunctionEntry {
    pub fn row(&'static self) -> &'static FunctionRow {
        self.read.get_or_init(|| read_row(self))
    }
}

/// One built-in function overload, its types read by the syntax parser.
#[derive(Debug)]
pub struct FunctionRow {
    pub name: &'static str,
    pub generics: u32,
    pub bounds: Vec<(u32, Trait)>,
    pub params: Vec<Ty>,
    pub return_type: Ty,
    pub first_inout: bool,
    pub first_read: bool,
    pub effects: Vec<&'static str>,
    pub behavior: BuiltinBehavior,
    /// The type parameters whose values the call takes ownership of on every exit.
    pub cleanup: Vec<u32>,
    pub normal_cleanup: Vec<u32>,
    /// A call through a function value is passed its `read` argument by value, so it cleans that too.
    pub value_cleanup: Vec<u32>,
    pub allocates: bool,
    pub wrapper_only: bool,
    pub kind: Builtin,
}

struct Index {
    functions: Vec<FunctionEntry>,
    carriable: Vec<&'static str>,
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(read_index)
}

pub fn functions() -> &'static [FunctionEntry] {
    &index().functions
}

/// The standard effects some built-in performs, sorted.
pub fn carriable_effects() -> &'static [&'static str] {
    &index().carriable
}

/// Bounded by the toolchain's own text and charged to no check, so a check's usage never depends on an earlier one.
fn reader() -> &'static CompilerControl {
    static READER: OnceLock<CompilerControl> = OnceLock::new();
    READER.get_or_init(|| CompilerControl::new(CompilerProfile::INTERNAL_UNBOUNDED))
}

/// The embedded source is the toolchain's own, so a row that does not read stops it.
fn defect(line: u32, message: fmt::Arguments<'_>) -> ! {
    panic!("{PATH}:{line}: {message}")
}

fn charged<T>(line: u32, result: Result<T, CompilerError>) -> T {
    result.unwrap_or_else(|error| defect(line, format_args!("{error}")))
}

fn read<T>(result: Result<T, Syntax>) -> T {
    result.unwrap_or_else(|syntax| {
        defect(
            syntax.pos.line,
            format_args!("{}: {}", syntax.pos.col, syntax.message),
        )
    })
}

fn line_number(first: u32, offset: usize) -> u32 {
    u32::try_from(offset)
        .ok()
        .and_then(|offset| first.checked_add(offset))
        .unwrap_or(u32::MAX)
}

struct Indexing {
    line: u32,
    start: usize,
    name: Option<Cow<'static, str>>,
    module: Option<&'static str>,
}

impl Indexing {
    fn finish(self, end: usize) -> FunctionEntry {
        FunctionEntry {
            name: self
                .name
                .unwrap_or_else(|| defect(self.line, format_args!("a function needs `name`"))),
            module: self.module,
            line: self.line,
            text: &SOURCE[self.start..end],
            read: OnceLock::new(),
        }
    }
}

fn read_index() -> Index {
    let meter = reader();
    let mut functions = Vec::new();
    let mut carriable: Vec<&'static str> = Vec::with_capacity(STD_EFFECTS.len());
    let mut open: Option<Indexing> = None;
    let mut start = 0;
    for (offset, raw) in SOURCE.split('\n').enumerate() {
        let number = line_number(1, offset);
        charged(number, meter.work(1));
        let line_start = start;
        start += raw.len() + 1;
        match read(read_line(raw, number)) {
            Line::Blank => {}
            Line::Header {
                name, array, rest, ..
            } => {
                read(rest);
                if !array || name != "function" {
                    defect(number, format_args!("`{name}` is no table of the language"));
                }
                charged(number, meter.nodes(1));
                if let Some(row) = open.take() {
                    functions.push(row.finish(line_start));
                }
                open = Some(Indexing {
                    line: number,
                    start: line_start,
                    name: None,
                    module: None,
                });
            }
            Line::Entry(entry) => {
                let Some(row) = open.as_mut() else {
                    defect(number, format_args!("`{}` is outside a table", entry.key));
                };
                match key(number, &entry) {
                    Key::Name => row.name = Some(read(entry.string())),
                    Key::Module => row.module = Some(module(number, &read(entry.string()))),
                    Key::Uses => read(entry.strings(|_, effect| {
                        let known = standard_effect(number, &effect);
                        if let Err(at) = carriable.binary_search(&known) {
                            carriable.insert(at, known);
                        }
                    })),
                    Key::Generics
                    | Key::Params
                    | Key::Result
                    | Key::Behavior
                    | Key::Cleanup
                    | Key::NormalCleanup
                    | Key::Allocates
                    | Key::WrapperOnly
                    | Key::Implementation => {}
                }
            }
        }
    }
    if let Some(row) = open {
        functions.push(row.finish(SOURCE.len()));
    }
    Index {
        functions,
        carriable,
    }
}

fn module(line: u32, name: &str) -> &'static str {
    STD_MODULE_NAMES
        .iter()
        .copied()
        .find(|known| *known == name)
        .unwrap_or_else(|| defect(line, format_args!("`{name}` is no standard module")))
}

fn standard_effect(line: u32, path: &str) -> &'static str {
    STD_EFFECTS
        .iter()
        .copied()
        .find(|known| *known == path)
        .unwrap_or_else(|| defect(line, format_args!("`{path}` is no standard effect")))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Name,
    Module,
    Generics,
    Params,
    Result,
    Uses,
    Behavior,
    Cleanup,
    NormalCleanup,
    Allocates,
    WrapperOnly,
    Implementation,
}

keyed!(Key, formatter {
    Name = "name",
    Module = "module",
    Generics = "generics",
    Params = "params",
    Result = "result",
    Uses = "uses",
    Behavior = "behavior",
    Cleanup = "cleanup",
    NormalCleanup = "normal-cleanup",
    Allocates = "allocates",
    WrapperOnly = "wrapper-only",
    Implementation = "implementation",
});

fn key(line: u32, entry: &EntryLine<'static>) -> Key {
    Key::keyed(&[&*entry.key])
        .unwrap_or_else(|| defect(line, format_args!("a function has no `{}`", entry.key)))
}

#[derive(Default)]
struct Written {
    generics: Vec<Cow<'static, str>>,
    params: Vec<Cow<'static, str>>,
    result: Option<Cow<'static, str>>,
    effects: Vec<&'static str>,
    behavior: BuiltinBehavior,
    cleanup: Vec<Cow<'static, str>>,
    normal_cleanup: Vec<Cow<'static, str>>,
    allocates: bool,
    wrapper_only: bool,
    implementation: Option<Cow<'static, str>>,
}

fn strings(entry: EntryLine<'static>) -> Vec<Cow<'static, str>> {
    let mut values = Vec::new();
    read(entry.strings(|_, value| values.push(value)));
    values
}

fn written(function: &FunctionEntry) -> Written {
    let meter = reader();
    let mut row = Written::default();
    let mut seen = Vec::new();
    for (offset, raw) in function.text.split('\n').enumerate() {
        let number = line_number(function.line, offset);
        charged(number, meter.work(1));
        let Line::Entry(entry) = read(read_line(raw, number)) else {
            continue;
        };
        let key = key(number, &entry);
        if seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        seen.push(key);
        match key {
            Key::Name | Key::Module => {}
            Key::Generics => row.generics = strings(entry),
            Key::Params => row.params = strings(entry),
            Key::Result => row.result = Some(read(entry.string())),
            Key::Uses => read(entry.strings(|_, effect| {
                row.effects.push(standard_effect(number, &effect));
            })),
            Key::Behavior => read(entry.strings(|_, facet| {
                let slot = match &*facet {
                    "state" => &mut row.behavior.state,
                    "suspend" => &mut row.behavior.suspend,
                    "nondeterministic" => &mut row.behavior.nondeterministic,
                    "terminate" => &mut row.behavior.terminate,
                    "nonportable" => &mut row.behavior.nonportable,
                    other => defect(number, format_args!("`{other}` is no behavior")),
                };
                *slot = true;
            })),
            Key::Cleanup => row.cleanup = strings(entry),
            Key::NormalCleanup => row.normal_cleanup = strings(entry),
            Key::Allocates => row.allocates = read(entry.boolean()),
            Key::WrapperOnly => row.wrapper_only = read(entry.boolean()),
            Key::Implementation => row.implementation = Some(read(entry.string())),
        }
    }
    row
}

/// A row's type text, lexed and parsed by the rule a function reads it with.
struct Text<'text> {
    source: &'text str,
    lexed: Lexed,
    parsed: Parsed,
}

impl<'text> Text<'text> {
    fn root(&self) -> NodeId {
        let tree = &self.parsed.tree;
        tree.child_nodes(tree.root)
            .next()
            .expect("a fragment's root holds the fragment")
    }

    fn word(&self, node: NodeId, kind: TokenKind) -> Option<&'text str> {
        self.parsed
            .tree
            .token_of(&self.lexed, node, kind)
            .map(|token| token.span.text(self.source))
    }

    /// The name a node is, when it is one name and nothing more.
    fn plain(&self, node: NodeId) -> Option<&'text str> {
        let tree = &self.parsed.tree;
        let mut names = tree
            .tokens(&self.lexed, node)
            .filter(|token| token.kind == TokenKind::Ident);
        match (names.next(), names.next(), tree.child_nodes(node).next()) {
            (Some(name), None, None) if tree.kind(node) == NodeKind::PathType => {
                Some(name.span.text(self.source))
            }
            _ => None,
        }
    }
}

struct Reader<'row> {
    function: &'row FunctionEntry,
    names: Vec<&'row str>,
    nominals: &'static Nominals,
}

impl Reader<'_> {
    fn refuse(&self, message: fmt::Arguments<'_>) -> ! {
        defect(
            self.function.line,
            format_args!("`{}`: {message}", self.function.name),
        )
    }

    fn text<'text>(&self, source: &'text str, fragment: Fragment) -> Text<'text> {
        let meter = reader();
        let line = self.function.line;
        let lexed = charged(line, lex_with(source, Level::CURRENT, meter));
        let parsed = charged(line, parse_fragment(source, &lexed, meter, fragment));
        if let Some(diagnostic) = lexed.diagnostics.iter().chain(&parsed.diagnostics).next() {
            self.refuse(format_args!("`{source}`: {}", diagnostic.message));
        }
        Text {
            source,
            lexed,
            parsed,
        }
    }

    fn ty(&self, text: &Text<'_>, node: NodeId) -> Ty {
        let tree = &text.parsed.tree;
        match tree.kind(node) {
            NodeKind::PathType => {
                let mut segments = tree
                    .tokens(&text.lexed, node)
                    .filter(|token| token.kind == TokenKind::Ident)
                    .map(|token| token.span.text(text.source));
                let path = (segments.next(), segments.next(), segments.next());
                let args: Vec<Ty> = tree
                    .node_of(node, NodeKind::TypeArgList)
                    .map(|list| {
                        tree.child_nodes(list)
                            .map(|arg| self.ty(text, arg))
                            .collect()
                    })
                    .unwrap_or_default();
                match path {
                    (Some(name), None, None) => self.named(name, args),
                    (Some(scope), Some(name), None) => self.nominal(Some(scope), name, args),
                    _ => self.refuse(format_args!("a type path has one or two segments")),
                }
            }
            NodeKind::TupleType => Ty::Tuple(
                tree.child_nodes(node)
                    .map(|part| self.ty(text, part))
                    .collect(),
            ),
            NodeKind::OptionalType => match tree.child_nodes(node).next() {
                Some(inner) => Ty::Enum(OPTION, vec![self.ty(text, inner)]),
                None => self.refuse(format_args!("an optional type names its type")),
            },
            _ => self.refuse(format_args!("a built-in takes no function type")),
        }
    }

    fn arity(&self, name: &str, args: &[Ty], wanted: usize) {
        if args.len() != wanted {
            self.refuse(format_args!("`{name}` takes {wanted} type arguments"));
        }
    }

    fn named(&self, name: &str, args: Vec<Ty>) -> Ty {
        if let Some(index) = self.names.iter().position(|known| *known == name) {
            self.arity(name, &args, 0);
            return Ty::Param(index as u32);
        }
        let scalar = if name == "Never" {
            Some(Ty::Never)
        } else {
            scalar_type(name)
        };
        if let Some(ty) = scalar {
            self.arity(name, &args, 0);
            return ty;
        }
        let unary: fn(Box<Ty>) -> Ty = match name {
            "List" => Ty::List,
            "Set" => Ty::Set,
            "Deque" => Ty::Deque,
            "Heap" => Ty::Heap,
            "Task" => Ty::Task,
            "Channel" => Ty::Chan,
            "Map" => {
                self.arity(name, &args, 2);
                let mut args = args.into_iter().map(Box::new);
                return match (args.next(), args.next()) {
                    (Some(key), Some(value)) => Ty::Map(key, value),
                    _ => self.refuse(format_args!("`Map` takes 2 type arguments")),
                };
            }
            _ => return self.nominal(None, name, args),
        };
        self.arity(name, &args, 1);
        match args.into_iter().next() {
            Some(element) => unary(Box::new(element)),
            None => self.refuse(format_args!("`{name}` takes 1 type argument")),
        }
    }

    fn nominal(&self, scope: Option<&str>, name: &str, args: Vec<Ty>) -> Ty {
        let module = match scope {
            None => ModuleId(0),
            Some(scope) => STD_MODULE_NAMES
                .iter()
                .position(|known| *known == scope)
                .map_or_else(
                    || self.refuse(format_args!("`{scope}` is no standard module")),
                    |index| ModuleId(index as u32),
                ),
        };
        let matches = |at: ModuleId, known: &str| at == module && known == name;
        if let Some(index) = self
            .nominals
            .structs
            .iter()
            .position(|info| matches(info.module, &info.name))
        {
            self.arity(
                name,
                &args,
                self.nominals.structs[index].generic_names.len(),
            );
            return Ty::Struct(StructId(index as u32), args);
        }
        if let Some(index) = self
            .nominals
            .enums
            .iter()
            .position(|info| matches(info.module, &info.name))
        {
            self.arity(name, &args, self.nominals.enums[index].generic_names.len());
            return Ty::Enum(EnumId(index as u32), args);
        }
        self.refuse(format_args!("`{name}` is no built-in type"))
    }

    fn generic(&self, name: &str) -> u32 {
        self.names
            .iter()
            .position(|known| *known == name)
            .map_or_else(
                || self.refuse(format_args!("`{name}` is no type parameter")),
                |index| index as u32,
            )
    }
}

/// The compiler-owned types a row's type text may name, built once.
struct Nominals {
    structs: Vec<StructInfo>,
    enums: Vec<EnumInfo>,
}

fn compiler_owned() -> &'static Nominals {
    static NOMINALS: OnceLock<Nominals> = OnceLock::new();
    NOMINALS.get_or_init(|| {
        let (structs, enums) = ordinary(nominals(&Ordinary, &mut WorldStorage::default()));
        Nominals { structs, enums }
    })
}

/// Each type parameter's bounds, `Copy` unless it is a `resource`, and the resources without `Copy`.
fn bounds<'row>(
    reader: &mut Reader<'row>,
    generics: &[Text<'row>],
) -> (Vec<(u32, Trait)>, Vec<u32>) {
    let mut bounds = Vec::new();
    let mut resources = Vec::new();
    for (index, text) in generics.iter().enumerate() {
        let index = index as u32;
        let node = text.root();
        let Some(name) = text.word(node, TokenKind::Ident) else {
            reader.refuse(format_args!("a type parameter has a name"));
        };
        reader.names.push(name);
        let mut copy = false;
        for bound in text.parsed.tree.child_nodes(node) {
            let wanted = text
                .plain(bound)
                .and_then(Trait::parse)
                .unwrap_or_else(|| reader.refuse(format_args!("a bound is a built-in trait")));
            copy |= wanted == Trait::Copy || wanted.implied().contains(&Trait::Copy);
            bounds.push((index, wanted));
        }
        if text.word(node, TokenKind::Resource).is_none() && !copy {
            bounds.push((index, Trait::Copy));
        } else if !copy {
            resources.push(index);
        }
    }
    (bounds, resources)
}

fn read_row(function: &'static FunctionEntry) -> FunctionRow {
    let row = written(function);
    let mut reader = Reader {
        function,
        names: Vec::new(),
        nominals: compiler_owned(),
    };
    let generics: Vec<Text<'_>> = row
        .generics
        .iter()
        .map(|source| reader.text(source, Fragment::Generic))
        .collect();
    let (bounds, resources) = bounds(&mut reader, &generics);
    let mut first_inout = false;
    let mut first_read = false;
    let mut params = Vec::with_capacity(row.params.len());
    for (index, source) in row.params.iter().enumerate() {
        let text = reader.text(source, Fragment::Parameter);
        let node = text.root();
        let inout = text.word(node, TokenKind::Inout).is_some();
        let kept = text.word(node, TokenKind::Ident).is_some();
        if index == 0 {
            first_inout = inout;
            first_read = kept;
        } else if inout || kept {
            reader.refuse(format_args!(
                "only the first parameter is passed `inout` or `read`"
            ));
        }
        match text.parsed.tree.child_nodes(node).next() {
            Some(ty) => params.push(reader.ty(&text, ty)),
            None => reader.refuse(format_args!("a parameter has a type")),
        }
    }
    let Some(result) = &row.result else {
        reader.refuse(format_args!("a function needs `result`"));
    };
    let result = reader.text(result, Fragment::Type);
    let return_type = reader.ty(&result, result.root());
    let cleanup: Vec<u32> = row
        .cleanup
        .iter()
        .map(|name| reader.generic(name))
        .collect();
    let normal_cleanup: Vec<u32> = row
        .normal_cleanup
        .iter()
        .map(|name| reader.generic(name))
        .collect();
    let mut value_cleanup = cleanup.clone();
    if first_read && let Some(first) = params.first() {
        held_params(first, &mut |index| {
            if resources.contains(&index) && !value_cleanup.contains(&index) {
                value_cleanup.push(index);
            }
        });
        value_cleanup.sort_unstable();
    }
    let Some(key) = &row.implementation else {
        reader.refuse(format_args!("a function needs `implementation`"));
    };
    let kind = implementation(key)
        .unwrap_or_else(|| reader.refuse(format_args!("`{key}` is no implementation")));
    FunctionRow {
        name: &function.name,
        generics: reader.names.len() as u32,
        bounds,
        params,
        return_type,
        first_inout,
        first_read,
        effects: row.effects,
        behavior: row.behavior,
        cleanup,
        normal_cleanup,
        value_cleanup,
        allocates: row.allocates,
        wrapper_only: row.wrapper_only,
        kind,
    }
}

fn held_params(ty: &Ty, found: &mut impl FnMut(u32)) {
    if let Ty::Param(index) = ty {
        found(*index);
    }
    for child in ty.children() {
        held_params(child, found);
    }
}

fn target(word: &str) -> Option<Target> {
    match word {
        "Float" => Some(Target::Float),
        _ => IntKind::named(word)
            .map(Target::Int)
            .or_else(|| FloatKind::named(word).map(Target::Raw)),
    }
}

/// The engine operation a key names: the one place the key set meets `Builtin`.
fn implementation(key: &str) -> Option<Builtin> {
    let words: Vec<&str> = key.split(' ').collect();
    Some(match words.as_slice() {
        ["cap", op @ ..] => Builtin::Cap(CapOp::keyed(op)?),
        ["convert", to] => Builtin::Convert {
            to: target(to)?,
            checked: false,
        },
        ["checked-convert", to] => Builtin::Convert {
            to: target(to)?,
            checked: true,
        },
        ["integer", family, op] => {
            Builtin::Integer(Family::keyed(&[*family])?, IntOp::keyed(&[*op])?)
        }
        ["bytes-number", operation, to, order] => Builtin::BytesNumber(
            Operation::keyed(&[*operation])?,
            target(to)?,
            Endian::keyed(&[*order])?,
        ),
        plain => Builtin::keyed(plain)?,
    })
}

keyed!(Builtin, formatter {
    AbsFloat = "abs-float",
    AbsInt = "abs-int",
    BytesConcat = "bytes-concat",
    BytesDecodeUtf8 = "bytes-decode-utf8",
    BytesGet = "bytes-get",
    BytesLen = "bytes-len",
    BytesNew = "bytes-new",
    BytesPush = "bytes-push",
    ChanClose = "chan-close",
    ChanNew = "chan-new",
    ChanReceive = "chan-receive",
    ChanSend = "chan-send",
    CheckedAddFloat = "checked-add-float",
    CheckedDivFloat = "checked-div-float",
    CheckedMulFloat = "checked-mul-float",
    CheckedRemFloat = "checked-rem-float",
    CheckedSqrt = "checked-sqrt",
    CheckedSubFloat = "checked-sub-float",
    ComponentCall = "component-call",
    ComponentClose = "component-close",
    ComponentInstantiate = "component-instantiate",
    CountOnes = "count-ones",
    DequeBack = "deque-back",
    DequeFront = "deque-front",
    DequeLen = "deque-len",
    DequeNew = "deque-new",
    DequePopBack = "deque-pop-back",
    DequePopFront = "deque-pop-front",
    DequePushBack = "deque-push-back",
    DequePushFront = "deque-push-front",
    EnvArgs = "env-args",
    EnvVar = "env-var",
    Exit = "exit",
    FaultKind = "fault-kind",
    FaultMessage = "fault-message",
    FaultPropagate = "fault-propagate",
    FaultReport = "fault-report",
    FaultRestarts = "fault-restarts",
    FaultSite = "fault-site",
    FaultSummary = "fault-summary",
    FaultSuppressed = "fault-suppressed",
    FromBits = "from-bits",
    FsExists = "fs-exists",
    FsListDir = "fs-list-dir",
    FsReadBytes = "fs-read-bytes",
    FsReadText = "fs-read-text",
    FsWriteBytes = "fs-write-bytes",
    FsWriteText = "fs-write-text",
    HeapLen = "heap-len",
    HeapNew = "heap-new",
    HeapPeek = "heap-peek",
    HeapPop = "heap-pop",
    HeapPush = "heap-push",
    IntCharacter = "int-character",
    IoEprint = "io-eprint",
    IoFlush = "io-flush",
    IoReadBytes = "io-read-bytes",
    IoReadLine = "io-read-line",
    IoWrite = "io-write",
    IoWriteBytes = "io-write-bytes",
    ListConcat = "list-concat",
    ListContains = "list-contains",
    ListGet = "list-get",
    ListIndexOf = "list-index-of",
    ListInsertionPoint = "list-insertion-point",
    ListJoin = "list-join",
    ListLen = "list-len",
    ListMax = "list-max",
    ListMin = "list-min",
    ListNew = "list-new",
    ListPop = "list-pop",
    ListPush = "list-push",
    ListSort = "list-sort",
    ListSorted = "list-sorted",
    ListSwap = "list-swap",
    ListToBytes = "list-to-bytes",
    MapContainsKey = "map-contains-key",
    MapFirst = "map-first",
    MapKeys = "map-keys",
    MapLen = "map-len",
    MapNew = "map-new",
    MapRemove = "map-remove",
    MapValues = "map-values",
    MaxFloat = "max-float",
    MaxInt = "max-int",
    MinFloat = "min-float",
    MinInt = "min-int",
    NativeCall = "native-call",
    NativeTwin = "native-twin",
    OptIsNone = "opt-is-none",
    OptIsSome = "opt-is-some",
    OptUnwrap = "opt-unwrap",
    OptUnwrapOr = "opt-unwrap-or",
    Panic = "panic",
    Print = "print",
    RandomFloat = "random-float",
    RandomInt = "random-int",
    ResIsErr = "res-is-err",
    ResIsOk = "res-is-ok",
    ResUnwrap = "res-unwrap",
    ResUnwrapOr = "res-unwrap-or",
    SetAdd = "set-add",
    SetContains = "set-contains",
    SetDifference = "set-difference",
    SetIntersect = "set-intersect",
    SetLen = "set-len",
    SetNew = "set-new",
    SetRemove = "set-remove",
    SetUnion = "set-union",
    Sqrt = "sqrt",
    StrByteCount = "str-byte-count",
    StrByteSlice = "str-byte-slice",
    StrChars = "str-chars",
    StrCodePoint = "str-code-point",
    StrContains = "str-contains",
    StrEncodeUtf8 = "str-encode-utf8",
    StrEndsWith = "str-ends-with",
    StrIsAsciiAlpha = "str-is-ascii-alpha",
    StrIsAsciiAlphanumeric = "str-is-ascii-alphanumeric",
    StrIsAsciiDigit = "str-is-ascii-digit",
    StrIsAsciiSpace = "str-is-ascii-space",
    StrLen = "str-len",
    StrLines = "str-lines",
    StrParseFloat = "str-parse-float",
    StrParseInt = "str-parse-int",
    StrRepeat = "str-repeat",
    StrReplace = "str-replace",
    StrSlice = "str-slice",
    StrSplit = "str-split",
    StrStartsWith = "str-starts-with",
    StrToLower = "str-to-lower",
    StrToUpper = "str-to-upper",
    StrTrim = "str-trim",
    TaskJoin = "task-join",
    TimeMonotonicMs = "time-monotonic-ms",
    TimeNowMs = "time-now-ms",
    TimeSleepMs = "time-sleep-ms",
    ToBits = "to-bits",
    TotalKey = "total-key",
}
    Builtin::Cap(op) => write!(formatter, "cap {op}"),
    Builtin::Convert { to, checked: false } => write!(formatter, "convert {}", to.name()),
    Builtin::Convert { to, checked: true } => write!(formatter, "checked-convert {}", to.name()),
    Builtin::Integer(family, op) => write!(formatter, "integer {family} {op}"),
    Builtin::BytesNumber(operation, to, order) => {
        write!(formatter, "bytes-number {operation} {} {order}", to.name())
    },
);

keyed!(CapOp, formatter {
    ChildRelease = "child-release",
    CreateNew = "create-new",
    CreatePrivate = "create-private",
    Delegate = "delegate",
    EnvGet = "env-get",
    EnvNames = "env-names",
    EnvOnly = "env-only",
    EnvVars = "env-vars",
    Exists = "exists",
    FileRead = "file-read",
    FileRelease = "file-release",
    FileSync = "file-sync",
    FileWrite = "file-write",
    IoConsole = "io-console",
    IoEprint = "io-eprint",
    IoFlush = "io-flush",
    IoPrint = "io-print",
    IoReadBytes = "io-read-bytes",
    IoReadLine = "io-read-line",
    IoWrite = "io-write",
    IoWriteBytes = "io-write-bytes",
    ListDir = "list-dir",
    ListenerRelease = "listener-release",
    MkdirAll = "mkdir-all",
    NetAccept = "net-accept",
    NetConnect = "net-connect",
    NetHost = "net-host",
    NetListen = "net-listen",
    NetLocalPort = "net-local-port",
    NetName = "net-name",
    NetRead = "net-read",
    NetShutdown = "net-shutdown",
    NetWrite = "net-write",
    OpenAppend = "open-append",
    OpenDir { write: false } = "open-dir",
    OpenDir { write: true } = "open-dir" "write",
    OpenRead = "open-read",
    OpenWrite = "open-write",
    PipeRelease = "pipe-release",
    ProcIdentity = "proc-identity",
    ProcLiveness = "proc-liveness",
    ProcRead = "proc-read",
    ProcRunner = "proc-runner",
    ProcSpawn = "proc-spawn",
    ProcTakeStderr = "proc-take-stderr",
    ProcTakeStdin = "proc-take-stdin",
    ProcTakeStdout = "proc-take-stdout",
    ProcTerminate = "proc-terminate",
    ProcWait = "proc-wait",
    ProcWrite = "proc-write",
    RandomFloat = "random-float",
    RandomInt = "random-int",
    RandomSource = "random-source",
    ReadBytes = "read-bytes",
    ReadText = "read-text",
    Receive = "receive",
    RemoveDirAll = "remove-dir-all",
    RemoveFile = "remove-file",
    RenameReplace = "rename-replace",
    Revocable = "revocable",
    Revoke = "revoke",
    SecretBytes { source: false } = "secret-bytes",
    SecretBytes { source: true } = "secret-bytes" "source",
    SecretEqual = "secret-equal",
    SecretExpose = "secret-expose",
    SecretExposeBytes = "secret-expose-bytes",
    SecretInt { source: false } = "secret-int",
    SecretInt { source: true } = "secret-int" "source",
    SecretToken { source: false } = "secret-token",
    SecretToken { source: true } = "secret-token" "source",
    SecretWrap = "secret-wrap",
    SecretWrapBytes = "secret-wrap-bytes",
    SecretsSource = "secrets-source",
    SocketRelease = "socket-release",
    Stat = "stat",
    TestRoot = "test-root",
    TimeClock = "time-clock",
    TimeMonotonic = "time-monotonic",
    TimeNow = "time-now",
    TimeSleep = "time-sleep",
    TryLock = "try-lock",
    WriteBytes = "write-bytes",
    WriteText = "write-text",
});

keyed!(Family, formatter {
    Checked = "checked",
    Wrapping = "wrapping",
    Saturating = "saturating",
});

keyed!(IntOp, formatter {
    Add = "add",
    Sub = "sub",
    Mul = "mul",
    Div = "div",
    Rem = "rem",
    Neg = "neg",
    Abs = "abs",
    Shl = "shl",
    Shr = "shr",
    Pow = "pow",
});

keyed!(Operation, formatter {
    Read = "read",
    Write = "write",
    Push = "push",
});

keyed!(Endian, formatter {
    Little = "little",
    Big = "big",
});

#[cfg(test)]
#[test]
fn every_row_of_the_embedded_source_reads() {
    for function in functions() {
        function.row();
    }
}
