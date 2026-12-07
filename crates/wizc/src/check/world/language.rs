use std::fmt;
use std::sync::OnceLock;

use wizir::language::{Function, defect};
use wizir::prelude::{OPTION, STD_MODULE_NAMES};

use crate::check::traits::Trait;
use crate::check::types::materialize::{Ordinary, ordinary};
use crate::check::types::{EnumId, ModuleId, StructId, Ty};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile};
use crate::level::Level;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::{Lexed, lex_with};
use crate::syntax::parser::{Fragment, Parsed, parse_fragment};
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;

use super::bootstrap::nominals;
use super::storage::WorldStorage;
use super::type_lowering::scalar_type;
use super::{EnumInfo, StructInfo};

/// A built-in function of the language table, its types read on first use.
#[derive(Debug)]
pub struct FunctionEntry {
    pub written: &'static Function,
    read: OnceLock<FunctionRow>,
}

impl FunctionEntry {
    pub fn row(&'static self) -> &'static FunctionRow {
        self.read.get_or_init(|| read_row(self.written))
    }
}

/// One built-in function overload, its types read by the syntax parser.
#[derive(Debug)]
pub struct FunctionRow {
    pub written: &'static Function,
    pub generics: u32,
    pub bounds: Vec<(u32, Trait)>,
    pub params: Vec<Ty>,
    pub return_type: Ty,
    /// The type parameters whose values the call takes ownership of on every exit.
    pub cleanup: Vec<u32>,
    pub normal_cleanup: Vec<u32>,
    /// A call through a function value is passed its `read` argument by value, so it cleans that too.
    pub value_cleanup: Vec<u32>,
}

pub fn functions() -> &'static [FunctionEntry] {
    static ENTRIES: OnceLock<Vec<FunctionEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        wizir::language::functions()
            .iter()
            .map(|written| FunctionEntry {
                written,
                read: OnceLock::new(),
            })
            .collect()
    })
}

/// Bounded by the toolchain's own text and charged to no check, so a check's usage never depends on an earlier one.
fn reader() -> &'static CompilerControl {
    static READER: OnceLock<CompilerControl> = OnceLock::new();
    READER.get_or_init(|| CompilerControl::new(CompilerProfile::INTERNAL_UNBOUNDED))
}

fn charged<T>(line: u32, result: Result<T, CompilerError>) -> T {
    result.unwrap_or_else(|error| defect(line, format_args!("{error}")))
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
    function: &'row Function,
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
pub(crate) struct Nominals {
    pub(crate) structs: Vec<StructInfo>,
    pub(crate) enums: Vec<EnumInfo>,
}

pub(crate) fn compiler_owned() -> &'static Nominals {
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

fn read_row(function: &'static Function) -> FunctionRow {
    let mut reader = Reader {
        function,
        names: Vec::new(),
        nominals: compiler_owned(),
    };
    let generics: Vec<Text<'_>> = function
        .generics
        .iter()
        .map(|source| reader.text(source, Fragment::Generic))
        .collect();
    let (bounds, resources) = bounds(&mut reader, &generics);
    let mut params = Vec::with_capacity(function.params.len());
    for source in &function.params {
        let text = reader.text(source, Fragment::Parameter);
        match text.parsed.tree.child_nodes(text.root()).next() {
            Some(ty) => params.push(reader.ty(&text, ty)),
            None => reader.refuse(format_args!("a parameter has a type")),
        }
    }
    let result = reader.text(&function.result, Fragment::Type);
    let return_type = reader.ty(&result, result.root());
    let cleanup: Vec<u32> = function
        .cleanup
        .iter()
        .map(|name| reader.generic(name))
        .collect();
    let normal_cleanup: Vec<u32> = function
        .normal_cleanup
        .iter()
        .map(|name| reader.generic(name))
        .collect();
    let mut value_cleanup = cleanup.clone();
    if function.first_read
        && let Some(first) = params.first()
    {
        held_params(first, &mut |index| {
            if resources.contains(&index) && !value_cleanup.contains(&index) {
                value_cleanup.push(index);
            }
        });
        value_cleanup.sort_unstable();
    }
    FunctionRow {
        written: function,
        generics: reader.names.len() as u32,
        bounds,
        params,
        return_type,
        cleanup,
        normal_cleanup,
        value_cleanup,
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

#[cfg(test)]
#[test]
fn every_row_of_the_embedded_source_reads() {
    for function in functions() {
        function.row();
    }
}
