use crate::ast;
use crate::diagnostics::Diagnostic;
use crate::naming::{NameClass, canonicalize, is_canonical};

pub(super) fn check_module(module: &ast::Module, diagnostics: &mut Vec<Diagnostic>) {
    for item in &module.items {
        match item {
            ast::Item::Import(import) => {
                for segment in &import.path {
                    check_name(segment, NameClass::Snake, "module path", diagnostics);
                }
                if let Some(binding) = &import.binding {
                    check_name(binding, NameClass::Snake, "import binding", diagnostics);
                }
            }
            ast::Item::Struct(def) => {
                check_name(&def.name, NameClass::UpperCamel, "type", diagnostics);
                check_generics(&def.generics, diagnostics);
                for field in &def.fields {
                    check_name(&field.name, NameClass::Snake, "field", diagnostics);
                }
            }
            ast::Item::Enum(def) => {
                check_name(&def.name, NameClass::UpperCamel, "type", diagnostics);
                check_generics(&def.generics, diagnostics);
                for variant in &def.variants {
                    check_name(
                        &variant.name,
                        NameClass::UpperCamel,
                        "enum variant",
                        diagnostics,
                    );
                }
            }
            ast::Item::Fn(def) => {
                check_name(&def.name, NameClass::Snake, "function", diagnostics);
                check_generics(&def.generics, diagnostics);
            }
            ast::Item::Const(def) => {
                check_name(&def.name, NameClass::Snake, "module value", diagnostics);
            }
            ast::Item::Effect(def) => {
                for segment in &def.path {
                    check_name(segment, NameClass::Snake, "effect", diagnostics);
                }
            }
            ast::Item::Test(_) => {}
        }
    }

    for pat in &module.pats {
        if let ast::PatKind::Path {
            segments,
            args: None,
        } = &pat.kind
            && let [name] = segments.as_slice()
            && !name
                .text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
        {
            check_name(name, NameClass::Binder, "binding", diagnostics);
        }
    }
}

fn check_generics(generics: &[ast::GenericParam], diagnostics: &mut Vec<Diagnostic>) {
    for generic in generics {
        check_name(
            &generic.name,
            NameClass::UpperCamel,
            "generic parameter",
            diagnostics,
        );
    }
}

fn check_name(name: &ast::Name, class: NameClass, role: &str, diagnostics: &mut Vec<Diagnostic>) {
    check(&name.text, name.span, class, role, diagnostics);
}

fn check(
    name: &str,
    span: crate::span::Span,
    class: NameClass,
    role: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if is_canonical(name, class) {
        return;
    }
    let expected = match class {
        NameClass::Snake => "snake_case",
        NameClass::Binder => "snake_case with at most one leading underscore",
        NameClass::UpperCamel => "UpperCamel",
    };
    let message = match canonicalize(name, class) {
        Some(canonical) => {
            format!("`{name}` is not a canonical {role} name; use `{canonical}` ({expected})")
        }
        None => format!("`{name}` is not a canonical {role} name ({expected})"),
    };
    diagnostics.push(Diagnostic::error("noncanonical-name", span, message));
}
