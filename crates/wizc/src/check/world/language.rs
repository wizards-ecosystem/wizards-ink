use std::fmt;
use std::sync::OnceLock;

use wizir::language::{Function, defect};
use wizir::prelude::{OPTION, STD_MODULE_NAMES};

use crate::check::traits::{Trait, TraitSet};
use crate::check::types::{EnumId, ModuleId, StructId, Ty};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile};
use crate::level::Level;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::{Lexed, lex_with};
use crate::syntax::parser::{Fragment, Parsed, parse_fragment, parse_with};
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;

use super::{BuiltinType, EnumInfo, Sealed, StructInfo, TypeDef, builtin_type};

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

/// Reads one row's type texts: a function's, or a type's declaration.
struct Reader<'row> {
    line: u32,
    name: &'row str,
    names: Vec<&'row str>,
    nominals: &'row Nominals,
}

impl Reader<'_> {
    fn refuse(&self, message: fmt::Arguments<'_>) -> ! {
        defect(self.line, format_args!("`{}`: {message}", self.name))
    }

    fn text<'text>(&self, source: &'text str, fragment: Fragment) -> Text<'text> {
        let meter = reader();
        let lexed = charged(self.line, lex_with(source, Level::CURRENT, meter));
        let parsed = charged(self.line, parse_fragment(source, &lexed, meter, fragment));
        self.parsed(source, lexed, parsed)
    }

    /// A type's declaration, read as a module that declares it alone.
    fn declaration<'text>(&self, source: &'text str) -> Text<'text> {
        let meter = reader();
        let lexed = charged(self.line, lex_with(source, Level::CURRENT, meter));
        let parsed = charged(self.line, parse_with(source, &lexed, meter));
        let text = self.parsed(source, lexed, parsed);
        let tree = &text.parsed.tree;
        if tree.child_nodes(tree.root).count() != 1 {
            self.refuse(format_args!("`{source}` declares one type"));
        }
        text
    }

    fn parsed<'text>(&self, source: &'text str, lexed: Lexed, parsed: Parsed) -> Text<'text> {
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
        let container = match builtin_type(name) {
            Some(BuiltinType::Scalar(_, ty)) => {
                self.arity(name, &args, 0);
                return ty.clone();
            }
            Some(BuiltinType::Container(container)) => container,
            None => return self.nominal(None, name, args),
        };
        self.arity(name, &args, container.bounds.len());
        let mut args = args.into_iter().map(Box::new);
        match (container.kind.unary(), args.next(), args.next()) {
            (Some(unary), Some(element), None) => unary(element),
            (None, Some(key), Some(value)) => Ty::Map(key, value),
            _ => self.refuse(format_args!("`{name}` takes its type arguments")),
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

/// The compiler-owned and host types, each kind in the order of its rows, and the ones every
/// module names bare.
pub(crate) struct Nominals {
    pub(crate) structs: Vec<StructInfo>,
    pub(crate) enums: Vec<EnumInfo>,
    pub(crate) bare: Vec<(String, TypeDef)>,
}

pub(crate) fn compiler_owned() -> &'static Nominals {
    static NOMINALS: OnceLock<Nominals> = OnceLock::new();
    NOMINALS.get_or_init(read_nominals)
}

struct TypeRow {
    line: u32,
    module: ModuleId,
    declaration: &'static str,
    sealed: Sealed,
    prelude: bool,
    docs: &'static str,
}

/// A `[[type]]` row with its module as an id and its kept traits as the facts a world holds.
fn typed_row(row: &'static wizir::language::Type) -> TypeRow {
    let mut sealed = Sealed::NONE;
    for kept in &row.keeps {
        match &**kept {
            "Show" => sealed.show = true,
            "Transfer" => sealed.transfer = true,
            other => defect(row.line, format_args!("a type keeps no `{other}`")),
        }
    }
    sealed.affine = row.affine;
    let module = row.module.map_or(0, |name| {
        STD_MODULE_NAMES
            .iter()
            .position(|known| *known == name)
            .unwrap_or_else(|| defect(row.line, format_args!("`{name}` is no standard module")))
    });
    TypeRow {
        line: row.line,
        module: ModuleId(module as u32),
        declaration: &row.declaration,
        sealed,
        prelude: row.prelude,
        docs: &row.docs,
    }
}

/// Every type row: first each declaration's name and parameters, so a field or payload may name
/// any type of the rows, then the fields and payloads.
fn read_nominals() -> Nominals {
    let rows: Vec<TypeRow> = wizir::language::types().iter().map(typed_row).collect();
    let mut shells = Nominals {
        structs: Vec::new(),
        enums: Vec::new(),
        bare: Vec::new(),
    };
    let mut declared = Vec::with_capacity(rows.len());
    for row in &rows {
        declared.push(shell(row, &mut shells));
    }
    let mut fields = Vec::new();
    let mut variants = Vec::new();
    for (row, (text, enumeration, index)) in rows.iter().zip(&declared) {
        let generic_names = if *enumeration {
            &shells.enums[*index].generic_names
        } else {
            &shells.structs[*index].generic_names
        };
        let reader = Reader {
            line: row.line,
            name: row.declaration,
            names: generic_names.iter().map(String::as_str).collect(),
            nominals: &shells,
        };
        let tree = &text.parsed.tree;
        let item = text.root();
        let named = |node: NodeId| {
            text.word(node, TokenKind::Ident)
                .unwrap_or_else(|| reader.refuse(format_args!("a member has a name")))
                .to_string()
        };
        if *enumeration {
            let read: Vec<(String, Vec<Ty>)> =
                tree.nodes_of(item, NodeKind::VariantDef)
                    .map(|variant| {
                        let payload =
                            tree.child_nodes(variant)
                                .map(|part| match tree.kind(part) {
                                    NodeKind::FieldDef => reader
                                        .refuse(format_args!("a built-in variant is unlabeled")),
                                    _ => reader.ty(text, part),
                                })
                                .collect();
                        (named(variant), payload)
                    })
                    .collect();
            variants.push((*index, read));
        } else {
            let read: Vec<(String, Ty)> = tree
                .nodes_of(item, NodeKind::FieldDef)
                .map(|field| match tree.child_nodes(field).next() {
                    Some(ty) => (named(field), reader.ty(text, ty)),
                    None => reader.refuse(format_args!("a field has a type")),
                })
                .collect();
            fields.push((*index, read));
        }
    }
    for (index, read) in fields {
        shells.structs[index].fields = read;
    }
    for (index, read) in variants {
        shells.enums[index].variants = read;
    }
    shells
}

/// A container row's parameters, each read as a written type parameter: the one trait its argument
/// must have, if any. A container holds any value, so a parameter has no `Copy` unless it says so.
pub(super) fn container_bounds(row: &'static wizir::language::Container) -> Vec<Option<Trait>> {
    let none = Nominals {
        structs: Vec::new(),
        enums: Vec::new(),
        bare: Vec::new(),
    };
    let reader = Reader {
        line: row.line,
        name: &row.name,
        names: Vec::new(),
        nominals: &none,
    };
    row.params
        .iter()
        .map(|source| {
            let text = reader.text(source, Fragment::Generic);
            let node = text.root();
            if text.word(node, TokenKind::Ident).is_none()
                || text.word(node, TokenKind::Resource).is_some()
            {
                reader.refuse(format_args!("`{source}` is a named type parameter"));
            }
            let mut bounds = text.parsed.tree.child_nodes(node).map(|bound| {
                text.plain(bound)
                    .and_then(Trait::parse)
                    .unwrap_or_else(|| reader.refuse(format_args!("a bound is a built-in trait")))
            });
            let bound = bounds.next();
            if bounds.next().is_some() {
                reader.refuse(format_args!("`{source}` has one bound at most"));
            }
            bound
        })
        .collect()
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

/// A row's type with its name and parameters and no members yet, added to `shells`; the
/// declaration's syntax, whether it is an enum, and its place among its kind.
fn shell<'row>(row: &'row TypeRow, shells: &mut Nominals) -> (Text<'row>, bool, usize) {
    let reader = Reader {
        line: row.line,
        name: row.declaration,
        names: Vec::new(),
        nominals: shells,
    };
    let text = reader.declaration(row.declaration);
    let tree = &text.parsed.tree;
    let item = text.root();
    let Some(name) = text.word(item, TokenKind::Ident) else {
        reader.refuse(format_args!("a type has a name"));
    };
    let mut generic_names = Vec::new();
    for parameter in tree
        .node_of(item, NodeKind::GenericParamList)
        .into_iter()
        .flat_map(|list| tree.child_nodes(list))
    {
        match text.word(parameter, TokenKind::Ident) {
            Some(generic) if tree.child_nodes(parameter).next().is_none() => {
                generic_names.push(generic.to_string());
            }
            _ => reader.refuse(format_args!("`{name}` takes plain type parameters")),
        }
    }
    let opaque = text.word(item, TokenKind::Opaque).is_some();
    if !opaque && row.sealed != Sealed::NONE {
        reader.refuse(format_args!(
            "only an opaque type keeps traits outside its module"
        ));
    }
    let bounds = generic_names.iter().map(|_| TraitSet::new()).collect();
    let enumeration = match tree.kind(item) {
        NodeKind::StructItem => false,
        NodeKind::EnumItem => true,
        _ => reader.refuse(format_args!("`{}` declares no type", row.declaration)),
    };
    let index = if enumeration {
        shells.enums.push(EnumInfo {
            module: row.module,
            name: name.to_string(),
            name_span: Span::new(0, 0),
            docs: row.docs.to_string(),
            generics: generic_names.len() as u32,
            generic_names,
            bounds,
            span: Span::new(0, 0),
            item: None,
            variants: Vec::new(),
            labels: Vec::new(),
            public: true,
            opaque,
        });
        shells.enums.len() - 1
    } else {
        shells.structs.push(StructInfo {
            module: row.module,
            name: name.to_string(),
            name_span: Span::new(0, 0),
            docs: row.docs.to_string(),
            generics: generic_names.len() as u32,
            generic_names,
            bounds,
            fields: Vec::new(),
            public: true,
            opaque,
            resource: text.word(item, TokenKind::Resource).is_some(),
            task_bound: false,
            generated: false,
            sealed: row.sealed,
            close: None,
            span: Span::new(0, 0),
            item: None,
        });
        shells.structs.len() - 1
    };
    if row.module == ModuleId(0) || row.prelude {
        let def = if enumeration {
            TypeDef::Enum(EnumId(index as u32))
        } else {
            TypeDef::Struct(StructId(index as u32))
        };
        shells.bare.push((name.to_string(), def));
    }
    (text, enumeration, index)
}

fn read_row(function: &'static Function) -> FunctionRow {
    let mut reader = Reader {
        line: function.line,
        name: &function.name,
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
