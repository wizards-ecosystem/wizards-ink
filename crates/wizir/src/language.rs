use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use crate::builtin::{Builtin, implementation};
use crate::prelude::STD_MODULE_NAMES;
use crate::toml::{EntryLine, Line, Syntax, read_line};

pub const PATH: &str = "crates/wizir/src/language.toml";
const SOURCE: &str = include_str!("language.toml");

/// The effect of reaching the host without a capability.
pub const AMBIENT: &str = "ambient";

/// Every effect the standard library declares, so a program that imports nothing sees the whole forest.
pub const STD_EFFECTS: &[&str] = &[
    AMBIENT,
    "env",
    "fs.read",
    "fs.write",
    "io",
    "net.connect",
    "net.listen",
    "proc",
    "process",
    "random",
    "secrets",
    "time",
];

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

struct Table {
    functions: Vec<Function>,
    carriable: Vec<&'static str>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(read_table)
}

/// Every built-in function, in the order of the embedded source, which is the order of their ids.
pub fn functions() -> &'static [Function] {
    &table().functions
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

fn read_table() -> Table {
    let mut functions = Vec::new();
    let mut carriable: Vec<&'static str> = Vec::with_capacity(STD_EFFECTS.len());
    let mut open: Option<Written> = None;
    for (offset, raw) in SOURCE.split('\n').enumerate() {
        let number = u32::try_from(offset + 1).unwrap_or(u32::MAX);
        match read(read_line(raw, number)) {
            Line::Blank => {}
            Line::Header {
                name, array, rest, ..
            } => {
                read(rest);
                if !array || name != "function" {
                    defect(number, format_args!("`{name}` is no table of the language"));
                }
                if let Some(row) = open.take() {
                    functions.push(row.finish());
                }
                open = Some(Written::new(number));
            }
            Line::Entry(entry) => {
                let Some(row) = open.as_mut() else {
                    defect(number, format_args!("`{}` is outside a table", entry.key));
                };
                row.entry(number, entry);
            }
        }
    }
    functions.extend(open.map(Written::finish));
    for function in &functions {
        for &effect in &function.effects {
            if let Err(at) = carriable.binary_search(&effect) {
                carriable.insert(at, effect);
            }
        }
    }
    Table {
        functions,
        carriable,
    }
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

    fn entry(&mut self, number: u32, entry: EntryLine<'static>) {
        let key = Key::keyed(&[&*entry.key])
            .unwrap_or_else(|| defect(number, format_args!("a function has no `{}`", entry.key)));
        if self.seen.contains(&key) {
            defect(number, format_args!("`{key}` is written twice"));
        }
        self.seen.push(key);
        match key {
            Key::Name => self.name = Some(read(entry.string())),
            Key::Module => {
                let name = read(entry.string());
                self.module = Some(
                    STD_MODULE_NAMES
                        .iter()
                        .copied()
                        .find(|known| *known == name)
                        .unwrap_or_else(|| {
                            defect(number, format_args!("`{name}` is no standard module"))
                        }),
                );
            }
            Key::Generics => self.generics = strings(entry),
            Key::Params => self.params = strings(entry),
            Key::Result => self.result = Some(read(entry.string())),
            Key::Uses => read(entry.strings(|_, path| {
                self.effects.push(
                    STD_EFFECTS
                        .iter()
                        .copied()
                        .find(|known| *known == path)
                        .unwrap_or_else(|| {
                            defect(number, format_args!("`{path}` is no standard effect"))
                        }),
                );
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
