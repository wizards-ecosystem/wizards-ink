use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use crate::builtin::{Builtin, implementation};
use crate::prelude::STD_MODULE_NAMES;
use crate::toml::{EntryLine, Line, Syntax, Value, read_line};

pub const PATH: &str = "crates/wizir/src/language.toml";
const SOURCE: &str = include_str!("language.toml");

/// The effect of reaching the host without a capability.
pub const AMBIENT: &str = "ambient";

/// What a scoped grant of an effect narrows it to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    None,
    Path,
    Executable,
    /// A host and an optional port.
    Host,
    HostAndPort,
    /// Variable names separated by commas.
    Variables,
}

keyed!(Target, formatter {
    None = "none",
    Path = "path",
    Executable = "executable",
    Host = "host",
    HostAndPort = "host-and-port",
    Variables = "variables",
});

/// A standard effect: its dotted path, what a grant of it takes, and whether holding it is holding every authority.
#[derive(Debug)]
pub struct Effect {
    pub path: &'static str,
    pub target: Target,
    pub full_authority: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct BuiltinBehavior {
    pub state: bool,
    pub suspend: bool,
    pub nondeterministic: bool,
    pub terminate: bool,
    pub nonportable: bool,
}

/// One built-in function overload as the language table writes it; its type texts are each compiler's to read.
#[derive(Debug)]
pub struct Function {
    pub name: Cow<'static, str>,
    /// The standard module that publishes it; `None` for the prelude.
    pub module: Option<&'static str>,
    /// The line its row starts at.
    pub line: u32,
    pub generics: Vec<Cow<'static, str>>,
    /// Each parameter as written, with its passing.
    pub params: Vec<Cow<'static, str>>,
    pub result: Cow<'static, str>,
    pub first_inout: bool,
    pub first_read: bool,
    pub effects: Vec<&'static str>,
    pub behavior: BuiltinBehavior,
    /// The type parameters, by name, whose values the call takes ownership of on every exit.
    pub cleanup: Vec<Cow<'static, str>>,
    pub normal_cleanup: Vec<Cow<'static, str>>,
    pub allocates: bool,
    pub wrapper_only: bool,
    pub kind: Builtin,
}

/// A compiler-owned or host type as the language table writes it: a Wizzy declaration each compiler reads
/// with its own module parser, and the facts it cannot say. Its place among the rows is its position.
#[derive(Debug)]
pub struct Type {
    /// The standard module that declares it; `None` for a compiler-owned type.
    pub module: Option<&'static str>,
    /// The line its row starts at.
    pub line: u32,
    pub declaration: Cow<'static, str>,
    /// The traits it keeps outside its module, by name.
    pub keeps: Vec<Cow<'static, str>>,
    /// Whether it moves though it is no resource.
    pub affine: bool,
    /// Whether every module names it bare though a standard module declares it.
    pub prelude: bool,
    pub docs: Cow<'static, str>,
}

/// A built-in scalar type: its name, and the other names it is written by (`Int64` is `Int`).
#[derive(Debug)]
pub struct Scalar {
    pub name: Cow<'static, str>,
    pub line: u32,
    pub spellings: Vec<Cow<'static, str>>,
}

/// A built-in container type: its name, and its type parameters as written, each with the bounds
/// its argument must meet.
#[derive(Debug)]
pub struct Container {
    pub name: Cow<'static, str>,
    pub line: u32,
    pub params: Vec<Cow<'static, str>>,
}

/// What the runtime knows of a type row by its position: its name and, for an enum, its variants in order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Nominal<'row> {
    Struct(&'row str),
    Enum(&'row str, Vec<&'row str>),
}

impl Type {
    /// The declared name, and an enum's variant names: the leading word of each variant at the body's top level.
    pub fn nominal(&self) -> Nominal<'_> {
        let refuse =
            |what: &str| -> ! { defect(self.line, format_args!("`{}`: {what}", self.declaration)) };
        let Some((head, body)) = self.declaration.split_once('{') else {
            refuse("a type declaration has a body")
        };
        let mut words = head.split_whitespace();
        let mut kind = words.next();
        if kind == Some("opaque") {
            kind = words.next();
        }
        let name = words
            .next()
            .map(|word| word.split_once('<').map_or(word, |(name, _)| name))
            .filter(|name| is_word(name))
            .unwrap_or_else(|| refuse("a type has a name"));
        match kind {
            Some("struct" | "resource") => Nominal::Struct(name),
            Some("enum") => {
                let Some(body) = body.trim_end().strip_suffix('}') else {
                    refuse("an enum's body ends its declaration")
                };
                let mut variants = Vec::new();
                let mut depth = 0_u32;
                let mut start = 0;
                for (at, character) in body.char_indices().chain([(body.len(), ',')]) {
                    match character {
                        '(' | '[' | '{' => depth += 1,
                        ')' | ']' | '}' => {
                            depth = depth
                                .checked_sub(1)
                                .unwrap_or_else(|| refuse("an enum's brackets balance"));
                        }
                        ',' if depth == 0 => {
                            let variant = body[start..at].trim();
                            start = at + 1;
                            if variant.is_empty() {
                                continue;
                            }
                            let end = variant
                                .find(|character: char| !is_word_character(character))
                                .unwrap_or(variant.len());
                            if end == 0 {
                                refuse("a variant has a name");
                            }
                            variants.push(&variant[..end]);
                        }
                        _ => {}
                    }
                }
                if depth != 0 {
                    refuse("an enum's brackets balance");
                }
                Nominal::Enum(name, variants)
            }
            _ => refuse("a type is a struct, a resource or an enum"),
        }
    }
}

fn is_word_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

fn is_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_word_character)
}

struct Table {
    effects: Vec<Effect>,
    scalars: Vec<Scalar>,
    containers: Vec<Container>,
    functions: Vec<Function>,
    types: Vec<Type>,
    carriable: Vec<&'static str>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(read_table)
}

/// The standard effect forest, in the order of the embedded source, which is the order a world declares them in.
pub fn effects() -> &'static [Effect] {
    &table().effects
}

/// Every built-in scalar type, in the order of the embedded source.
pub fn scalars() -> &'static [Scalar] {
    &table().scalars
}

/// Every built-in container type, in the order of the embedded source.
pub fn containers() -> &'static [Container] {
    &table().containers
}

/// Every built-in function, in the order of the embedded source, which is the order of their ids.
pub fn functions() -> &'static [Function] {
    &table().functions
}

/// Every compiler-owned and host type, in the order of the embedded source.
pub fn types() -> &'static [Type] {
    &table().types
}

/// The standard effects some built-in performs, sorted.
pub fn carriable_effects() -> &'static [&'static str] {
    &table().carriable
}

/// A builtin's identity across toolchains: its standard module and a dot, its name, and its parameters and
/// result as written, with rows that write alike numbered ` #2`, ` #3` and so on in source order.
pub fn signature(index: usize) -> Option<&'static str> {
    signatures().get(index).map(String::as_str)
}

/// The builtin a signature names, by its index.
pub fn by_signature(signature: &str) -> Option<(usize, &'static Function)> {
    let index = signatures().iter().position(|known| known == signature)?;
    Some((index, functions().get(index)?))
}

fn signatures() -> &'static [String] {
    static SIGNATURES: OnceLock<Vec<String>> = OnceLock::new();
    SIGNATURES.get_or_init(|| {
        let mut alike: HashMap<String, u32> = HashMap::new();
        functions()
            .iter()
            .map(|function| {
                let written = format!(
                    "{}{}{}({}) -> {}",
                    function.module.unwrap_or_default(),
                    if function.module.is_some() { "." } else { "" },
                    function.name,
                    function.params.join(", "),
                    function.result
                );
                let count = alike.entry(written.clone()).or_insert(0);
                *count += 1;
                if *count == 1 {
                    written
                } else {
                    format!("{written} #{count}")
                }
            })
            .collect()
    })
}

fn refused(line: u32, name: &str, message: fmt::Arguments<'_>) -> ! {
    defect(line, format_args!("`{name}`: {message}"))
}

/// The embedded source is the toolchain's own, so a row that does not read stops it.
pub fn defect(line: u32, message: fmt::Arguments<'_>) -> ! {
    panic!("{PATH}:{line}: {message}")
}

fn read<T>(result: Result<T, Syntax>) -> T {
    result.unwrap_or_else(|syntax| {
        defect(
            syntax.pos.line,
            format_args!("{}: {}", syntax.pos.col, syntax.message),
        )
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeKey {
    Module,
    Declaration,
    Keeps,
    Affine,
    Prelude,
    Docs,
}

keyed!(TypeKey, formatter {
    Module = "module",
    Declaration = "declaration",
    Keeps = "keeps",
    Affine = "affine",
    Prelude = "prelude",
    Docs = "docs",
});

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

/// The table or row being read.
enum Open {
    Effects,
    Scalar(Named),
    Container(Named),
    Function(Written),
    Type(WrittenType),
}

fn read_table() -> Table {
    let mut effects: Vec<Effect> = Vec::new();
    let mut effects_read = false;
    let mut scalars = Vec::new();
    let mut containers = Vec::new();
    let mut functions = Vec::new();
    let mut types = Vec::new();
    let mut open: Option<Open> = None;
    for (offset, raw) in SOURCE.split('\n').enumerate() {
        let number = u32::try_from(offset + 1).unwrap_or(u32::MAX);
        match read(read_line(raw, number)) {
            Line::Blank => {}
            Line::Header {
                name, array, rest, ..
            } => {
                read(rest);
                let next = match (array, &*name) {
                    (false, "effects") if !effects_read => {
                        effects_read = true;
                        Open::Effects
                    }
                    (true, "scalar") => Open::Scalar(Named::new(number, NamedKey::Spellings)),
                    (true, "container") => Open::Container(Named::new(number, NamedKey::Params)),
                    (true, "function") => Open::Function(Written::new(number)),
                    (true, "type") => Open::Type(WrittenType::new(number)),
                    (false, "effects") => {
                        defect(number, format_args!("`effects` is written twice"))
                    }
                    _ => defect(number, format_args!("`{name}` is no table of the language")),
                };
                if let Some(row) = open.replace(next) {
                    close(
                        row,
                        &mut scalars,
                        &mut containers,
                        &mut functions,
                        &mut types,
                    );
                }
            }
            Line::Entry(entry) => match open.as_mut() {
                Some(Open::Effects) => effects.push(standard_effect(number, entry, &effects)),
                Some(Open::Scalar(row) | Open::Container(row)) => row.entry(number, entry),
                Some(Open::Function(row)) => row.entry(number, entry, &effects),
                Some(Open::Type(row)) => row.entry(number, entry),
                None => defect(number, format_args!("`{}` is outside a table", entry.key)),
            },
        }
    }
    if let Some(row) = open {
        close(
            row,
            &mut scalars,
            &mut containers,
            &mut functions,
            &mut types,
        );
    }
    let mut carriable: Vec<&'static str> = Vec::with_capacity(effects.len());
    for function in &functions {
        for &effect in &function.effects {
            if let Err(at) = carriable.binary_search(&effect) {
                carriable.insert(at, effect);
            }
        }
    }
    Table {
        effects,
        scalars,
        containers,
        functions,
        types,
        carriable,
    }
}

fn close(
    row: Open,
    scalars: &mut Vec<Scalar>,
    containers: &mut Vec<Container>,
    functions: &mut Vec<Function>,
    types: &mut Vec<Type>,
) {
    match row {
        Open::Effects => {}
        Open::Scalar(row) => {
            let (name, line, spellings) = row.finish(false);
            for (at, written) in spellings.iter().enumerate() {
                if *written == name || spellings[..at].contains(written) {
                    defect(line, format_args!("`{written}` names one built-in type"));
                }
            }
            for written in [&name].into_iter().chain(&spellings) {
                written_once(line, written, scalars, containers);
            }
            scalars.push(Scalar {
                name,
                line,
                spellings,
            });
        }
        Open::Container(row) => {
            let (name, line, params) = row.finish(true);
            written_once(line, &name, scalars, containers);
            containers.push(Container { name, line, params });
        }
        Open::Function(row) => functions.push(row.finish()),
        Open::Type(row) => types.push(row.finish()),
    }
}

fn written_once(line: u32, name: &str, scalars: &[Scalar], containers: &[Container]) {
    let mut known = scalars
        .iter()
        .flat_map(|scalar| [&scalar.name].into_iter().chain(&scalar.spellings))
        .chain(containers.iter().map(|container| &container.name));
    if known.any(|known| known == name) {
        defect(line, format_args!("`{name}` names one built-in type"));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NamedKey {
    Name,
    Spellings,
    Params,
}

keyed!(NamedKey, formatter {
    Name = "name",
    Spellings = "spellings",
    Params = "params",
});

/// A `[[scalar]]` or `[[container]]` row being read: a name and one list.
struct Named {
    line: u32,
    list_key: NamedKey,
    seen: Vec<NamedKey>,
    name: Option<Cow<'static, str>>,
    list: Vec<Cow<'static, str>>,
}

impl Named {
    fn new(line: u32, list_key: NamedKey) -> Self {
        Self {
            line,
            list_key,
            seen: Vec::new(),
            name: None,
            list: Vec::new(),
        }
    }

    fn entry(&mut self, number: u32, entry: EntryLine<'static>) {
        let key = NamedKey::keyed(&[&*entry.key])
            .filter(|key| *key == NamedKey::Name || *key == self.list_key)
            .unwrap_or_else(|| defect(number, format_args!("this row has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        if key == NamedKey::Name {
            self.name = Some(read(entry.string()));
        } else {
            self.list = strings(entry);
        }
    }

    fn finish(self, list_needed: bool) -> (Cow<'static, str>, u32, Vec<Cow<'static, str>>) {
        let line = self.line;
        let name = self
            .name
            .unwrap_or_else(|| defect(line, format_args!("this row needs `name`")));
        if list_needed && self.list.is_empty() {
            refused(
                line,
                &name,
                format_args!("a container takes `{}`", self.list_key),
            );
        }
        (name, line, self.list)
    }
}

/// An `[effects]` entry: the effect's dotted path as its key, and an inline table of its facts.
fn standard_effect(number: u32, entry: EntryLine<'static>, read_so_far: &[Effect]) -> Effect {
    let path = match entry.key {
        Cow::Borrowed(path) => path,
        Cow::Owned(_) => defect(
            number,
            format_args!("an effect path is written without escapes"),
        ),
    };
    if read_so_far.iter().any(|known| known.path == path) {
        defect(number, format_args!("`{path}` is written twice"));
    }
    let Value::Inline(facts) = read(entry.value()).value else {
        defect(number, format_args!("`{path}` is an inline table"));
    };
    let mut seen = Vec::new();
    let mut target = None;
    let mut full_authority = false;
    for fact in facts {
        let key = EffectKey::keyed(&[fact.key.as_str()])
            .unwrap_or_else(|| defect(number, format_args!("an effect has no `{}`", fact.key)));
        if seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        seen.push(key);
        match (key, fact.value) {
            (EffectKey::Target, Value::Str(word)) => {
                target = Some(Target::keyed(&[word.as_str()]).unwrap_or_else(|| {
                    defect(number, format_args!("`{word}` is no grant target"))
                }));
            }
            (EffectKey::FullAuthority, Value::Bool(set)) => full_authority = set,
            (EffectKey::Target, _) => defect(number, format_args!("`target` is a string")),
            (EffectKey::FullAuthority, _) => {
                defect(number, format_args!("`full-authority` is a boolean"))
            }
        }
    }
    let target = target.unwrap_or_else(|| defect(number, format_args!("`{path}` needs `target`")));
    Effect {
        path,
        target,
        full_authority,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EffectKey {
    Target,
    FullAuthority,
}

keyed!(EffectKey, formatter {
    Target = "target",
    FullAuthority = "full-authority",
});

#[derive(Default)]
struct WrittenType {
    line: u32,
    seen: Vec<TypeKey>,
    module: Option<&'static str>,
    declaration: Option<Cow<'static, str>>,
    keeps: Vec<Cow<'static, str>>,
    affine: bool,
    prelude: bool,
    docs: Option<Cow<'static, str>>,
}

impl WrittenType {
    fn new(line: u32) -> Self {
        Self {
            line,
            ..Self::default()
        }
    }

    fn entry(&mut self, number: u32, entry: EntryLine<'static>) {
        let key = TypeKey::keyed(&[&*entry.key])
            .unwrap_or_else(|| defect(number, format_args!("a type has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        match key {
            TypeKey::Module => self.module = Some(standard_module(number, &read(entry.string()))),
            TypeKey::Declaration => self.declaration = Some(read(entry.string())),
            TypeKey::Keeps => self.keeps = strings(entry),
            TypeKey::Affine => self.affine = read(entry.boolean()),
            TypeKey::Prelude => self.prelude = read(entry.boolean()),
            TypeKey::Docs => self.docs = Some(read(entry.string())),
        }
    }

    fn finish(self) -> Type {
        let line = self.line;
        Type {
            module: self.module,
            line,
            declaration: self
                .declaration
                .unwrap_or_else(|| defect(line, format_args!("a type needs `declaration`"))),
            keeps: self.keeps,
            affine: self.affine,
            prelude: self.prelude,
            docs: self
                .docs
                .unwrap_or_else(|| defect(line, format_args!("a type needs `docs`"))),
        }
    }
}

fn standard_module(line: u32, name: &str) -> &'static str {
    STD_MODULE_NAMES
        .iter()
        .copied()
        .find(|known| *known == name)
        .unwrap_or_else(|| defect(line, format_args!("`{name}` is no standard module")))
}

#[derive(Default)]
struct Written {
    line: u32,
    seen: Vec<Key>,
    name: Option<Cow<'static, str>>,
    module: Option<&'static str>,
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

impl Written {
    fn new(line: u32) -> Self {
        Self {
            line,
            ..Self::default()
        }
    }

    fn entry(&mut self, number: u32, entry: EntryLine<'static>, effects: &[Effect]) {
        let key = Key::keyed(&[&*entry.key])
            .unwrap_or_else(|| defect(number, format_args!("a function has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        match key {
            Key::Name => self.name = Some(read(entry.string())),
            Key::Module => self.module = Some(standard_module(number, &read(entry.string()))),
            Key::Generics => self.generics = strings(entry),
            Key::Params => self.params = strings(entry),
            Key::Result => self.result = Some(read(entry.string())),
            Key::Uses => read(entry.strings(|_, path| {
                self.effects
                    .push(effects.iter().find(|known| known.path == path).map_or_else(
                        || defect(number, format_args!("`{path}` is no standard effect")),
                        |known| known.path,
                    ));
            })),
            Key::Behavior => read(entry.strings(|_, facet| {
                let slot = match &*facet {
                    "state" => &mut self.behavior.state,
                    "suspend" => &mut self.behavior.suspend,
                    "nondeterministic" => &mut self.behavior.nondeterministic,
                    "terminate" => &mut self.behavior.terminate,
                    "nonportable" => &mut self.behavior.nonportable,
                    other => defect(number, format_args!("`{other}` is no behavior")),
                };
                *slot = true;
            })),
            Key::Cleanup => self.cleanup = strings(entry),
            Key::NormalCleanup => self.normal_cleanup = strings(entry),
            Key::Allocates => self.allocates = read(entry.boolean()),
            Key::WrapperOnly => self.wrapper_only = read(entry.boolean()),
            Key::Implementation => self.implementation = Some(read(entry.string())),
        }
    }

    fn finish(self) -> Function {
        let line = self.line;
        let Some(name) = self.name else {
            defect(line, format_args!("a function needs `name`"));
        };
        let Some(result) = self.result else {
            refused(line, &name, format_args!("a function needs `result`"));
        };
        let Some(key) = self.implementation else {
            refused(
                line,
                &name,
                format_args!("a function needs `implementation`"),
            );
        };
        let kind = implementation(&key)
            .unwrap_or_else(|| refused(line, &name, format_args!("`{key}` is no implementation")));
        let passing = |param: &str| match param.split_once(' ') {
            Some(("inout", _)) => (true, false),
            Some(("read", _)) => (false, true),
            _ => (false, false),
        };
        let (first_inout, first_read) = self
            .params
            .first()
            .map_or((false, false), |first| passing(first));
        if self
            .params
            .iter()
            .skip(1)
            .any(|param| passing(param) != (false, false))
        {
            refused(
                line,
                &name,
                format_args!("only the first parameter is passed `inout` or `read`"),
            );
        }
        Function {
            name,
            module: self.module,
            line,
            generics: self.generics,
            params: self.params,
            result,
            first_inout,
            first_read,
            effects: self.effects,
            behavior: self.behavior,
            cleanup: self.cleanup,
            normal_cleanup: self.normal_cleanup,
            allocates: self.allocates,
            wrapper_only: self.wrapper_only,
            kind,
        }
    }
}
