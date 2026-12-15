use std::borrow::Cow;
use std::fmt::{self, Write as _};
use std::path::Path;
use std::{env, fs};

#[path = "../../../crates/wizir/src/toml.rs"]
#[expect(
    dead_code,
    unreachable_pub,
    reason = "the instruction rows hold strings alone, so the build reads part of the crate's line reader"
)]
mod toml;

use toml::{EntryLine, Line, Syntax, read_line};

const PATH: &str = "crates/wizir/src/instructions.toml";

/// Each operand kind's word and the Rust type that holds it.
const KINDS: [(&str, &str); 29] = [
    ("reg", "Reg"),
    ("reg?", "Option<Reg>"),
    ("int", "i64"),
    ("float", "f64"),
    ("bool", "bool"),
    ("count", "u32"),
    ("target", "u32"),
    ("variant", "u32"),
    ("string", "u32"),
    ("number", "u32"),
    ("spec", "u32"),
    ("path", "u32"),
    ("captures", "u32"),
    ("writebacks", "u32"),
    ("plan", "u32"),
    ("decomposition", "u32"),
    ("conformance", "u32"),
    ("fn", "FnId"),
    ("builtin", "BuiltinId"),
    ("struct", "StructId"),
    ("enum", "EnumId"),
    ("const", "ConstId"),
    ("body", "BodyId"),
    ("root", "Root"),
    ("place", "Place"),
    ("operand", "Operand"),
    ("callee", "Callee"),
    ("numeric", "Numeric"),
    ("class", "OwnershipClass"),
];

/// The kinds whose register a plain access names.
const ACCESSED: [&str; 4] = ["reg", "reg?", "place", "root"];

/// Each access's word and variant, and whether it takes a requirement.
const ACCESSES: [(&str, &str, bool); 7] = [
    ("read", "Read", true),
    ("inspect", "Inspect", false),
    ("take", "Take", true),
    ("update", "Update", true),
    ("drop", "Drop", false),
    ("write", "Write", false),
    ("clobber", "Clobber", false),
];

const NEEDS: [(&str, &str); 4] = [
    ("int", "Int"),
    ("float", "Float"),
    ("bool", "Bool"),
    ("boxed", "Boxed"),
];

/// Each result that names no operand, and its rule.
const FIXED: [(&str, &str); 9] = [
    ("none", "Nothing"),
    ("int", "Fixed(Base::Int)"),
    ("float", "Fixed(Base::Float)"),
    ("bool", "Fixed(Base::Bool)"),
    ("unit", "Fixed(Base::Unit)"),
    ("str", "Fixed(Base::Str)"),
    ("set", "Fixed(Base::Set)"),
    ("deque", "Fixed(Base::Deque)"),
    ("option", "Fixed(Base::Option)"),
];

struct Operand {
    name: String,
    kind: &'static str,
    ty: &'static str,
}

enum Effect {
    /// An operand's index and the access expression.
    Plain(usize, String),
    /// A derivation's method and its operands' indices.
    Derived(String, Vec<usize>),
}

/// The operands a result rule names, by index, and its `ResultRule` expression over their names.
struct Rule {
    operands: Vec<usize>,
    expression: String,
}

struct Row {
    line: u32,
    name: Option<String>,
    docs: Option<String>,
    operands: Option<Vec<Operand>>,
    effects: Option<Vec<(u32, String)>>,
    result: Option<(u32, String)>,
}

fn main() -> std::process::ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = root.join("crates/wizir/src/instructions.rs");
    let source = fs::read_to_string(root.join(PATH))
        .unwrap_or_else(|error| defect(0, format_args!("{error}")));
    let generated = generate(&read(&source));
    match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => {
            fs::write(output, generated).unwrap_or_else(|error| defect(0, format_args!("{error}")));
        }
        [flag] if flag == "--check" => {
            if fs::read_to_string(output)
                .is_ok_and(|current| current.replace("\r\n", "\n") == generated)
            {
                return std::process::ExitCode::SUCCESS;
            }
            eprintln!("instructions.rs is stale. Run cargo run --locked -p wizir-instructions.");
            return std::process::ExitCode::FAILURE;
        }
        _ => {
            eprintln!("usage: cargo run --locked -p wizir-instructions -- [--check]");
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}

fn defect(line: u32, message: fmt::Arguments<'_>) -> ! {
    panic!("{PATH}:{line}: {message}")
}

fn checked<T>(result: Result<T, Syntax>) -> T {
    result.unwrap_or_else(|syntax| {
        defect(
            syntax.pos.line,
            format_args!("{}: {}", syntax.pos.col, syntax.message),
        )
    })
}

fn strings(entry: EntryLine<'_>) -> Vec<String> {
    let mut values = Vec::new();
    checked(entry.strings(|_, value| values.push(value.into_owned())));
    values
}

struct Instruction {
    name: String,
    docs: Option<String>,
    operands: Vec<Operand>,
    effects: Vec<Effect>,
    result: Rule,
}

fn read(source: &str) -> Vec<Instruction> {
    let mut rows: Vec<Instruction> = Vec::new();
    let mut open: Option<Row> = None;
    for (offset, raw) in source.split('\n').enumerate() {
        let number = u32::try_from(offset + 1).unwrap_or(u32::MAX);
        match checked(read_line(raw, number)) {
            Line::Blank => {}
            Line::Header {
                name, array, rest, ..
            } => {
                checked(rest);
                if !array || name != "instruction" {
                    defect(
                        number,
                        format_args!("`{name}` is no table of the instructions"),
                    );
                }
                if let Some(row) = open.replace(Row {
                    line: number,
                    name: None,
                    docs: None,
                    operands: None,
                    effects: None,
                    result: None,
                }) {
                    rows.push(finish(row, &rows));
                }
            }
            Line::Entry(entry) => {
                let Some(row) = open.as_mut() else {
                    defect(number, format_args!("`{}` is outside a row", entry.key));
                };
                entry_of(row, number, entry);
            }
        }
    }
    if let Some(row) = open {
        rows.push(finish(row, &rows));
    }
    if rows.len() > 256 {
        defect(
            0,
            format_args!("an opcode is one byte, so there are at most 256 instructions"),
        );
    }
    rows
}

fn entry_of(row: &mut Row, number: u32, entry: EntryLine<'_>) {
    let key: Cow<'_, str> = entry.key.clone();
    match &*key {
        "name" if row.name.is_none() => row.name = Some(checked(entry.string()).into_owned()),
        "docs" if row.docs.is_none() => row.docs = Some(checked(entry.string()).into_owned()),
        "operands" if row.operands.is_none() => {
            let mut operands: Vec<Operand> = Vec::new();
            for written in strings(entry) {
                let Some((name, kind)) = split_once_only(&written, ": ") else {
                    defect(number, format_args!("`{written}` is `name: kind`"));
                };
                if !is_operand_name(name) || operands.iter().any(|known| known.name == name) {
                    defect(
                        number,
                        format_args!("`{name}` is an operand name written once"),
                    );
                }
                let Some(&(kind, ty)) = KINDS.iter().find(|(word, _)| *word == kind) else {
                    defect(number, format_args!("`{kind}` is no operand kind"));
                };
                operands.push(Operand {
                    name: name.to_string(),
                    kind,
                    ty,
                });
            }
            row.operands = Some(operands);
        }
        "effects" if row.effects.is_none() => {
            row.effects = Some(
                strings(entry)
                    .into_iter()
                    .map(|effect| (number, effect))
                    .collect(),
            );
        }
        "result" if row.result.is_none() => {
            row.result = Some((number, checked(entry.string()).into_owned()));
        }
        "name" | "docs" | "operands" | "effects" | "result" => {
            defect(number, format_args!("`{key}` is written twice"))
        }
        _ => defect(number, format_args!("an instruction has no `{key}`")),
    }
}

fn finish(row: Row, before: &[Instruction]) -> Instruction {
    let line = row.line;
    let name = row
        .name
        .unwrap_or_else(|| defect(line, format_args!("an instruction needs `name`")));
    let mut letters = name.chars();
    if !letters
        .next()
        .is_some_and(|first| first.is_ascii_uppercase())
        || !letters.all(|letter| letter.is_ascii_alphanumeric())
    {
        defect(line, format_args!("`{name}` is an instruction name"));
    }
    if before.iter().any(|known| known.name == name) {
        defect(line, format_args!("`{name}` is written twice"));
    }
    let operands = row
        .operands
        .unwrap_or_else(|| defect(line, format_args!("`{name}` needs `operands`")));
    let effects = row
        .effects
        .unwrap_or_else(|| defect(line, format_args!("`{name}` needs `effects`")))
        .into_iter()
        .map(|(number, written)| effect(number, &written, &operands))
        .collect();
    let (number, written) = row
        .result
        .unwrap_or_else(|| defect(line, format_args!("`{name}` needs `result`")));
    let result = rule(number, &name, &written, &operands);
    Instruction {
        name,
        docs: row.docs,
        operands,
        effects,
        result,
    }
}

/// The text around the one place the separator is written.
fn split_once_only<'text>(text: &'text str, separator: &str) -> Option<(&'text str, &'text str)> {
    let (before, after) = text.split_once(separator)?;
    (!after.contains(separator)).then_some((before, after))
}

/// `name(arguments)`: the name and the text between the parentheses.
fn call_of(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = split_once_only(text, "(")?;
    Some((name, rest.strip_suffix(')')?))
}

fn is_operand_name(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && letters
            .all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

/// `operand: access [need]`, or `derivation(operand, ...)`.
fn effect(number: u32, written: &str, operands: &[Operand]) -> Effect {
    let operand = |name: &str| {
        operands
            .iter()
            .position(|known| known.name == name)
            .unwrap_or_else(|| defect(number, format_args!("`{name}` is no operand of the row")))
    };
    if written.contains('(') {
        let Some((derivation, named)) = call_of(written) else {
            defect(number, format_args!("`{written}` ends with `)`"));
        };
        if derivation.is_empty()
            || !derivation
                .chars()
                .all(|letter| letter.is_ascii_lowercase() || letter == '-')
        {
            defect(number, format_args!("`{derivation}` is a derivation name"));
        }
        return Effect::Derived(
            derivation.replace('-', "_"),
            named.split(", ").map(operand).collect(),
        );
    }
    let Some((name, access)) = split_once_only(written, ": ") else {
        defect(
            number,
            format_args!("`{written}` is `operand: access` or `derivation(operands)`"),
        );
    };
    let at = operand(name);
    if !ACCESSED.contains(&operands[at].kind) {
        defect(
            number,
            format_args!("`{name}` names no register an access can name"),
        );
    }
    let mut words = access.split(' ');
    let word = words.next().unwrap_or_default();
    let Some(&(_, variant, needful)) = ACCESSES.iter().find(|(known, ..)| *known == word) else {
        defect(number, format_args!("`{word}` is no access"));
    };
    let need = match (words.next(), needful) {
        (None, true) => Some("Any"),
        (None, false) => None,
        (Some(need), true) => Some(NEEDS.iter().find(|(known, _)| *known == need).map_or_else(
            || defect(number, format_args!("`{need}` is no requirement")),
            |(_, variant)| *variant,
        )),
        (Some(_), false) => defect(number, format_args!("`{word}` takes no requirement")),
    };
    if let Some(extra) = words.next() {
        defect(number, format_args!("`{extra}` follows the access"));
    }
    Effect::Plain(
        at,
        need.map_or_else(
            || format!("Access::{variant}"),
            |need| format!("Access::{variant}(Need::{need})"),
        ),
    )
}

/// A fixed result, or `rule(operands)` over operands of the kinds the rule reads.
fn rule(number: u32, row: &str, written: &str, operands: &[Operand]) -> Rule {
    if let Some(&(_, expression)) = FIXED.iter().find(|(word, _)| *word == written) {
        return Rule {
            operands: Vec::new(),
            expression: format!("ResultRule::{expression}"),
        };
    }
    let Some((word, named)) = call_of(written) else {
        defect(
            number,
            format_args!("`{row}`'s result `{written}` is a fixed result or `rule(operands)`"),
        );
    };
    let at: Vec<usize> = named
        .split(", ")
        .map(|name| {
            operands
                .iter()
                .position(|known| known.name == name)
                .unwrap_or_else(|| {
                    defect(
                        number,
                        format_args!(
                            "`{row}`'s result names `{name}`, which is no operand of the row"
                        ),
                    )
                })
        })
        .collect();
    let kinds: Vec<&str> = at.iter().map(|&at| operands[at].kind).collect();
    let names: Vec<&str> = at.iter().map(|&at| operands[at].name.as_str()).collect();
    let expression = match (word, kinds.as_slice(), names.as_slice()) {
        ("domain", ["number"], [index]) => format!("Number({index})"),
        ("domain", ["numeric"], [numeric]) => format!("Fixed(Base::Number({numeric}.kind))"),
        ("operand", ["operand"], [source]) => format!("Operand({source})"),
        ("path", ["operand"], [source]) => format!("Path({source})"),
        ("store", ["place", "operand"], [target, source]) => format!("Store({target}, {source})"),
        ("function", ["fn"], [id]) => format!("Function({id})"),
        ("builtin", ["builtin"], [id]) => format!("Builtin({id})"),
        ("constructor", ["struct"], [id]) => format!("Constructor({id})"),
        ("variant", ["enum", "variant"], [id, variant]) => format!("Variant({id}, {variant})"),
        ("list", ["reg", "count"], [start, count]) => format!("List({start}, {count})"),
        ("tuple", ["reg", "count"], [start, count]) => format!("Tuple({start}, {count})"),
        ("map", ["reg", "count"], [start, pairs]) => format!("Map({start}, {pairs})"),
        ("closure", ["body"], [body]) => format!("Closure({body})"),
        ("dictionary", ["conformance", "reg", "count"], [conformance, start, count]) => {
            format!("Dictionary({conformance}, {start}, {count})")
        }
        ("element", ["reg", "path"], [tuple, path]) => format!("Element({tuple}, {path})"),
        ("item", ["operand"], [source]) => format!("Item({source})"),
        ("some", ["operand"], [source]) => format!("Some({source})"),
        ("task", ["reg"], [closure]) => format!("Task({closure})"),
        ("supervised", ["reg"], [closure]) => format!("Supervised({closure})"),
        ("fields", ["operand", "decomposition"], [source, declaration]) => {
            format!("Fields({source}, {declaration})")
        }
        ("returns", ["const"], [id]) => format!("Constant({id})"),
        ("returns", ["body"], [body]) => format!("Body({body})"),
        ("returns", ["callee"], [callee]) => format!("Call({callee})"),
        _ => defect(
            number,
            format_args!("`{row}`'s result `{written}` is no rule on operands of those kinds"),
        ),
    };
    Rule {
        operands: at,
        expression: format!("ResultRule::{expression}"),
    }
}

/// `Self::Name(...)`, binding the operands `used` answers true for and leaving the rest `_`.
fn pattern(out: &mut String, row: &Instruction, used: impl Fn(usize) -> bool) {
    let _ = write!(out, "            Self::{}", row.name);
    if !row.operands.is_empty() {
        let bound: Vec<&str> = row
            .operands
            .iter()
            .enumerate()
            .map(|(at, operand)| if used(at) { operand.name.as_str() } else { "_" })
            .collect();
        let _ = write!(out, "({})", bound.join(", "));
    }
}

fn generate(rows: &[Instruction]) -> String {
    let mut out = String::new();
    out.push_str("macro_rules! instructions {\n    ($callback:ident) => {\n        $callback! {\n");
    for (code, row) in rows.iter().enumerate() {
        if let Some(docs) = &row.docs {
            let _ = writeln!(out, "            #[doc = {docs:?}]");
        }
        let _ = write!(out, "            {code} {}", row.name);
        if !row.operands.is_empty() {
            let fields: Vec<String> = row
                .operands
                .iter()
                .map(|operand| format!("{}: {}", operand.name, operand.ty))
                .collect();
            let _ = write!(out, "({})", fields.join(", "));
        }
        out.push_str(",\n");
    }
    out.push_str("        }\n    };\n}\n\n");
    out.push_str(
        "impl Op {\n    \
         #[doc = \"The one definition of what the instruction does to registers, which every pass reads; its plan's are [`Effects::of_plan`].\"]\n    \
         #[expect(clippy::match_same_arms, reason = \"one arm per instruction row\")]\n    \
         pub fn effects(self, tables: Tables<'_>) -> Effects {\n        \
         let mut effects = Effects::default();\n        \
         match self {\n",
    );
    for row in rows {
        let used = |at: usize| {
            row.effects.iter().any(|effect| match effect {
                Effect::Plain(operand, _) => *operand == at,
                Effect::Derived(_, operands) => operands.contains(&at),
            })
        };
        pattern(&mut out, row, used);
        out.push_str(" => {\n");
        for effect in &row.effects {
            match effect {
                Effect::Plain(at, access) => {
                    let operand = &row.operands[*at];
                    let name = &operand.name;
                    let _ = match operand.kind {
                        "reg?" => writeln!(
                            out,
                            "                if let Some(reg) = {name} {{\n                    effects.add(reg, {access});\n                }}"
                        ),
                        "place" => {
                            writeln!(out, "                effects.root({name}.root, {access});")
                        }
                        "root" => writeln!(out, "                effects.root({name}, {access});"),
                        _ => writeln!(out, "                effects.add({name}, {access});"),
                    };
                }
                Effect::Derived(method, operands) => {
                    let named: Vec<&str> = operands
                        .iter()
                        .map(|&at| row.operands[at].name.as_str())
                        .collect();
                    let _ = writeln!(
                        out,
                        "                effects.{method}(tables, {});",
                        named.join(", ")
                    );
                }
            }
        }
        out.push_str("            }\n");
    }
    out.push_str(
        "        }\n        effects\n    }\n\n    \
         #[doc = \"Where the instruction's result type comes from, as its row's `result` states it.\"]\n    \
         #[expect(clippy::match_same_arms, reason = \"one arm per instruction row\")]\n    \
         pub fn result_rule(self) -> ResultRule {\n        \
         match self {\n",
    );
    for row in rows {
        pattern(&mut out, row, |at| row.result.operands.contains(&at));
        let _ = writeln!(out, " => {},", row.result.expression);
    }
    out.push_str("        }\n    }\n}\n");
    out
}
