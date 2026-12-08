//! The items the compiler builds after a module's written ones ([ADR-0229]): the wrappers of its components and
//! bindings, then the JSON codec of every struct and enum of a module that imports `std.json` ([ADR-0161]).

use crate::ast::{EnumDef, Generated, GenericParam, Item, Module, Name, Stmt, StructDef, TypeId};
use crate::compiler_control::CompilerError;
use crate::diagnostics::Diagnostic;
use wizir::ids::ExprId;

use super::Lowerer;
use super::build::push;
use tree::{Function, Tree};

mod components;
mod natives;
mod tree;

/// The module and diagnostics with the wrappers of its components and bindings and the codecs of the types it
/// declares, their items numbered from `next_item`.
pub(super) fn generated(
    mut lowerer: Lowerer<'_, '_, '_>,
    next_item: u32,
) -> Result<(Module, Vec<Diagnostic>), CompilerError> {
    let meter = lowerer.meter;
    let count = |len: usize| u32::try_from(len).map_err(|_| meter.overflow_error());
    let items = count(lowerer.module.items.len())?;
    let exprs = count(lowerer.module.exprs.len())?;
    let pats = count(lowerer.module.pats.len())?;
    let types = count(lowerer.module.types.len())?;
    let imports_json = lowerer.imports_json;
    let mut findings = Vec::new();
    let codecs = {
        let mut tree = Tree::new(&mut lowerer, next_item);
        components::build(&mut tree, &mut findings)?;
        natives::build(&mut tree)?;
        let codecs = tree.next_item_index()?;
        if imports_json {
            build_codecs(&mut tree, items as usize)?;
        }
        codecs
    };
    for finding in findings {
        push(
            meter,
            &mut lowerer.diagnostics,
            &mut lowerer.capacity.diagnostics,
            finding,
        )?;
    }
    if lowerer.module.items.len() > items as usize {
        lowerer.module.generated = Some(Generated {
            items,
            exprs,
            pats,
            types,
            codecs,
        });
    }
    #[cfg(debug_assertions)]
    assert!(
        crate::ast::invariants::check(lowerer.source, &lowerer.module, meter)?,
        "arena AST invariant in generated items"
    );
    Ok((lowerer.module, lowerer.diagnostics))
}

/// What a codec is built from: the type's name and parameters, and each field or variant.
enum Shape {
    Struct(Vec<Field>),
    Enum(Vec<Case>),
}

/// A field or a variant's label: its name, and the key it is written under.
struct Field {
    name: String,
    key: String,
}

struct Case {
    name: String,
    labels: Vec<Field>,
    count: usize,
}

struct Codec {
    name: Name,
    generics: Vec<String>,
    shape: Shape,
}

/// One codec per struct and enum that can have one: not a resource or an opaque type, and not a declaration the
/// checker refuses for an empty or a repeated name, so a codec adds nothing to what is reported.
fn build_codecs(tree: &mut Tree<'_, '_, '_, '_>, written: usize) -> Result<(), CompilerError> {
    let mut codecs = Vec::new();
    for item in &tree.module().items[..written] {
        tree.meter().work(1)?;
        let codec = match item {
            Item::Struct(def) if !def.resource && !def.opaque => struct_codec(def),
            Item::Enum(def) if !def.opaque => enum_codec(def),
            _ => None,
        };
        codecs.extend(codec);
    }
    for codec in codecs {
        codec_items(tree, &codec)?;
    }
    Ok(())
}

fn struct_codec(def: &StructDef) -> Option<Codec> {
    let fields = fields(
        def.fields
            .iter()
            .map(|field| (&field.name, field.external.as_ref())),
    )?;
    Some(Codec {
        name: def.name.clone(),
        generics: generics(&def.name, &def.generics)?,
        shape: Shape::Struct(fields),
    })
}

fn enum_codec(def: &EnumDef) -> Option<Codec> {
    distinct(def.variants.iter().map(|variant| &variant.name))?;
    let mut cases = Vec::new();
    for variant in &def.variants {
        let labels = variant
            .labels
            .iter()
            .zip(variant.externals.iter().map(Option::as_ref));
        cases.push(Case {
            name: variant.name.text.clone(),
            labels: fields(labels)?,
            count: variant.payload.len(),
        });
    }
    Some(Codec {
        name: def.name.clone(),
        generics: generics(&def.name, &def.generics)?,
        shape: Shape::Enum(cases),
    })
}

fn generics(name: &Name, generics: &[GenericParam]) -> Option<Vec<String>> {
    if name.text.is_empty() {
        return None;
    }
    distinct(generics.iter().map(|generic| &generic.name))
}

fn fields<'names>(
    named: impl Iterator<Item = (&'names Name, Option<&'names Name>)> + Clone,
) -> Option<Vec<Field>> {
    distinct(named.clone().map(|(name, _)| name))?;
    Some(
        named
            .map(|(name, external)| Field {
                name: name.text.clone(),
                key: external.unwrap_or(name).text.clone(),
            })
            .collect(),
    )
}

/// Every name's text, none empty and none repeating another.
fn distinct<'names>(names: impl Iterator<Item = &'names Name>) -> Option<Vec<String>> {
    let mut seen: Vec<String> = Vec::new();
    for name in names {
        if name.text.is_empty() || seen.contains(&name.text) {
            return None;
        }
        seen.push(name.text.clone());
    }
    Some(seen)
}

/// `Name<A, B>`: the codec's type applied to its own parameters.
fn applied(tree: &mut Tree<'_, '_, '_, '_>, codec: &Codec) -> Result<TypeId, CompilerError> {
    let mut args = Vec::new();
    for generic in &codec.generics {
        args.push(tree.path_type(&[generic.as_str()], Vec::new())?);
    }
    tree.path_type(&[codec.name.text.as_str()], args)
}

fn json(tree: &mut Tree<'_, '_, '_, '_>, name: &str) -> Result<TypeId, CompilerError> {
    tree.path_type(&["json", name], Vec::new())
}

/// `Result<Name<..>, json.Error>`.
fn decoded(tree: &mut Tree<'_, '_, '_, '_>, codec: &Codec) -> Result<TypeId, CompilerError> {
    let value = applied(tree, codec)?;
    let error = json(tree, "Error")?;
    tree.path_type(&["Result"], vec![value, error])
}

// Bodies reach `std.json` only through dot calls on its own types, so they need no import.
fn codec_items(tree: &mut Tree<'_, '_, '_, '_>, codec: &Codec) -> Result<(), CompilerError> {
    let name = codec.name.text.as_str();
    tree.place(codec.name.span);
    let mut generics = Vec::new();
    for generic in &codec.generics {
        generics.push(GenericParam {
            name: tree.name(generic)?,
            resource: None,
            bounds: Vec::new(),
        });
    }
    let interface = json(tree, "Json")?;
    let conformance = Some(tree.conformance(&[name], generics, interface)?);
    tree.place(codec.name.span);
    let value_type = applied(tree, codec)?;
    let value = tree.param("value", value_type, (false, false))?;
    let writer = json(tree, "Writer")?;
    let out = tree.param("out", writer, (true, false))?;
    let body = match &codec.shape {
        Shape::Struct(fields) => encode_struct(tree, fields)?,
        Shape::Enum(cases) => encode_enum(tree, name, cases)?,
    };
    let encode = tree.name("encode")?;
    tree.function(Function {
        name: encode,
        params: vec![value, out],
        return_type: None,
        uses: None,
        body,
        public: false,
        conformance,
    })?;
    tree.place(codec.name.span);
    let document_type = json(tree, "Value")?;
    let document = tree.param("document", document_type, (false, false))?;
    let path = json(tree, "Path")?;
    let at = tree.param("at", path, (false, false))?;
    let result = decoded(tree, codec)?;
    let body = match &codec.shape {
        Shape::Struct(fields) => decode_struct(tree, name, fields)?,
        Shape::Enum(cases) => decode_enum(tree, name, cases)?,
    };
    let decode = tree.name("decode")?;
    tree.function(Function {
        name: decode,
        params: vec![document, at],
        return_type: Some(result),
        uses: None,
        body,
        public: false,
        conformance,
    })?;
    tree.place(codec.name.span);
    let path = json(tree, "Path")?;
    let at = tree.param("at", path, (false, false))?;
    let result = decoded(tree, codec)?;
    let base = tree.local("at")?;
    let missing = tree.method(base, "missing", Vec::new())?;
    let body = tree.block(Vec::new(), Some(missing))?;
    let absent = tree.name("absent")?;
    tree.function(Function {
        name: absent,
        params: vec![at],
        return_type: Some(result),
        uses: None,
        body,
        public: false,
        conformance,
    })?;
    tree.place(codec.name.span);
    let boolean = tree.path_type(&["Bool"], Vec::new())?;
    let no = tree.boolean(false)?;
    let body = tree.block(Vec::new(), Some(no))?;
    let emits_null = tree.name("emits_null")?;
    tree.function(Function {
        name: emits_null,
        params: Vec::new(),
        return_type: Some(boolean),
        uses: None,
        body,
        public: false,
        conformance,
    })
}

/// `out.name(args)`.
fn out(
    tree: &mut Tree<'_, '_, '_, '_>,
    name: &str,
    args: Vec<ExprId>,
) -> Result<ExprId, CompilerError> {
    let base = tree.local("out")?;
    tree.method(base, name, args.into_iter().map(Tree::arg).collect())
}

/// A block of `calls`, the last its value.
fn sequence(
    tree: &mut Tree<'_, '_, '_, '_>,
    mut calls: Vec<ExprId>,
) -> Result<ExprId, CompilerError> {
    let tail = calls.pop();
    let statements: Vec<Stmt> = calls.into_iter().map(|call| tree.statement(call)).collect();
    tree.block(statements, tail)
}

fn encode_struct(
    tree: &mut Tree<'_, '_, '_, '_>,
    fields: &[Field],
) -> Result<ExprId, CompilerError> {
    let mut calls = vec![out(tree, "open_object", Vec::new())?];
    for field in fields {
        tree.meter().work(1)?;
        let key = tree.text(&field.key)?;
        let value = tree.local("value")?;
        let member = tree.field(value, &field.name)?;
        calls.push(out(tree, "member", vec![key, member])?);
    }
    calls.push(out(tree, "close_object", Vec::new())?);
    sequence(tree, calls)
}

fn encode_enum(
    tree: &mut Tree<'_, '_, '_, '_>,
    name: &str,
    cases: &[Case],
) -> Result<ExprId, CompilerError> {
    if cases.is_empty() {
        return tree.block(Vec::new(), None);
    }
    let mut arms = Vec::new();
    for case in cases {
        tree.meter().work(1)?;
        let mut payload = Vec::new();
        for index in 0..case.count {
            let label = case.labels.get(index).map(|label| label.name.as_str());
            payload.push((label, tree.bind("payload")?));
        }
        let mut binders = Vec::new();
        for (label, binder) in &payload {
            binders.push((*label, tree.binder(binder)?));
        }
        let pattern = tree.constructor_pat(&[name, case.name.as_str()], binders)?;
        let tag = tree.text(&case.name)?;
        let mut calls = vec![out(tree, "open_variant", vec![tag])?];
        if !case.labels.is_empty() {
            calls.push(out(tree, "open_object", Vec::new())?);
            for (label, (_, binder)) in case.labels.iter().zip(&payload) {
                let key = tree.text(&label.key)?;
                let value = tree.local(binder)?;
                calls.push(out(tree, "member", vec![key, value])?);
            }
            calls.push(out(tree, "close_object", Vec::new())?);
        } else if let [(_, only)] = payload.as_slice() {
            let value = tree.local(only)?;
            calls.push(out(tree, "value", vec![value])?);
        } else if payload.is_empty() {
            calls.push(out(tree, "null", Vec::new())?);
        } else {
            calls.push(out(tree, "open_array", Vec::new())?);
            for (_, binder) in &payload {
                let value = tree.local(binder)?;
                calls.push(out(tree, "element", vec![value])?);
            }
            calls.push(out(tree, "close_array", Vec::new())?);
        }
        calls.push(out(tree, "close_object", Vec::new())?);
        let body = sequence(tree, calls)?;
        arms.push(Tree::arm(pattern, body));
    }
    let value = tree.local("value")?;
    let matched = tree.matching(value, arms)?;
    tree.block(Vec::new(), Some(matched))
}

/// `label: try fields.field("key")`, one per field.
fn labeled_reads(
    tree: &mut Tree<'_, '_, '_, '_>,
    fields: &[Field],
    from: &str,
) -> Result<Vec<crate::ast::Arg>, CompilerError> {
    let mut reads = Vec::new();
    for field in fields {
        tree.meter().work(1)?;
        let key = tree.text(&field.key)?;
        let base = tree.local(from)?;
        let read = tree.method(base, "field", vec![Tree::arg(key)])?;
        let read = tree.attempt(read)?;
        reads.push(tree.labeled(&field.name, read)?);
    }
    Ok(reads)
}

/// `let binder = try document.method(at, "Name")`.
fn opened(
    tree: &mut Tree<'_, '_, '_, '_>,
    binder: &str,
    method: &str,
    name: &str,
) -> Result<Stmt, CompilerError> {
    let document = tree.local("document")?;
    let at = tree.local("at")?;
    let wanted = tree.text(name)?;
    let read = tree.method(document, method, vec![Tree::arg(at), Tree::arg(wanted)])?;
    let read = tree.attempt(read)?;
    let target = tree.binder(binder)?;
    Ok(tree.let_(target, None, read))
}

fn decode_struct(
    tree: &mut Tree<'_, '_, '_, '_>,
    name: &str,
    fields: &[Field],
) -> Result<ExprId, CompilerError> {
    let binder = tree.bind("fields")?;
    let open = opened(tree, &binder, "fields", name)?;
    let reads = labeled_reads(tree, fields, &binder)?;
    let built = tree.call_path(&[name], reads)?;
    let base = tree.local(&binder)?;
    let done = tree.method(base, "done", vec![Tree::arg(built)])?;
    tree.block(vec![open], Some(done))
}

fn decode_enum(
    tree: &mut Tree<'_, '_, '_, '_>,
    name: &str,
    cases: &[Case],
) -> Result<ExprId, CompilerError> {
    let tagged = tree.bind("tagged")?;
    let open = opened(tree, &tagged, "tagged", name)?;
    let mut arms = Vec::new();
    for case in cases {
        tree.meter().work(1)?;
        let pattern = tree.text_pat(&case.name)?;
        let (statements, built) = decode_payload(tree, name, case, &tagged)?;
        let base = tree.local(&tagged)?;
        let done = tree.method(base, "done", vec![Tree::arg(built)])?;
        let body = tree.block(statements, Some(done))?;
        arms.push(Tree::arm(pattern, body));
    }
    let wildcard = tree.wildcard()?;
    let base = tree.local(&tagged)?;
    let refuse = tree.method(base, "refuse", Vec::new())?;
    arms.push(Tree::arm(wildcard, refuse));
    let base = tree.local(&tagged)?;
    let tag = tree.method(base, "name", Vec::new())?;
    let matched = tree.matching(tag, arms)?;
    tree.block(vec![open], Some(matched))
}

/// The statements that read a variant's payload from `tagged`, then the variant built from it.
fn decode_payload(
    tree: &mut Tree<'_, '_, '_, '_>,
    name: &str,
    case: &Case,
    tagged: &str,
) -> Result<(Vec<Stmt>, ExprId), CompilerError> {
    let variant = [name, case.name.as_str()];
    if !case.labels.is_empty() {
        let fields = tree.bind("fields")?;
        let base = tree.local(tagged)?;
        let labels = tree.method(base, "labels", Vec::new())?;
        let labels = tree.attempt(labels)?;
        let target = tree.binder(&fields)?;
        let bound = tree.let_(target, None, labels);
        let reads = labeled_reads(tree, &case.labels, &fields)?;
        return Ok((vec![bound], tree.call_path(&variant, reads)?));
    }
    if case.count == 1 {
        let base = tree.local(tagged)?;
        let payload = tree.method(base, "payload", Vec::new())?;
        let payload = tree.attempt(payload)?;
        return Ok((
            Vec::new(),
            tree.call_path(&variant, vec![Tree::arg(payload)])?,
        ));
    }
    if case.count == 0 {
        let base = tree.local(tagged)?;
        let unit = tree.method(base, "unit", Vec::new())?;
        let unit = tree.attempt(unit)?;
        return Ok((vec![tree.statement(unit)], tree.path(&variant)?));
    }
    let items = tree.bind("items")?;
    let base = tree.local(tagged)?;
    let count = tree.int(case.count as u64)?;
    let read = tree.method(base, "items", vec![Tree::arg(count)])?;
    let read = tree.attempt(read)?;
    let target = tree.binder(&items)?;
    let bound = tree.let_(target, None, read);
    let mut args = Vec::new();
    for index in 0..case.count {
        let base = tree.local(&items)?;
        let at = tree.int(index as u64)?;
        let item = tree.method(base, "item", vec![Tree::arg(at)])?;
        args.push(Tree::arg(tree.attempt(item)?));
    }
    Ok((vec![bound], tree.call_path(&variant, args)?))
}
