//! The JSON codec of every struct and enum a module that imports `std.json` declares ([ADR-0159]):
//! a `conform` block generated as Wizzy source and lowered after the written items.

use crate::ast::{Derived, EnumDef, GenericParam, Item, Module, Name, StructDef, Variant};
use crate::compiler_control::CompilerError;
use crate::db::phase::PhaseMeter;
use crate::diagnostics::Diagnostic;
use crate::span::Span;
use crate::syntax::lexer::hidden;

use super::Lowerer;

mod components;
mod natives;

struct Writer<'meter, 'db> {
    meter: &'meter PhaseMeter<'db>,
    text: String,
    capacity: u64,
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
    fn applied(&self, name: &Name, generics: &[GenericParam]) -> Result<String, CompilerError> {
        let mut text = String::new();
        let mut capacity = 0;
        self.meter
            .append_text(&mut text, &mut capacity, &name.text)?;
        for (index, generic) in generics.iter().enumerate() {
            self.meter.work(1)?;
            let joint = if index == 0 { "<" } else { ", " };
            self.meter.append_text(&mut text, &mut capacity, joint)?;
            self.meter
                .append_text(&mut text, &mut capacity, &generic.name.text)?;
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

    fn struct_codec(&mut self, def: &StructDef) -> Result<(), CompilerError> {
        let applied = self.applied(&def.name, &def.generics)?;
        self.open_encode(&applied)?;
        self.line(2, "out.open_object()")?;
        for field in &def.fields {
            self.meter.work(1)?;
            let key = self.quoted(external(&field.name, field.external.as_ref()))?;
            self.format_line(
                2,
                format_args!("out.member({key}, value.{})", field.name.text),
            )?;
        }
        self.line(2, "out.close_object()")?;
        self.open_decode(&applied)?;
        let wanted = self.quoted(&def.name.text)?;
        self.format_line(
            2,
            format_args!("let fields = try document.fields(at, {wanted})"),
        )?;
        let reads = self.labeled_reads(
            def.fields
                .iter()
                .map(|field| (&field.name, field.external.as_ref())),
        )?;
        self.format_line(2, format_args!("fields.done({}({reads}))", def.name.text))?;
        self.finish_codec(&applied)
    }

    fn enum_codec(&mut self, def: &EnumDef) -> Result<(), CompilerError> {
        let applied = self.applied(&def.name, &def.generics)?;
        let enum_name = &def.name.text;
        self.open_encode(&applied)?;
        if !def.variants.is_empty() {
            self.line(2, "match value {")?;
            for variant in &def.variants {
                self.meter.work(1)?;
                let name = &variant.name.text;
                let binders = self.binders(variant)?;
                self.format_line(3, format_args!("{enum_name}.{name}{binders} => {{"))?;
                let tag = self.quoted(name)?;
                self.format_line(4, format_args!("out.open_variant({tag})"))?;
                self.encode_payload(variant)?;
                self.line(4, "out.close_object()")?;
                self.line(3, "}")?;
            }
            self.line(2, "}")?;
        }
        self.open_decode(&applied)?;
        let wanted = self.quoted(enum_name)?;
        self.format_line(
            2,
            format_args!("let tagged = try document.tagged(at, {wanted})"),
        )?;
        self.line(2, "match tagged.name() {")?;
        for variant in &def.variants {
            self.meter.work(1)?;
            let tag = self.quoted(&variant.name.text)?;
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
    fn binders(&self, variant: &Variant) -> Result<String, CompilerError> {
        let count = variant.payload.len();
        if count == 0 {
            return Ok(String::new());
        }
        let text =
            self.comma_separated(0..count, |joint, index| match variant.labels.get(index) {
                Some(label) => self.format(format_args!("{joint}{}: p{index}", label.text)),
                None => self.format(format_args!("{joint}p{index}")),
            })?;
        self.format(format_args!("({text})"))
    }

    /// A variant's payload: `null`, the one value, an array, or an object of its labels' external names.
    fn encode_payload(&mut self, variant: &Variant) -> Result<(), CompilerError> {
        let count = variant.payload.len();
        if !variant.labels.is_empty() {
            self.line(4, "out.open_object()")?;
            for (index, (label, external_name)) in
                variant.labels.iter().zip(&variant.externals).enumerate()
            {
                self.meter.work(1)?;
                let key = self.quoted(external(label, external_name.as_ref()))?;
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
        enum_name: &str,
        variant: &Variant,
    ) -> Result<String, CompilerError> {
        let name = &variant.name.text;
        let count = variant.payload.len();
        if !variant.labels.is_empty() {
            self.line(4, "let fields = try tagged.labels()")?;
            let reads = self.labeled_reads(
                variant
                    .labels
                    .iter()
                    .zip(variant.externals.iter().map(Option::as_ref)),
            )?;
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
    fn labeled_reads<'fields>(
        &self,
        fields: impl Iterator<Item = (&'fields Name, Option<&'fields Name>)>,
    ) -> Result<String, CompilerError> {
        self.comma_separated(fields, |joint, (name, external_name)| {
            let key = self.quoted(external(name, external_name))?;
            self.format(format_args!(
                "{joint}{}: try fields.field({key})",
                name.text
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
    };
    let mut blocks = components::source(&mut writer, &lowerer.module, &mut lowerer.diagnostics)?;
    blocks.extend(natives::source(
        &mut writer,
        &lowerer.module,
        &mut lowerer.diagnostics,
    )?);
    let mut text = writer.text;
    if lowerer.imports_json {
        text.push_str(&codec_source(meter, &lowerer.module)?);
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
    let mut lexed = crate::syntax::lexer::lex_with(&text, crate::level::Level::CURRENT, meter)?;
    let mut parsed = crate::syntax::parser::parse_with(&text, &lexed, meter)?;
    for token in &mut lexed.tokens {
        meter.work(1)?;
        token.span = shifted(meter, token.span, base)?;
    }
    for node in &mut parsed.tree.nodes {
        meter.work(1)?;
        node.span = shifted(meter, node.span, base)?;
    }
    debug_assert!(
        lexed.diagnostics.is_empty() && parsed.diagnostics.is_empty(),
        "generated source parses ({:?} {:?}):\n{text}",
        lexed.diagnostics,
        parsed.diagnostics
    );
    let start = u32::try_from(lowerer.module.items.len()).map_err(|_| meter.overflow_error())?;
    let mut derived = lowerer.resume(&combined, &lexed, &parsed.tree);
    let end = u32::try_from(combined.len()).map_err(|_| meter.overflow_error())?;
    derived.module.derived = Some(Derived {
        first_item: start,
        text: Span::new(base, end),
    });
    derived.module_from(parsed.tree.root, next_item)?;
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

fn external<'name>(name: &'name Name, external: Option<&'name Name>) -> &'name str {
    &external.unwrap_or(name).text
}

/// One block per struct and enum that can have a codec: not a resource or an opaque type, and not a declaration the checker will refuse, so a codec adds nothing to what is reported.
fn codec_source(meter: &PhaseMeter<'_>, module: &Module) -> Result<String, CompilerError> {
    let mut writer = Writer {
        meter,
        text: String::new(),
        capacity: 0,
    };
    for item in &module.items {
        meter.work(1)?;
        match item {
            Item::Struct(def)
                if !def.resource
                    && !def.opaque
                    && declared_plainly(meter, &def.name, &def.generics)?
                    && plain_and_distinct(meter, &def.fields.iter().map(|field| &field.name))? =>
            {
                writer.struct_codec(def)?;
            }
            Item::Enum(def)
                if !def.opaque
                    && declared_plainly(meter, &def.name, &def.generics)?
                    && plain_and_distinct(
                        meter,
                        &def.variants.iter().map(|variant| &variant.name),
                    )?
                    && labels_plain_and_distinct(meter, &def.variants)? =>
            {
                writer.enum_codec(def)?;
            }
            _ => {}
        }
    }
    Ok(writer.text)
}

fn shifted(meter: &PhaseMeter<'_>, span: Span, base: u32) -> Result<Span, CompilerError> {
    let start = span.start.checked_add(base);
    let end = span.end.checked_add(base);
    match (start, end) {
        (Some(start), Some(end)) => Ok(Span::new(start, end)),
        _ => Err(meter.overflow_error()),
    }
}

fn declared_plainly(
    meter: &PhaseMeter<'_>,
    name: &Name,
    generics: &[GenericParam],
) -> Result<bool, CompilerError> {
    if !plain(meter, name)? {
        return Ok(false);
    }
    for generic in generics {
        if !plain(meter, &generic.name)? {
            return Ok(false);
        }
    }
    plain_and_distinct(meter, &generics.iter().map(|generic| &generic.name))
}

/// Whether every name is plain and none repeats another.
fn plain_and_distinct<'names>(
    meter: &PhaseMeter<'_>,
    names: &(impl Iterator<Item = &'names Name> + Clone),
) -> Result<bool, CompilerError> {
    for (index, name) in names.clone().enumerate() {
        if !plain(meter, name)? {
            return Ok(false);
        }
        for earlier in names.clone().take(index) {
            meter.work(1)?;
            if earlier.text == name.text {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn labels_plain_and_distinct(
    meter: &PhaseMeter<'_>,
    variants: &[Variant],
) -> Result<bool, CompilerError> {
    for variant in variants {
        if !plain_and_distinct(meter, &variant.labels.iter())? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether `name` reads back as the identifier it was written as.
fn plain(meter: &PhaseMeter<'_>, name: &Name) -> Result<bool, CompilerError> {
    meter.work(1)?;
    let mut chars = name.text.chars();
    let first = matches!(chars.next(), Some('a'..='z' | 'A'..='Z' | '_'));
    meter.work(name.text.len() as u64)?;
    let rest = chars.all(|character| matches!(character, 'a'..='z' | 'A'..='Z' | '0'..='9' | '_'));
    Ok(first
        && rest
        && crate::syntax::token::keyword_at(&name.text, crate::level::Level::CURRENT).is_none())
}
