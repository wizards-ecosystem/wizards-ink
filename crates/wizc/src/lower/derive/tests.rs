use crate::ast::{Item, Module};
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
    let source = "struct Point {\n    x: Int as \"left\"\n}\n\nenum Shape {\n    Dot\n    Disc(radius: Float)\n}\n\nfn main() {}\n";
    let module = lowered(source);
    assert_eq!(module.written_items().len(), 3);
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
        "resource Conn {\n    name: String\n}\n\npub opaque struct Token {\n    secret: String\n}\n",
    );
    assert!(module.derived.is_none());
    assert!(module.derived_items().is_empty());
}

#[test]
fn a_derived_span_is_shown_at_the_declaration_it_came_from() {
    let source = "struct Point {\n    x: Int\n}\n\nenum Shape {\n    Dot\n}\n";
    let module = lowered(source);
    let mut shown = Vec::new();
    for item in module.derived_items() {
        if let Item::Fn(def) = item {
            shown.push(module.shown_span(module.expr(def.body).span));
        }
    }
    let point = Span::new(7, 12);
    let shape = Span::new(34, 39);
    assert_eq!(&source[7..12], "Point");
    assert_eq!(&source[34..39], "Shape");
    assert_eq!(
        shown,
        [point, point, point, point, shape, shape, shape, shape]
    );
    let written = Span::new(0, 6);
    assert_eq!(module.shown_span(written), written);
}
