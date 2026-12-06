use std::borrow::Cow;
use std::fmt;
use std::sync::OnceLock;

use crate::bytes::{Endian, Operation};
use crate::check::traits::Trait;
use crate::check::types::materialize::{Ordinary, ordinary};
use crate::check::types::{EnumId, ModuleId, StructId, Ty};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile, CompilerUsage};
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

/// What reading the embedded source has cost this process so far, on a meter of its own.
pub fn reading_usage() -> CompilerUsage {
    reader().usage()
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
                let key = entry.key.clone();
                match &*key {
                    "name" => row.name = Some(read(entry.string())),
                    "module" => row.module = Some(module(number, &read(entry.string()))),
                    "uses" => read(entry.strings(|_, effect| {
                        let known = standard_effect(number, &effect);
                        if let Err(at) = carriable.binary_search(&known) {
                            carriable.insert(at, known);
                        }
                    })),
                    _ => {}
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

const KEYS: [&str; 12] = [
    "name",
    "module",
    "generics",
    "params",
    "result",
    "uses",
    "behavior",
    "cleanup",
    "normal-cleanup",
    "allocates",
    "wrapper-only",
    "implementation",
];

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
    let mut seen = [false; KEYS.len()];
    for (offset, raw) in function.text.split('\n').enumerate() {
        let number = line_number(function.line, offset);
        charged(number, meter.work(1));
        let Line::Entry(entry) = read(read_line(raw, number)) else {
            continue;
        };
        let Some(key) = KEYS.iter().position(|known| *known == &*entry.key) else {
            defect(number, format_args!("a function has no `{}`", entry.key));
        };
        if std::mem::replace(&mut seen[key], true) {
            defect(number, format_args!("`{}` is written twice", KEYS[key]));
        }
        match KEYS[key] {
            "generics" => row.generics = strings(entry),
            "params" => row.params = strings(entry),
            "result" => row.result = Some(read(entry.string())),
            "uses" => read(entry.strings(|_, effect| {
                row.effects.push(standard_effect(number, &effect));
            })),
            "behavior" => read(entry.strings(|_, facet| {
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
            "cleanup" => row.cleanup = strings(entry),
            "normal-cleanup" => row.normal_cleanup = strings(entry),
            "allocates" => row.allocates = read(entry.boolean()),
            "wrapper-only" => row.wrapper_only = read(entry.boolean()),
            "implementation" => row.implementation = Some(read(entry.string())),
            _ => {}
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
#[expect(
    clippy::too_many_lines,
    reason = "one arm per engine operation, so the key set is read in one place"
)]
fn implementation(key: &str) -> Option<Builtin> {
    use Builtin as B;
    let words: Vec<&str> = key.split(' ').collect();
    Some(match words.as_slice() {
        ["cap", op @ ..] => B::Cap(capability(op)?),
        ["convert", to] => B::Convert {
            to: target(to)?,
            checked: false,
        },
        ["checked-convert", to] => B::Convert {
            to: target(to)?,
            checked: true,
        },
        ["integer", family, op] => B::Integer(
            match *family {
                "checked" => Family::Checked,
                "wrapping" => Family::Wrapping,
                "saturating" => Family::Saturating,
                _ => return None,
            },
            match *op {
                "add" => IntOp::Add,
                "sub" => IntOp::Sub,
                "mul" => IntOp::Mul,
                "div" => IntOp::Div,
                "rem" => IntOp::Rem,
                "neg" => IntOp::Neg,
                "abs" => IntOp::Abs,
                "shl" => IntOp::Shl,
                "shr" => IntOp::Shr,
                "pow" => IntOp::Pow,
                _ => return None,
            },
        ),
        ["bytes-number", operation, to, order] => B::BytesNumber(
            match *operation {
                "read" => Operation::Read,
                "write" => Operation::Write,
                "push" => Operation::Push,
                _ => return None,
            },
            target(to)?,
            match *order {
                "little" => Endian::Little,
                "big" => Endian::Big,
                _ => return None,
            },
        ),
        [plain] => match *plain {
            "abs-float" => B::AbsFloat,
            "abs-int" => B::AbsInt,
            "bytes-concat" => B::BytesConcat,
            "bytes-decode-utf8" => B::BytesDecodeUtf8,
            "bytes-get" => B::BytesGet,
            "bytes-len" => B::BytesLen,
            "bytes-new" => B::BytesNew,
            "bytes-push" => B::BytesPush,
            "chan-close" => B::ChanClose,
            "chan-new" => B::ChanNew,
            "chan-receive" => B::ChanReceive,
            "chan-send" => B::ChanSend,
            "checked-add-float" => B::CheckedAddFloat,
            "checked-div-float" => B::CheckedDivFloat,
            "checked-mul-float" => B::CheckedMulFloat,
            "checked-rem-float" => B::CheckedRemFloat,
            "checked-sqrt" => B::CheckedSqrt,
            "checked-sub-float" => B::CheckedSubFloat,
            "component-call" => B::ComponentCall,
            "component-close" => B::ComponentClose,
            "component-instantiate" => B::ComponentInstantiate,
            "count-ones" => B::CountOnes,
            "deque-back" => B::DequeBack,
            "deque-front" => B::DequeFront,
            "deque-len" => B::DequeLen,
            "deque-new" => B::DequeNew,
            "deque-pop-back" => B::DequePopBack,
            "deque-pop-front" => B::DequePopFront,
            "deque-push-back" => B::DequePushBack,
            "deque-push-front" => B::DequePushFront,
            "env-args" => B::EnvArgs,
            "env-var" => B::EnvVar,
            "exit" => B::Exit,
            "fault-kind" => B::FaultKind,
            "fault-message" => B::FaultMessage,
            "fault-propagate" => B::FaultPropagate,
            "fault-report" => B::FaultReport,
            "fault-restarts" => B::FaultRestarts,
            "fault-site" => B::FaultSite,
            "fault-summary" => B::FaultSummary,
            "fault-suppressed" => B::FaultSuppressed,
            "from-bits" => B::FromBits,
            "fs-exists" => B::FsExists,
            "fs-list-dir" => B::FsListDir,
            "fs-read-bytes" => B::FsReadBytes,
            "fs-read-text" => B::FsReadText,
            "fs-write-bytes" => B::FsWriteBytes,
            "fs-write-text" => B::FsWriteText,
            "heap-len" => B::HeapLen,
            "heap-new" => B::HeapNew,
            "heap-peek" => B::HeapPeek,
            "heap-pop" => B::HeapPop,
            "heap-push" => B::HeapPush,
            "int-character" => B::IntCharacter,
            "io-eprint" => B::IoEprint,
            "io-flush" => B::IoFlush,
            "io-read-bytes" => B::IoReadBytes,
            "io-read-line" => B::IoReadLine,
            "io-write" => B::IoWrite,
            "io-write-bytes" => B::IoWriteBytes,
            "list-concat" => B::ListConcat,
            "list-contains" => B::ListContains,
            "list-get" => B::ListGet,
            "list-index-of" => B::ListIndexOf,
            "list-insertion-point" => B::ListInsertionPoint,
            "list-join" => B::ListJoin,
            "list-len" => B::ListLen,
            "list-max" => B::ListMax,
            "list-min" => B::ListMin,
            "list-new" => B::ListNew,
            "list-pop" => B::ListPop,
            "list-push" => B::ListPush,
            "list-sort" => B::ListSort,
            "list-sorted" => B::ListSorted,
            "list-swap" => B::ListSwap,
            "list-to-bytes" => B::ListToBytes,
            "map-contains-key" => B::MapContainsKey,
            "map-first" => B::MapFirst,
            "map-keys" => B::MapKeys,
            "map-len" => B::MapLen,
            "map-new" => B::MapNew,
            "map-remove" => B::MapRemove,
            "map-values" => B::MapValues,
            "max-float" => B::MaxFloat,
            "max-int" => B::MaxInt,
            "min-float" => B::MinFloat,
            "min-int" => B::MinInt,
            "native-call" => B::NativeCall,
            "native-twin" => B::NativeTwin,
            "opt-is-none" => B::OptIsNone,
            "opt-is-some" => B::OptIsSome,
            "opt-unwrap" => B::OptUnwrap,
            "opt-unwrap-or" => B::OptUnwrapOr,
            "panic" => B::Panic,
            "print" => B::Print,
            "random-float" => B::RandomFloat,
            "random-int" => B::RandomInt,
            "res-is-err" => B::ResIsErr,
            "res-is-ok" => B::ResIsOk,
            "res-unwrap" => B::ResUnwrap,
            "res-unwrap-or" => B::ResUnwrapOr,
            "set-add" => B::SetAdd,
            "set-contains" => B::SetContains,
            "set-difference" => B::SetDifference,
            "set-intersect" => B::SetIntersect,
            "set-len" => B::SetLen,
            "set-new" => B::SetNew,
            "set-remove" => B::SetRemove,
            "set-union" => B::SetUnion,
            "sqrt" => B::Sqrt,
            "str-byte-count" => B::StrByteCount,
            "str-byte-slice" => B::StrByteSlice,
            "str-chars" => B::StrChars,
            "str-code-point" => B::StrCodePoint,
            "str-contains" => B::StrContains,
            "str-encode-utf8" => B::StrEncodeUtf8,
            "str-ends-with" => B::StrEndsWith,
            "str-is-ascii-alpha" => B::StrIsAsciiAlpha,
            "str-is-ascii-alphanumeric" => B::StrIsAsciiAlphanumeric,
            "str-is-ascii-digit" => B::StrIsAsciiDigit,
            "str-is-ascii-space" => B::StrIsAsciiSpace,
            "str-len" => B::StrLen,
            "str-lines" => B::StrLines,
            "str-parse-float" => B::StrParseFloat,
            "str-parse-int" => B::StrParseInt,
            "str-repeat" => B::StrRepeat,
            "str-replace" => B::StrReplace,
            "str-slice" => B::StrSlice,
            "str-split" => B::StrSplit,
            "str-starts-with" => B::StrStartsWith,
            "str-to-lower" => B::StrToLower,
            "str-to-upper" => B::StrToUpper,
            "str-trim" => B::StrTrim,
            "task-join" => B::TaskJoin,
            "time-monotonic-ms" => B::TimeMonotonicMs,
            "time-now-ms" => B::TimeNowMs,
            "time-sleep-ms" => B::TimeSleepMs,
            "to-bits" => B::ToBits,
            "total-key" => B::TotalKey,
            _ => return None,
        },
        _ => return None,
    })
}

fn capability(words: &[&str]) -> Option<CapOp> {
    use CapOp as C;
    Some(match words {
        ["child-release"] => C::ChildRelease,
        ["create-new"] => C::CreateNew,
        ["create-private"] => C::CreatePrivate,
        ["delegate"] => C::Delegate,
        ["env-get"] => C::EnvGet,
        ["env-names"] => C::EnvNames,
        ["env-only"] => C::EnvOnly,
        ["env-vars"] => C::EnvVars,
        ["exists"] => C::Exists,
        ["file-read"] => C::FileRead,
        ["file-release"] => C::FileRelease,
        ["file-sync"] => C::FileSync,
        ["file-write"] => C::FileWrite,
        ["io-console"] => C::IoConsole,
        ["io-eprint"] => C::IoEprint,
        ["io-flush"] => C::IoFlush,
        ["io-print"] => C::IoPrint,
        ["io-read-bytes"] => C::IoReadBytes,
        ["io-read-line"] => C::IoReadLine,
        ["io-write"] => C::IoWrite,
        ["io-write-bytes"] => C::IoWriteBytes,
        ["list-dir"] => C::ListDir,
        ["listener-release"] => C::ListenerRelease,
        ["mkdir-all"] => C::MkdirAll,
        ["net-accept"] => C::NetAccept,
        ["net-connect"] => C::NetConnect,
        ["net-host"] => C::NetHost,
        ["net-listen"] => C::NetListen,
        ["net-local-port"] => C::NetLocalPort,
        ["net-name"] => C::NetName,
        ["net-read"] => C::NetRead,
        ["net-shutdown"] => C::NetShutdown,
        ["net-write"] => C::NetWrite,
        ["open-append"] => C::OpenAppend,
        ["open-dir"] => C::OpenDir { write: false },
        ["open-dir", "write"] => C::OpenDir { write: true },
        ["open-read"] => C::OpenRead,
        ["open-write"] => C::OpenWrite,
        ["pipe-release"] => C::PipeRelease,
        ["proc-identity"] => C::ProcIdentity,
        ["proc-liveness"] => C::ProcLiveness,
        ["proc-read"] => C::ProcRead,
        ["proc-runner"] => C::ProcRunner,
        ["proc-spawn"] => C::ProcSpawn,
        ["proc-take-stderr"] => C::ProcTakeStderr,
        ["proc-take-stdin"] => C::ProcTakeStdin,
        ["proc-take-stdout"] => C::ProcTakeStdout,
        ["proc-terminate"] => C::ProcTerminate,
        ["proc-wait"] => C::ProcWait,
        ["proc-write"] => C::ProcWrite,
        ["random-float"] => C::RandomFloat,
        ["random-int"] => C::RandomInt,
        ["random-source"] => C::RandomSource,
        ["read-bytes"] => C::ReadBytes,
        ["read-text"] => C::ReadText,
        ["receive"] => C::Receive,
        ["remove-dir-all"] => C::RemoveDirAll,
        ["remove-file"] => C::RemoveFile,
        ["rename-replace"] => C::RenameReplace,
        ["revocable"] => C::Revocable,
        ["revoke"] => C::Revoke,
        ["secret-bytes"] => C::SecretBytes { source: false },
        ["secret-bytes", "source"] => C::SecretBytes { source: true },
        ["secret-equal"] => C::SecretEqual,
        ["secret-expose"] => C::SecretExpose,
        ["secret-expose-bytes"] => C::SecretExposeBytes,
        ["secret-int"] => C::SecretInt { source: false },
        ["secret-int", "source"] => C::SecretInt { source: true },
        ["secret-token"] => C::SecretToken { source: false },
        ["secret-token", "source"] => C::SecretToken { source: true },
        ["secret-wrap"] => C::SecretWrap,
        ["secret-wrap-bytes"] => C::SecretWrapBytes,
        ["secrets-source"] => C::SecretsSource,
        ["socket-release"] => C::SocketRelease,
        ["stat"] => C::Stat,
        ["test-root"] => C::TestRoot,
        ["time-clock"] => C::TimeClock,
        ["time-monotonic"] => C::TimeMonotonic,
        ["time-now"] => C::TimeNow,
        ["time-sleep"] => C::TimeSleep,
        ["try-lock"] => C::TryLock,
        ["write-bytes"] => C::WriteBytes,
        ["write-text"] => C::WriteText,
        _ => return None,
    })
}

#[cfg(test)]
#[test]
fn every_row_of_the_embedded_source_reads() {
    for function in functions() {
        function.row();
    }
}
