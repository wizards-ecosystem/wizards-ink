//! The JSON codec of every struct and enum a module that imports `std.json` declares ([ADR-0159]):
//! a `conform` block generated as Wizzy source and lowered after the written items.

use crate::ast::{Derived, ForeignCall, GenericParam, Item, Module, Name, Param, Variant};
use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use crate::diagnostics::Diagnostic;
use crate::foreign::contract::param_name;
use crate::level::Level;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::hidden;
use crate::syntax::word::Word;

use super::Lowerer;

mod components;
mod natives;

/// Each block of generated text, by its range in that text, and the declaration it was written for.
type Blocks = Vec<(usize, usize, Span)>;

struct Writer<'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    text: String,
    capacity: u64,
    calls: Vec<(usize, usize, ForeignCall)>,
}

impl Writer<'_, '_> {
    fn put(&mut self, text: &str) -> Result<(), CompilerError> {
        self.meter
            .append_text(&mut self.text, &mut self.capacity, text)
    }

    fn line(&mut self, indent: usize, text: &str) -> Result<(), CompilerError> {
        for _ in 0..indent {
            self.put("    ")?;
        }
        self.put(text)?;
        self.put("\n")
    }

    /// A line `before call`, where `call` is a foreign primitive call reaching `reach`, recorded where it is written.
    fn call_line(
        &mut self,
        indent: usize,
        before: &str,
        call: &str,
        reach: ForeignCall,
    ) -> Result<(), CompilerError> {
        for _ in 0..indent {
            self.put("    ")?;
        }
        self.put(before)?;
        let start = self.text.len();
        self.put(call)?;
        self.meter.work(1)?;
        self.calls.push((start, self.text.len(), reach));
        self.put("\n")
    }

    fn format(&self, args: std::fmt::Arguments<'_>) -> Result<String, CompilerError> {
        self.meter.format_text(args)
    }

    fn format_line(
        &mut self,
        indent: usize,
        args: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let text = self.format(args)?;
        self.line(indent, &text)
    }

    fn comma_separated<I>(
        &self,
        items: impl Iterator<Item = I>,
        part: impl Fn(&str, I) -> Result<String, CompilerError>,
    ) -> Result<String, CompilerError> {
        let mut text = String::new();
        let mut capacity = 0;
        for (index, item) in items.enumerate() {
            self.meter.work(1)?;
            let joint = if index == 0 { "" } else { ", " };
            let part = part(joint, item)?;
            self.meter.append_text(&mut text, &mut capacity, &part)?;
        }
        Ok(text)
    }

    /// `Name<A, B>`: the type applied to its own parameters.
    fn applied(&self, shape: &Shape) -> Result<String, CompilerError> {
        let mut text = String::new();
        let mut capacity = 0;
        self.meter
            .append_text(&mut text, &mut capacity, shape.name.as_str())?;
        let generics = &shape.generics;
        for (index, generic) in generics.iter().enumerate() {
            self.meter.work(1)?;
            let joint = if index == 0 { "<" } else { ", " };
            self.meter.append_text(&mut text, &mut capacity, joint)?;
            self.meter
                .append_text(&mut text, &mut capacity, generic.as_str())?;
        }
        if !generics.is_empty() {
            self.meter.append_text(&mut text, &mut capacity, ">")?;
        }
        Ok(text)
    }

    // Bodies reach `std.json` only through dot calls on its own types, so they need no import.
    fn open_encode(&mut self, applied: &str) -> Result<(), CompilerError> {
        self.format_line(0, format_args!("conform {applied} to json.Json {{"))?;
        self.format_line(
            1,
            format_args!("fn encode(value: {applied}, out: inout json.Writer) {{"),
        )
    }

    fn open_decode(&mut self, applied: &str) -> Result<(), CompilerError> {
        self.line(1, "}")?;
        self.put("\n")?;
        self.format_line(
            1,
            format_args!(
                "fn decode(document: json.Value, at: json.Path) -> Result<{applied}, json.Error> {{"
            ),
        )
    }

    fn finish_codec(&mut self, applied: &str) -> Result<(), CompilerError> {
        self.line(1, "}")?;
        self.put("\n")?;
        self.format_line(
            1,
            format_args!("fn absent(at: json.Path) -> Result<{applied}, json.Error> {{"),
        )?;
        self.line(2, "at.missing()")?;
        self.line(1, "}")?;
        self.put("\n")?;
        self.line(1, "fn emits_null() -> Bool {")?;
        self.line(2, "false")?;
        self.line(1, "}")?;
        self.line(0, "}")?;
        self.put("\n")
    }

    fn struct_codec(&mut self, shape: &Shape, fields: &[Field]) -> Result<(), CompilerError> {
        let applied = self.applied(shape)?;
        self.open_encode(&applied)?;
        self.line(2, "out.open_object()")?;
        for field in fields {
            self.meter.work(1)?;
            let key = self.quoted(&field.key)?;
            self.format_line(2, format_args!("out.member({key}, value.{})", field.name))?;
        }
        self.line(2, "out.close_object()")?;
        self.open_decode(&applied)?;
        let wanted = self.quoted(shape.name.as_str())?;
        self.format_line(
            2,
            format_args!("let fields = try document.fields(at, {wanted})"),
        )?;
        let reads = self.labeled_reads(fields)?;
        self.format_line(2, format_args!("fields.done({}({reads}))", shape.name))?;
        self.finish_codec(&applied)
    }

    fn enum_codec(&mut self, shape: &Shape, variants: &[Case]) -> Result<(), CompilerError> {
        let applied = self.applied(shape)?;
        let enum_name = &shape.name;
        self.open_encode(&applied)?;
        if !variants.is_empty() {
            self.line(2, "match value {")?;
            for variant in variants {
                self.meter.work(1)?;
                let name = &variant.name;
                let binders = self.binders(variant)?;
                self.format_line(3, format_args!("{enum_name}.{name}{binders} => {{"))?;
                let tag = self.quoted(name.as_str())?;
                self.format_line(4, format_args!("out.open_variant({tag})"))?;
                self.encode_payload(variant)?;
                self.line(4, "out.close_object()")?;
                self.line(3, "}")?;
            }
            self.line(2, "}")?;
        }
        self.open_decode(&applied)?;
        let wanted = self.quoted(enum_name.as_str())?;
        self.format_line(
            2,
            format_args!("let tagged = try document.tagged(at, {wanted})"),
        )?;
        self.line(2, "match tagged.name() {")?;
        for variant in variants {
            self.meter.work(1)?;
            let tag = self.quoted(variant.name.as_str())?;
            self.format_line(3, format_args!("{tag} => {{"))?;
            let built = self.decode_payload(enum_name, variant)?;
            self.format_line(4, format_args!("tagged.done({built})"))?;
            self.line(3, "}")?;
        }
        self.line(3, "_ => tagged.refuse()")?;
        self.line(2, "}")?;
        self.finish_codec(&applied)
    }

    /// `(p0, p1)` or `(label: p0)`, empty for a variant with no payload.
    fn binders(&self, variant: &Case) -> Result<String, CompilerError> {
        let count = variant.count;
        if count == 0 {
            return Ok(String::new());
        }
        let text =
            self.comma_separated(0..count, |joint, index| match variant.labels.get(index) {
                Some(label) => self.format(format_args!("{joint}{}: p{index}", label.name)),
                None => self.format(format_args!("{joint}p{index}")),
            })?;
        self.format(format_args!("({text})"))
    }

    /// A variant's payload: `null`, the one value, an array, or an object of its labels' external names.
    fn encode_payload(&mut self, variant: &Case) -> Result<(), CompilerError> {
        let count = variant.count;
        if !variant.labels.is_empty() {
            self.line(4, "out.open_object()")?;
            for (index, label) in variant.labels.iter().enumerate() {
                self.meter.work(1)?;
                let key = self.quoted(&label.key)?;
                self.format_line(4, format_args!("out.member({key}, p{index})"))?;
            }
            self.line(4, "out.close_object()")
        } else if count == 1 {
            self.line(4, "out.value(p0)")
        } else if count > 1 {
            self.line(4, "out.open_array()")?;
            for index in 0..count {
                self.meter.work(1)?;
                self.format_line(4, format_args!("out.element(p{index})"))?;
            }
            self.line(4, "out.close_array()")
        } else {
            self.line(4, "out.null()")
        }
    }

    /// The statements that read a variant's payload, then the variant built from it.
    fn decode_payload(
        &mut self,
        enum_name: &Word,
        variant: &Case,
    ) -> Result<String, CompilerError> {
        let name = &variant.name;
        let count = variant.count;
        if !variant.labels.is_empty() {
            self.line(4, "let fields = try tagged.labels()")?;
            let reads = self.labeled_reads(&variant.labels)?;
            return self.format(format_args!("{enum_name}.{name}({reads})"));
        }
        if count == 1 {
            return self.format(format_args!("{enum_name}.{name}(try tagged.payload())"));
        }
        if count == 0 {
            self.line(4, "try tagged.unit()")?;
            return self.format(format_args!("{enum_name}.{name}"));
        }
        self.format_line(4, format_args!("let items = try tagged.items({count})"))?;
        let text = self.comma_separated(0..count, |joint, index| {
            self.format(format_args!("{joint}try items.item({index})"))
        })?;
        self.format(format_args!("{enum_name}.{name}({text})"))
    }

    /// `label: try fields.field("key")`, one per field.
    fn labeled_reads(&self, fields: &[Field]) -> Result<String, CompilerError> {
        self.comma_separated(fields.iter(), |joint, field| {
            let key = self.quoted(&field.key)?;
            self.format(format_args!(
                "{joint}{}: try fields.field({key})",
                field.name
            ))
        })
    }

    /// `text` as a Wizzy string literal.
    fn quoted(&self, text: &str) -> Result<String, CompilerError> {
        let mut quoted = String::new();
        let mut capacity = 0;
        self.meter.append_text(&mut quoted, &mut capacity, "\"")?;
        let mut encoded = [0; 4];
        for character in text.chars() {
            self.meter.work(1)?;
            let escaped = match character {
                '"' => "\\\"",
                '\\' => "\\\\",
                '{' => "{{",
                '}' => "}}",
                '\n' => "\\n",
                '\r' => "\\r",
                '\t' => "\\t",
                character if character.is_control() || hidden(character).is_some() => {
                    let code = self.format(format_args!("\\u{{{:x}}}", u32::from(character)))?;
                    self.meter.append_text(&mut quoted, &mut capacity, &code)?;
                    continue;
                }
                character => character.encode_utf8(&mut encoded),
            };
            self.meter
                .append_text(&mut quoted, &mut capacity, escaped)?;
        }
        self.meter.append_text(&mut quoted, &mut capacity, "\"")?;
        Ok(quoted)
    }
}

/// The module and diagnostics with the codecs of the types it declares and the wrappers of its components and bindings, their functions numbered from `next_item`.
pub(super) fn codecs(
    mut lowerer: Lowerer<'_, '_, '_>,
    next_item: u32,
) -> Result<(Module, Vec<Diagnostic>), CompilerError> {
    let meter = lowerer.meter;
    let source = lowerer.source;
    let mut writer = Writer {
        meter,
        text: String::new(),
        capacity: 0,
        calls: Vec::new(),
    };
    let mut blocks = components::source(&mut writer, &lowerer.module, &mut lowerer.diagnostics)?;
    blocks.extend(natives::source(&mut writer, &lowerer.module)?);
    let calls = writer.calls;
    let mut text = writer.text;
    // Where each block of generated text came from, so a defect in it is shown at the declaration.
    let mut origins: Blocks = blocks.clone();
    if lowerer.imports_json {
        let at = text.len();
        let (codecs, codec_origins) =
            codec_source(meter, &lowerer.module, &mut lowerer.diagnostics)?;
        text.push_str(&codecs);
        origins.extend(
            codec_origins
                .into_iter()
                .map(|(from, to, declaration)| (at + from, at + to, declaration)),
        );
    }
    if text.is_empty() {
        return Ok((lowerer.module, lowerer.diagnostics));
    }
    // One line ending after the module's text, so every derived node has a span of its own.
    let base = u32::try_from(source.len())
        .ok()
        .and_then(|len| len.checked_add(1))
        .ok_or_else(|| meter.overflow_error())?;
    let mut combined = String::new();
    let mut capacity = 0;
    meter.append_text(&mut combined, &mut capacity, source)?;
    meter.append_text(&mut combined, &mut capacity, "\n")?;
    meter.append_text(&mut combined, &mut capacity, &text)?;
    let mut lexed = crate::syntax::lexer::lex_with(&text, lowerer.module.level, meter)?;
    let mut parsed = crate::syntax::parser::parse_with(&text, &lexed, meter)?;
    for token in &mut lexed.tokens {
        meter.work(1)?;
        token.span = shifted(meter, token.span, base)?;
    }
    for node in &mut parsed.tree.nodes {
        meter.work(1)?;
        node.span = shifted(meter, node.span, base)?;
    }
    let first_defect = lexed
        .diagnostics
        .iter()
        .chain(&parsed.diagnostics)
        .map(|diagnostic| diagnostic.span)
        .next();
    let unread_call = unread_call(meter, &parsed.tree, &calls, base)?;
    if let Some(span) = first_defect.or(unread_call) {
        lowerer.diagnostics.push(defect(source, &origins, span));
        return Ok((lowerer.module, lowerer.diagnostics));
    }
    let start = u32::try_from(lowerer.module.items.len()).map_err(|_| meter.overflow_error())?;
    let mut derived = lowerer.resume(&combined, &lexed, &parsed.tree);
    let end = u32::try_from(combined.len()).map_err(|_| meter.overflow_error())?;
    derived.module.derived = Some(Derived {
        first_item: start,
        text: Span::new(base, end),
    });
    derived.module_from(parsed.tree.root, next_item)?;
    for (from, to, reach) in calls {
        meter.work(1)?;
        let span = shifted(meter, Span::new(from as u32, to as u32), base)?;
        derived.module.foreign_calls.push((span, reach));
    }
    for (from, to, declaration) in blocks {
        derived.module.wrapped.push((
            Span::new(
                shifted(meter, Span::new(from as u32, from as u32), base)?.start,
                shifted(meter, Span::new(to as u32, to as u32), base)?.start,
            ),
            declaration,
        ));
    }
    // A component's wrappers are items like any written ones; only the codec blocks after them are derived.
    let wrappers = derived.module.items[start as usize..]
        .iter()
        .take_while(|item| !matches!(item, Item::Conform(_)))
        .count();
    if let Some(range) = &mut derived.module.derived {
        range.first_item = start + wrappers as u32;
    }
    #[cfg(debug_assertions)]
    assert!(
        crate::ast::invariants::check(&combined, &derived.module, meter)?,
        "arena AST invariant in derived codecs"
    );
    Ok((derived.module, derived.diagnostics))
}

/// One block per struct and enum that can have a codec: not a resource or an opaque type, and not a declaration the
/// checker will refuse for an empty or a repeated name, so a codec adds nothing to what is reported. A name the
/// parser read that is no word at the module's level is a compiler defect, reported on the declaration.
fn codec_source(
    meter: &PhaseMeter<'_>,
    module: &Module,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(String, Blocks), CompilerError> {
    let level = module.level;
    let mut writer = Writer {
        meter,
        text: String::new(),
        capacity: 0,
        calls: Vec::new(),
    };
    let mut origins = Vec::new();
    for item in &module.items {
        meter.work(1)?;
        let from = writer.text.len();
        let (declaration, generics, unwritten) = match item {
            Item::Struct(def) if !def.resource && !def.opaque => (
                &def.name,
                &def.generics,
                unwritable(meter, level, def.fields.iter().map(|field| &field.name))?,
            ),
            Item::Enum(def) if !def.opaque => {
                let labels = def.variants.iter().flat_map(|variant| &variant.labels);
                let names = def.variants.iter().map(|variant| &variant.name);
                (
                    &def.name,
                    &def.generics,
                    unwritable(meter, level, names.chain(labels))?,
                )
            }
            _ => continue,
        };
        let declared =
            std::iter::once(declaration).chain(generics.iter().map(|generic| &generic.name));
        if unwritten || unwritable(meter, level, declared)? {
            diagnostics.push(Diagnostic::error(
                "generated-source",
                declaration.span,
                format!(
                    "internal compiler error: the JSON codec of `{}` cannot be written with its names, so it is left out; please report this",
                    declaration.text
                ),
            ));
            continue;
        }
        match item {
            Item::Struct(def) => {
                let named = def
                    .fields
                    .iter()
                    .map(|field| (&field.name, field.external.as_ref()));
                if let (Some(shape), Some(fields)) = (
                    shape(meter, level, &def.name, &def.generics)?,
                    fields(meter, level, named)?,
                ) {
                    writer.struct_codec(&shape, &fields)?;
                }
            }
            Item::Enum(def) => {
                if let (Some(shape), Some(cases)) = (
                    shape(meter, level, &def.name, &def.generics)?,
                    cases(meter, level, &def.variants)?,
                ) {
                    writer.enum_codec(&shape, &cases)?;
                }
            }
            _ => {}
        }
        if writer.text.len() > from {
            origins.push((from, writer.text.len(), declaration.span));
        }
    }
    Ok((writer.text, origins))
}

/// The first primitive call the wrappers wrote, by its range in the generated text, that does not read back as one
/// call expression of `tree`, whose spans are `base` past the text's.
fn unread_call(
    meter: &PhaseMeter<'_>,
    tree: &crate::syntax::tree::SyntaxTree,
    calls: &[(usize, usize, ForeignCall)],
    base: u32,
) -> Result<Option<Span>, CompilerError> {
    let mut call_spans = Vec::new();
    let mut call_capacity = 0;
    for node in &tree.nodes {
        meter.work(1)?;
        if node.kind == NodeKind::CallExpr {
            super::build::push(
                meter,
                &mut call_spans,
                &mut call_capacity,
                (node.span.start, node.span.end),
            )?;
        }
    }
    call_spans.sort_unstable();
    for (from, to, _) in calls {
        meter.work(1)?;
        let span = Span::new(*from as u32, *to as u32);
        let at = shifted(meter, span, base)?;
        if call_spans.binary_search(&(at.start, at.end)).is_err() {
            return Ok(Some(span));
        }
    }
    Ok(None)
}

/// Generated text that does not read back at `span`, a compiler defect, shown at the declaration whose block holds it.
fn defect(source: &str, origins: &Blocks, span: Span) -> Diagnostic {
    let declaration = origins
        .iter()
        .find(|(from, to, _)| *from as u32 <= span.start && span.start < *to as u32)
        .map_or(Span::new(0, 0), |(_, _, declaration)| *declaration);
    let named = &source[declaration.start as usize..declaration.end as usize];
    Diagnostic::error(
        "generated-source",
        declaration,
        format!(
            "internal compiler error: the source the compiler writes for `{named}` does not read back, so it is left out; please report this"
        ),
    )
}

fn shifted(meter: &PhaseMeter<'_>, span: Span, base: u32) -> Result<Span, CompilerError> {
    let start = span.start.checked_add(base);
    let end = span.end.checked_add(base);
    match (start, end) {
        (Some(start), Some(end)) => Ok(Span::new(start, end)),
        _ => Err(meter.overflow_error()),
    }
}

/// A codec's type: its name and its own parameters, each a word and none repeated.
struct Shape {
    name: Word,
    generics: Vec<Word>,
}

/// A field or a variant's label: its name, and the key it is written under.
struct Field {
    name: Word,
    key: String,
}

struct Case {
    name: Word,
    labels: Vec<Field>,
    count: usize,
}

fn shape(
    meter: &PhaseMeter<'_>,
    level: Level,
    name: &Name,
    generics: &[GenericParam],
) -> Result<Option<Shape>, CompilerError> {
    let Some(name) = read_word(meter, level, name)? else {
        return Ok(None);
    };
    let generics = generics.iter().map(|generic| &generic.name);
    let Some(generics) = distinct(meter, level, generics)? else {
        return Ok(None);
    };
    Ok(Some(Shape { name, generics }))
}

fn fields<'names>(
    meter: &PhaseMeter<'_>,
    level: Level,
    named: impl Iterator<Item = (&'names Name, Option<&'names Name>)> + Clone,
) -> Result<Option<Vec<Field>>, CompilerError> {
    let Some(names) = distinct(meter, level, named.clone().map(|(name, _)| name))? else {
        return Ok(None);
    };
    Ok(Some(
        names
            .into_iter()
            .zip(named)
            .map(|(name, (written, external))| Field {
                name,
                key: external.unwrap_or(written).text.clone(),
            })
            .collect(),
    ))
}

fn cases(
    meter: &PhaseMeter<'_>,
    level: Level,
    variants: &[Variant],
) -> Result<Option<Vec<Case>>, CompilerError> {
    let Some(names) = distinct(meter, level, variants.iter().map(|variant| &variant.name))? else {
        return Ok(None);
    };
    let mut cases = Vec::new();
    for (name, variant) in names.into_iter().zip(variants) {
        let labels = variant
            .labels
            .iter()
            .zip(variant.externals.iter().map(Option::as_ref));
        let Some(labels) = fields(meter, level, labels)? else {
            return Ok(None);
        };
        cases.push(Case {
            name,
            labels,
            count: variant.payload.len(),
        });
    }
    Ok(Some(cases))
}

/// Every name as a word, none repeating another; `None` when one is no word or repeats.
fn distinct<'names>(
    meter: &PhaseMeter<'_>,
    level: Level,
    names: impl Iterator<Item = &'names Name>,
) -> Result<Option<Vec<Word>>, CompilerError> {
    let mut words: Vec<Word> = Vec::new();
    for name in names {
        let Some(word) = read_word(meter, level, name)? else {
            return Ok(None);
        };
        meter.work(words.len() as u64)?;
        if words.contains(&word) {
            return Ok(None);
        }
        words.push(word);
    }
    Ok(Some(words))
}

fn read_word(
    meter: &PhaseMeter<'_>,
    level: Level,
    name: &Name,
) -> Result<Option<Word>, CompilerError> {
    meter.work(1 + name.text.len() as u64)?;
    Ok(Word::read(&name.text, level))
}

/// Whether a name the parser read, so one that is not empty, is no word at `level`.
fn unwritable<'names>(
    meter: &PhaseMeter<'_>,
    level: Level,
    names: impl Iterator<Item = &'names Name>,
) -> Result<bool, CompilerError> {
    for name in names {
        if !name.text.is_empty() && read_word(meter, level, name)?.is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `base`, or `base` with the least number from 2 after it, that no name in `taken` is; it joins `taken`, so every
/// name a wrapper binds is fresh against the names in scope where it is bound.
fn fresh(taken: &mut Vec<String>, base: &str) -> String {
    let mut name = base.to_string();
    let mut next = 2_u32;
    while taken.contains(&name) {
        name = format!("{base}{next}");
        next += 1;
    }
    taken.push(name.clone());
    name
}

/// The names a wrapper passes its parameters by: each one's written name when that is a word, all of which join
/// `taken` first, then `receiver` chosen fresh when there is one, then a fresh `argumentN` for each other parameter.
fn parameter_names(
    module: &Module,
    params: &[Param],
    receiver: Option<&str>,
    taken: &mut Vec<String>,
) -> (Option<String>, Vec<String>) {
    let written: Vec<Option<String>> = params
        .iter()
        .map(|param| {
            param_name(module, param)
                .and_then(|name| Word::read(&name.text, module.level))
                .map(|word| word.to_string())
        })
        .collect();
    taken.extend(written.iter().flatten().cloned());
    let receiver = receiver.map(|base| fresh(taken, base));
    let names = written
        .into_iter()
        .enumerate()
        .map(|(index, name)| name.unwrap_or_else(|| fresh(taken, &format!("argument{index}"))))
        .collect();
    (receiver, names)
}
