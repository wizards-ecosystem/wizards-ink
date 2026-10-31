//! The JSON codec of every struct and enum a module that imports `std.json`
//! declares
//! ([ADR-0159](../../../../docs/decisions/0159-json-preserves-optional-states.md)):
//! a `conform` block to `std.json`'s `Json`, generated as Wizzy source from the
//! declaration and lowered by the ordinary lexer, parser and lowering after the
//! written items. The generated text follows the module's own, one line ending
//! after it, so every derived node has a span of its own. Its bodies reach
//! `std.json` only through dot calls on its own types, so they need no import.
//! The world registers a block only when the program imports `std.json` and
//! every part of the type has a codec; its signature comes from the
//! requirement, not from the generated text.

use crate::db::phase::PhaseMeter;

use super::*;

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

    fn header(&mut self, applied: &str) -> Result<(), CompilerError> {
        let open = self.format(format_args!("conform {applied} to json.Json {{"))?;
        self.line(0, &open)?;
        let encode = self.format(format_args!(
            "fn encode(value: {applied}, out: inout json.Writer) {{"
        ))?;
        self.line(1, &encode)
    }

    fn middle(&mut self, applied: &str) -> Result<(), CompilerError> {
        self.line(1, "}")?;
        self.put("\n")?;
        let decode = self.format(format_args!(
            "fn decode(document: json.Value, at: json.Path) -> Result<{applied}, json.Error> {{"
        ))?;
        self.line(1, &decode)
    }

    fn footer(&mut self, applied: &str) -> Result<(), CompilerError> {
        self.line(1, "}")?;
        self.put("\n")?;
        let absent = self.format(format_args!(
            "fn absent(at: json.Path) -> Result<{applied}, json.Error> {{"
        ))?;
        self.line(1, &absent)?;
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
        self.header(&applied)?;
        self.line(2, "out.open_object()")?;
        for field in &def.fields {
            self.meter.work(1)?;
            let key = self.quoted(external(&field.name, field.external.as_ref()))?;
            let member =
                self.format(format_args!("out.member({key}, value.{})", field.name.text))?;
            self.line(2, &member)?;
        }
        self.line(2, "out.close_object()")?;
        self.middle(&applied)?;
        let wanted = self.quoted(&def.name.text)?;
        let fields = self.format(format_args!(
            "let fields = try document.fields(at, {wanted})"
        ))?;
        self.line(2, &fields)?;
        let reads = self.labeled_reads(
            def.fields
                .iter()
                .map(|field| (&field.name, field.external.as_ref())),
        )?;
        let done = self.format(format_args!("fields.done({}({reads}))", def.name.text))?;
        self.line(2, &done)?;
        self.footer(&applied)
    }

    fn enum_codec(&mut self, def: &EnumDef) -> Result<(), CompilerError> {
        let applied = self.applied(&def.name, &def.generics)?;
        let enum_name = &def.name.text;
        self.header(&applied)?;
        self.line(2, "match value {")?;
        for variant in &def.variants {
            self.meter.work(1)?;
            let name = &variant.name.text;
            let binders = self.binders(variant)?;
            let arm = self.format(format_args!("{enum_name}.{name}{binders} => {{"))?;
            self.line(3, &arm)?;
            let tag = self.quoted(name)?;
            let open = self.format(format_args!("out.open_variant({tag})"))?;
            self.line(4, &open)?;
            self.encode_payload(variant)?;
            self.line(4, "out.close_object()")?;
            self.line(3, "}")?;
        }
        self.line(2, "}")?;
        self.middle(&applied)?;
        let wanted = self.quoted(enum_name)?;
        let tagged = self.format(format_args!(
            "let tagged = try document.tagged(at, {wanted})"
        ))?;
        self.line(2, &tagged)?;
        self.line(2, "match tagged.name() {")?;
        for variant in &def.variants {
            self.meter.work(1)?;
            let tag = self.quoted(&variant.name.text)?;
            let arm = self.format(format_args!("{tag} => {{"))?;
            self.line(3, &arm)?;
            let built = self.decode_payload(enum_name, variant)?;
            let done = self.format(format_args!("tagged.done({built})"))?;
            self.line(4, &done)?;
            self.line(3, "}")?;
        }
        self.line(3, "_ => tagged.refuse()")?;
        self.line(2, "}")?;
        self.footer(&applied)
    }

    /// `(p0, p1)` or `(label: p0)`, empty for a variant with no payload.
    fn binders(&self, variant: &Variant) -> Result<String, CompilerError> {
        let count = variant.payload.len();
        if count == 0 {
            return Ok(String::new());
        }
        let mut text = String::new();
        let mut capacity = 0;
        for index in 0..count {
            self.meter.work(1)?;
            let joint = if index == 0 { "" } else { ", " };
            let part = match variant.labels.get(index) {
                Some(label) => self.format(format_args!("{joint}{}: p{index}", label.text))?,
                None => self.format(format_args!("{joint}p{index}"))?,
            };
            self.meter.append_text(&mut text, &mut capacity, &part)?;
        }
        self.format(format_args!("({text})"))
    }

    /// A variant's payload: `null`, the one value, an array, or an object of
    /// its labels' external names.
    fn encode_payload(&mut self, variant: &Variant) -> Result<(), CompilerError> {
        let count = variant.payload.len();
        if !variant.labels.is_empty() {
            self.line(4, "out.open_object()")?;
            for (index, (label, external_name)) in
                variant.labels.iter().zip(&variant.externals).enumerate()
            {
                self.meter.work(1)?;
                let key = self.quoted(external(label, external_name.as_ref()))?;
                let member = self.format(format_args!("out.member({key}, p{index})"))?;
                self.line(4, &member)?;
            }
            self.line(4, "out.close_object()")
        } else if count == 1 {
            self.line(4, "out.value(p0)")
        } else if count > 1 {
            self.line(4, "out.open_array()")?;
            for index in 0..count {
                self.meter.work(1)?;
                let element = self.format(format_args!("out.element(p{index})"))?;
                self.line(4, &element)?;
            }
            self.line(4, "out.close_array()")
        } else {
            self.line(4, "out.null()")
        }
    }

    /// The statements that read a variant's payload, then the variant built
    /// from it.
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
        let items = self.format(format_args!("let items = try tagged.items({count})"))?;
        self.line(4, &items)?;
        let mut text = String::new();
        let mut capacity = 0;
        for index in 0..count {
            self.meter.work(1)?;
            let joint = if index == 0 { "" } else { ", " };
            let part = self.format(format_args!("{joint}try items.item({index})"))?;
            self.meter.append_text(&mut text, &mut capacity, &part)?;
        }
        self.format(format_args!("{enum_name}.{name}({text})"))
    }

    /// `label: try fields.field("key")`, one per field.
    fn labeled_reads<'fields>(
        &self,
        fields: impl Iterator<Item = (&'fields Name, Option<&'fields Name>)>,
    ) -> Result<String, CompilerError> {
        let mut text = String::new();
        let mut capacity = 0;
        for (index, (name, external_name)) in fields.enumerate() {
            self.meter.work(1)?;
            let key = self.quoted(external(name, external_name))?;
            let joint = if index == 0 { "" } else { ", " };
            let part = self.format(format_args!(
                "{joint}{}: try fields.field({key})",
                name.text
            ))?;
            self.meter.append_text(&mut text, &mut capacity, &part)?;
        }
        Ok(text)
    }

    /// `text` as a Wizzy string literal.
    fn quoted(&self, text: &str) -> Result<String, CompilerError> {
        let mut out = String::new();
        let mut capacity = 0;
        self.meter.append_text(&mut out, &mut capacity, "\"")?;
        let mut one = [0; 4];
        for c in text.chars() {
            self.meter.work(1)?;
            let escaped = match c {
                '"' => "\\\"",
                '\\' => "\\\\",
                '{' => "{{",
                '}' => "}}",
                '\n' => "\\n",
                '\r' => "\\r",
                '\t' => "\\t",
                c if c.is_control() => {
                    let code = self.format(format_args!("\\u{{{:x}}}", u32::from(c)))?;
                    self.meter.append_text(&mut out, &mut capacity, &code)?;
                    continue;
                }
                c => c.encode_utf8(&mut one),
            };
            self.meter.append_text(&mut out, &mut capacity, escaped)?;
        }
        self.meter.append_text(&mut out, &mut capacity, "\"")?;
        Ok(out)
    }
}

/// Lowers the codecs of the types the lowered module declares, numbering
/// their functions from `next_item`.
pub(super) fn codecs(
    lowerer: Lowerer<'_, '_, '_>,
    next_item: u32,
) -> Result<(Module, Vec<Diagnostic>), CompilerError> {
    // A module that does not import `std.json` pays nothing for codecs.
    if !lowerer.imports_json {
        return Ok((lowerer.module, lowerer.diagnostics));
    }
    let meter = lowerer.meter;
    let source = lowerer.source;
    let text = codec_source(meter, &lowerer.module)?;
    if text.is_empty() {
        return Ok((lowerer.module, lowerer.diagnostics));
    }
    let base = u32::try_from(source.len())
        .ok()
        .and_then(|len| len.checked_add(1))
        .ok_or_else(|| meter.overflow_error())?;
    let mut combined = String::new();
    let mut capacity = 0;
    meter.append_text(&mut combined, &mut capacity, source)?;
    meter.append_text(&mut combined, &mut capacity, "\n")?;
    meter.append_text(&mut combined, &mut capacity, &text)?;
    let mut lexed = crate::syntax::lexer::lex_with_meter(&text, meter)?;
    let mut parsed = crate::syntax::parser::parse_with_meter(&text, &lexed, meter)?;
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
        "generated codec source parses:\n{text}"
    );
    let start = u32::try_from(lowerer.module.items.len()).map_err(|_| meter.overflow_error())?;
    let mut derived = lowerer.resume(&combined, &lexed, &parsed.tree);
    let end = u32::try_from(combined.len()).map_err(|_| meter.overflow_error())?;
    derived.module.derived = Some(Derived {
        first_item: start,
        text: Span::new(base, end),
    });
    derived.module_from(parsed.tree.root, next_item)?;
    #[cfg(debug_assertions)]
    assert!(
        crate::ast::invariants::check(&combined, &derived.module, meter)?,
        "arena AST invariant in derived codecs"
    );
    Ok((derived.module, derived.diagnostics))
}

/// The name a field is written under: its `as "key"`, or its own.
fn external<'name>(name: &'name Name, external: Option<&'name Name>) -> &'name str {
    &external.unwrap_or(name).text
}

/// The generated source: one block per struct and enum that can have a
/// codec. A resource is not data, and an opaque type keeps its
/// representation to its module, so neither has one. A declaration the
/// checker will refuse, whose names are not plain or are repeated, has none
/// either, so its codec adds nothing to what is reported about it.
fn codec_source(meter: &PhaseMeter<'_>, module: &Module) -> Result<String, CompilerError> {
    let mut out = Writer {
        meter,
        text: String::new(),
        capacity: 0,
    };
    for item in &module.items {
        meter.work(1)?;
        match item {
            Item::Struct(def)
                if !def.is_resource
                    && !def.is_opaque
                    && declared_plainly(meter, &def.name, &def.generics)?
                    && distinct(meter, def.fields.iter().map(|field| &field.name))? =>
            {
                out.struct_codec(def)?;
            }
            Item::Enum(def)
                if !def.is_opaque
                    && declared_plainly(meter, &def.name, &def.generics)?
                    && distinct(meter, def.variants.iter().map(|variant| &variant.name))?
                    && every_variant_plain(meter, &def.variants)? =>
            {
                out.enum_codec(def)?;
            }
            _ => {}
        }
    }
    Ok(out.text)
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
    distinct(meter, generics.iter().map(|generic| &generic.name))
}

/// Whether every name is plain and none repeats another.
fn distinct<'names>(
    meter: &PhaseMeter<'_>,
    names: impl Iterator<Item = &'names Name> + Clone,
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

fn every_variant_plain(
    meter: &PhaseMeter<'_>,
    variants: &[Variant],
) -> Result<bool, CompilerError> {
    for variant in variants {
        if !distinct(meter, variant.labels.iter())? {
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
    let rest = chars.all(|c| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9' | '_'));
    Ok(first && rest && crate::syntax::token::keyword(&name.text).is_none())
}

#[cfg(test)]
mod tests;
