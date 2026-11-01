use crate::ast::{ExprKind, Item, Module, StrPart};
use crate::span::Span;

fn lowered(source: &str) -> Module {
    let lowered = crate::lower::lower(source).unwrap();
    assert!(lowered.diagnostics.is_empty(), "{:?}", lowered.diagnostics);
    lowered.module.clone()
}

fn derived_functions(module: &Module) -> Vec<&str> {
    module
        .derived_items()
        .iter()
        .filter_map(|item| match item {
            Item::Fn(def) => Some(def.name.text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn each_struct_and_enum_derives_one_codec_block_after_the_written_items() {
    let source = "import std.json\n\nstruct Point {\n    x: Int as \"left\"\n}\n\nenum Shape {\n    Dot\n    Disc(radius: Float)\n}\n\nfn main() {}\n";
    let module = lowered(source);
    assert_eq!(module.written_items().len(), 4);
    let blocks = module
        .derived_items()
        .iter()
        .filter(|item| matches!(item, Item::Conform(_)))
        .count();
    assert_eq!(blocks, 2);
    assert_eq!(
        derived_functions(&module),
        [
            "encode",
            "decode",
            "absent",
            "emits_null",
            "encode",
            "decode",
            "absent",
            "emits_null",
        ]
    );
    let derived = module.derived.expect("derived codecs");
    assert_eq!(derived.text.start as usize, source.len() + 1);
    for item in module.derived_items() {
        if let Item::Fn(def) = item {
            assert!(def.span.start >= derived.text.start);
            assert!(module.expr(def.body).span.end <= derived.text.end);
        }
    }
}

#[test]
fn a_resource_and_an_opaque_type_derive_no_codec() {
    let module = lowered(
        "import std.json\n\nresource Conn {\n    name: String\n}\n\npub opaque struct Token {\n    secret: String\n}\n",
    );
    assert!(module.derived.is_none());
    assert!(module.derived_items().is_empty());
}

#[test]
fn a_derived_span_is_shown_at_the_declaration_it_came_from() {
    let source = "import std.json\n\nstruct Point {\n    x: Int\n}\n\nenum Shape {\n    Dot\n}\n";
    let module = lowered(source);
    let mut shown = Vec::new();
    for item in module.derived_items() {
        if let Item::Fn(def) = item {
            shown.push(module.shown_span(module.expr(def.body).span));
        }
    }
    let point = Span::new(24, 29);
    let shape = Span::new(51, 56);
    assert_eq!(&source[24..29], "Point");
    assert_eq!(&source[51..56], "Shape");
    assert_eq!(
        shown,
        [point, point, point, point, shape, shape, shape, shape]
    );
    let written = Span::new(17, 23);
    assert_eq!(module.shown_span(written), written);
}

#[test]
fn a_module_that_does_not_import_std_json_derives_no_codec() {
    let module = lowered("struct Point {\n    x: Int\n}\n");
    assert!(module.derived.is_none());
    let typed = lowered("import std.json.Value\n\nstruct Point {\n    x: Int\n}\n");
    assert!(typed.derived.is_some());
}

fn checked_codes(source: &str) -> Vec<&'static str> {
    let module = crate::project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    crate::project::check_modules(&modules, 0)
        .unwrap()
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|diagnostic| diagnostic.code))
        .collect()
}

#[test]
fn an_empty_enum_derives_a_codec_with_no_match_on_its_value() {
    let source = "import std.json\n\nenum Empty {}\n\nstruct Holder {\n    empty: Empty?\n}\n\nfn main() {}\n";
    let module = lowered(source);
    let matches = module
        .exprs
        .iter()
        .filter(|expr| matches!(expr.kind, ExprKind::Match { .. }))
        .filter(|expr| module.is_derived_span(expr.span))
        .count();
    assert_eq!(matches, 1);
    assert_eq!(checked_codes(source), [] as [&str; 0]);
}

#[test]
fn a_hidden_character_in_an_external_name_reaches_the_codec_as_an_escape() {
    let source = "import std.json\n\nstruct Spaced {\n    joined: Int as \"a\u{200B}b\"\n}\n\nenum Tagged {\n    Marked(mark: Int as \"c\u{2028}d\")\n}\n\nfn main() {}\n";
    let module = lowered(source);
    for key in ["a\u{200B}b", "c\u{2028}d"] {
        let keys = module
            .exprs
            .iter()
            .filter(|expr| module.is_derived_span(expr.span))
            .filter(|expr| match &expr.kind {
                ExprKind::Str(parts) => {
                    matches!(parts.as_slice(), [StrPart::Text(text)] if text == key)
                }
                _ => false,
            })
            .count();
        assert_eq!(keys, 2, "{key:?}");
    }
    assert_eq!(checked_codes(source), [] as [&str; 0]);
}
