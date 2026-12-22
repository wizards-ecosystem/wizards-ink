use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use crate::builtin::{Builtin, implementation};
use crate::toml::{EntryLine, Line, Syntax, Value, read_line};

pub const PATH: &str = "crates/wizir/src/language.toml";
const SOURCE: &str = include_str!("language.toml");

/// The root of the standard modules, which an import names before a host module.
pub const STD: &str = "std";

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

impl Function {
    /// Whether a program can write its name and call it.
    pub fn nameable(&self) -> bool {
        !self.wrapper_only && !self.name.starts_with('%')
    }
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

/// A built-in scalar type: its name, the other names it is written by (`Int64` is `Int`), and the
/// class it crosses a native binding as, if it crosses one.
#[derive(Debug)]
pub struct Scalar {
    pub name: Cow<'static, str>,
    pub line: u32,
    pub spellings: Vec<Cow<'static, str>>,
    pub foreign: Option<ForeignClass>,
}

/// How a scalar crosses a native binding.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ForeignClass {
    Integer,
    Float,
}

keyed!(ForeignClass, formatter {
    Integer = "integer",
    Float = "float",
});

/// The closed vocabularies of a foreign declaration's clauses.
#[derive(Debug)]
pub struct Foreign {
    /// The clauses a binding's header takes.
    pub header: Vec<Cow<'static, str>>,
    /// The clauses a binding function takes, one each.
    pub function: Vec<Cow<'static, str>>,
    pub abi: Vec<Cow<'static, str>>,
    pub trust: Vec<Cow<'static, str>>,
    pub affinity: Vec<Cow<'static, str>>,
    pub returns: Vec<Cow<'static, str>>,
    pub reentrancy: Vec<Cow<'static, str>>,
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
        self.nominal_with_opacity().0
    }

    pub(crate) fn nominal_with_opacity(&self) -> (Nominal<'_>, bool) {
        let refuse =
            |what: &str| -> ! { defect(self.line, format_args!("`{}`: {what}", self.declaration)) };
        let Some((head, body)) = self.declaration.split_once('{') else {
            refuse("a type declaration has a body")
        };
        let mut words = head.split_whitespace();
        let first = words.next();
        let opaque = first == Some("opaque");
        let kind = if opaque { words.next() } else { first };
        let name = words
            .next()
            .map(|word| word.split_once('<').map_or(word, |(name, _)| name))
            .filter(|name| is_word(name))
            .unwrap_or_else(|| refuse("a type has a name"));
        let nominal = match kind {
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
        };
        (nominal, opaque)
    }
}

fn is_word_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

fn is_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_word_character)
}

struct Table {
    modules: Vec<&'static str>,
    effects: Vec<Effect>,
    foreign: Foreign,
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

/// The standard library's host modules, in the order `std` lists them.
pub fn host_modules() -> &'static [&'static str] {
    &table().modules
}

/// How many modules precede a program's own: `std`, then each host module.
pub fn std_modules() -> usize {
    1 + host_modules().len()
}

/// A standard module's place among the modules: `std` first, then each host module in order.
pub fn std_module(name: &str) -> Option<usize> {
    if name == STD {
        return Some(0);
    }
    Some(1 + host_modules().iter().position(|known| *known == name)?)
}

/// The closed vocabularies of a foreign declaration's clauses.
pub fn foreign() -> &'static Foreign {
    &table().foreign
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

/// The built-in function a world's `BuiltinId` names, not one a program's own table numbers.
pub fn function(id: crate::ids::BuiltinId) -> &'static Function {
    &functions()[id.0 as usize]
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
    Modules,
    Effects,
    Foreign(WrittenForeign),
    Scalar(Named),
    Container(Named),
    Function(Written),
    Type(WrittenType),
}

/// What the rows read so far hold, which later rows name.
#[derive(Default)]
struct Read {
    tables: Vec<&'static str>,
    modules: Vec<&'static str>,
    effects: Vec<Effect>,
    foreign: Option<Foreign>,
    scalars: Vec<Scalar>,
    containers: Vec<Container>,
    functions: Vec<Function>,
    types: Vec<Type>,
}

impl Read {
    /// A table written once, by its header.
    fn once(&mut self, number: u32, name: &'static str) {
        if self.tables.contains(&name) {
            defect(number, format_args!("`{name}` is written twice"));
        }
        self.tables.push(name);
    }

    fn close(&mut self, row: Open) {
        match row {
            Open::Modules | Open::Effects => {}
            Open::Foreign(row) => self.foreign = Some(row.finish()),
            Open::Scalar(row) => {
                let row = row.finish(false);
                for (at, written) in row.list.iter().enumerate() {
                    if *written == row.name || row.list[..at].contains(written) {
                        defect(
                            row.line,
                            format_args!("`{written}` names one built-in type"),
                        );
                    }
                }
                for written in [&row.name].into_iter().chain(&row.list) {
                    self.written_once(row.line, written);
                }
                self.scalars.push(Scalar {
                    name: row.name,
                    line: row.line,
                    spellings: row.list,
                    foreign: row.foreign,
                });
            }
            Open::Container(row) => {
                let row = row.finish(true);
                self.written_once(row.line, &row.name);
                self.containers.push(Container {
                    name: row.name,
                    line: row.line,
                    params: row.list,
                });
            }
            Open::Function(row) => self.functions.push(row.finish()),
            Open::Type(row) => self.types.push(row.finish()),
        }
    }

    fn written_once(&self, line: u32, name: &str) {
        let mut known = self
            .scalars
            .iter()
            .flat_map(|scalar| [&scalar.name].into_iter().chain(&scalar.spellings))
            .chain(self.containers.iter().map(|container| &container.name));
        if known.any(|known| known == name) {
            defect(line, format_args!("`{name}` names one built-in type"));
        }
    }

    /// A `[modules]` entry: a host module's name as its key, and an inline table of its facts,
    /// which holds none yet.
    fn module(&mut self, number: u32, entry: EntryLine<'static>) {
        let name = static_key(number, entry.key.clone());
        if name == STD || self.modules.contains(&name) {
            defect(number, format_args!("`{name}` is written twice"));
        }
        match read(entry.value()).value {
            Value::Inline(facts) => {
                if let Some(fact) = facts.first() {
                    defect(number, format_args!("a module has no `{}`", fact.key));
                }
            }
            _ => defect(number, format_args!("`{name}` is an inline table")),
        }
        self.modules.push(name);
    }
}

/// A key the toolchain's own text writes without escapes, so it borrows that text.
fn static_key(number: u32, key: Cow<'static, str>) -> &'static str {
    match key {
        Cow::Borrowed(key) => key,
        Cow::Owned(key) => defect(number, format_args!("`{key}` is written without escapes")),
    }
}

fn read_table() -> Table {
    let mut read_so_far = Read::default();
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
                    (false, "modules") => {
                        read_so_far.once(number, "modules");
                        Open::Modules
                    }
                    (false, "effects") => {
                        read_so_far.once(number, "effects");
                        Open::Effects
                    }
                    (false, "foreign") => {
                        read_so_far.once(number, "foreign");
                        Open::Foreign(WrittenForeign::new(number))
                    }
                    (true, "scalar") => Open::Scalar(Named::new(number, &SCALAR_KEYS)),
                    (true, "container") => Open::Container(Named::new(number, &CONTAINER_KEYS)),
                    (true, "function") => Open::Function(Written::new(number)),
                    (true, "type") => Open::Type(WrittenType::new(number)),
                    _ => defect(number, format_args!("`{name}` is no table of the language")),
                };
                if let Some(row) = open.replace(next) {
                    read_so_far.close(row);
                }
            }
            Line::Entry(entry) => match open.as_mut() {
                Some(Open::Modules) => read_so_far.module(number, entry),
                Some(Open::Effects) => {
                    let effect = standard_effect(number, entry, &read_so_far.effects);
                    read_so_far.effects.push(effect);
                }
                Some(Open::Foreign(row)) => row.entry(number, entry),
                Some(Open::Scalar(row) | Open::Container(row)) => row.entry(number, entry),
                Some(Open::Function(row)) => {
                    row.entry(number, entry, &read_so_far.effects, &read_so_far.modules);
                }
                Some(Open::Type(row)) => row.entry(number, entry, &read_so_far.modules),
                None => defect(number, format_args!("`{}` is outside a table", entry.key)),
            },
        }
    }
    if let Some(row) = open {
        read_so_far.close(row);
    }
    let Read {
        modules,
        effects,
        foreign,
        scalars,
        containers,
        functions,
        types,
        ..
    } = read_so_far;
    let foreign =
        foreign.unwrap_or_else(|| defect(1, format_args!("the language needs `foreign`")));
    let mut carriable: Vec<&'static str> = Vec::with_capacity(effects.len());
    for function in &functions {
        for &effect in &function.effects {
            if let Err(at) = carriable.binary_search(&effect) {
                carriable.insert(at, effect);
            }
        }
    }
    Table {
        modules,
        effects,
        foreign,
        scalars,
        containers,
        functions,
        types,
        carriable,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NamedKey {
    Name,
    Spellings,
    Params,
    Foreign,
}

keyed!(NamedKey, formatter {
    Name = "name",
    Spellings = "spellings",
    Params = "params",
    Foreign = "foreign",
});

const SCALAR_KEYS: [NamedKey; 3] = [NamedKey::Name, NamedKey::Spellings, NamedKey::Foreign];
const CONTAINER_KEYS: [NamedKey; 2] = [NamedKey::Name, NamedKey::Params];

/// A `[[scalar]]` or `[[container]]` row being read: a name, one list, and a scalar's foreign class.
struct Named {
    line: u32,
    keys: &'static [NamedKey],
    seen: Vec<NamedKey>,
    name: Option<Cow<'static, str>>,
    list: Vec<Cow<'static, str>>,
    foreign: Option<ForeignClass>,
}

struct NamedRow {
    name: Cow<'static, str>,
    line: u32,
    list: Vec<Cow<'static, str>>,
    foreign: Option<ForeignClass>,
}

impl Named {
    fn new(line: u32, keys: &'static [NamedKey]) -> Self {
        Self {
            line,
            keys,
            seen: Vec::new(),
            name: None,
            list: Vec::new(),
            foreign: None,
        }
    }

    fn entry(&mut self, number: u32, entry: EntryLine<'static>) {
        let key = NamedKey::keyed(&[&*entry.key])
            .filter(|key| self.keys.contains(key))
            .unwrap_or_else(|| defect(number, format_args!("this row has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        match key {
            NamedKey::Name => self.name = Some(read(entry.string())),
            NamedKey::Spellings | NamedKey::Params => self.list = strings(entry),
            NamedKey::Foreign => {
                let word = read(entry.string());
                self.foreign = Some(ForeignClass::keyed(&[&*word]).unwrap_or_else(|| {
                    defect(number, format_args!("`{word}` is no foreign class"))
                }));
            }
        }
    }

    fn finish(self, list_needed: bool) -> NamedRow {
        let line = self.line;
        let name = self
            .name
            .unwrap_or_else(|| defect(line, format_args!("this row needs `name`")));
        if list_needed && self.list.is_empty() {
            refused(line, &name, format_args!("a container takes `params`"));
        }
        NamedRow {
            name,
            line,
            list: self.list,
            foreign: self.foreign,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ForeignKey {
    Header,
    Function,
    Abi,
    Trust,
    Affinity,
    Returns,
    Reentrancy,
}

keyed!(ForeignKey, formatter {
    Header = "header",
    Function = "function",
    Abi = "abi",
    Trust = "trust",
    Affinity = "affinity",
    Returns = "returns",
    Reentrancy = "reentrancy",
});

impl ForeignKey {
    const ALL: [Self; 7] = [
        Self::Header,
        Self::Function,
        Self::Abi,
        Self::Trust,
        Self::Affinity,
        Self::Returns,
        Self::Reentrancy,
    ];
}

/// The `[foreign]` table being read: one list of words per vocabulary.
struct WrittenForeign {
    line: u32,
    words: Vec<(ForeignKey, Vec<Cow<'static, str>>)>,
}

impl WrittenForeign {
    fn new(line: u32) -> Self {
        Self {
            line,
            words: Vec::new(),
        }
    }

    fn entry(&mut self, number: u32, entry: EntryLine<'static>) {
        let key = ForeignKey::keyed(&[&*entry.key])
            .unwrap_or_else(|| defect(number, format_args!("`foreign` has no `{}`", entry.key)));
        if self.words.iter().any(|(known, _)| *known == key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        let words = strings(entry);
        for (at, word) in words.iter().enumerate() {
            if words[..at].contains(word) {
                defect(number, format_args!("`{word}` is written twice"));
            }
        }
        self.words.push((key, words));
    }

    fn finish(mut self) -> Foreign {
        let line = self.line;
        let mut take = |wanted: ForeignKey| {
            let at = self
                .words
                .iter()
                .position(|(key, _)| *key == wanted)
                .unwrap_or_else(|| defect(line, format_args!("`foreign` needs `{wanted}`")));
            self.words.swap_remove(at).1
        };
        let [header, function, abi, trust, affinity, returns, reentrancy] =
            ForeignKey::ALL.map(&mut take);
        Foreign {
            header,
            function,
            abi,
            trust,
            affinity,
            returns,
            reentrancy,
        }
    }
}

/// An `[effects]` entry: the effect's dotted path as its key, and an inline table of its facts.
fn standard_effect(number: u32, entry: EntryLine<'static>, read_so_far: &[Effect]) -> Effect {
    let path = static_key(number, entry.key.clone());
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

    fn entry(&mut self, number: u32, entry: EntryLine<'static>, modules: &[&'static str]) {
        let key = TypeKey::keyed(&[&*entry.key])
            .unwrap_or_else(|| defect(number, format_args!("a type has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        match key {
            TypeKey::Module => {
                self.module = Some(standard_module(number, &read(entry.string()), modules));
            }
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

fn standard_module(line: u32, name: &str, modules: &[&'static str]) -> &'static str {
    modules
        .iter()
        .copied()
        .find(|known| *known == name)
        .unwrap_or_else(|| defect(line, format_args!("`{name}` is no host module")))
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

    fn entry(
        &mut self,
        number: u32,
        entry: EntryLine<'static>,
        effects: &[Effect],
        modules: &[&'static str],
    ) {
        let key = Key::keyed(&[&*entry.key])
            .unwrap_or_else(|| defect(number, format_args!("a function has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        match key {
            Key::Name => self.name = Some(read(entry.string())),
            Key::Module => {
                self.module = Some(standard_module(number, &read(entry.string()), modules));
            }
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
