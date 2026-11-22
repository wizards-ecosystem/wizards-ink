//! A canonical text form of what the syntax layer makes of a source, which the Wizzy frontend writes too.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::ast;
use crate::check;
use crate::check::types::ModuleId;
use crate::check::world::{self, TypeDef, World};
use crate::compiler_control::{CompilerError, publish_default};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::package::Packages;
use crate::project::{LoadError, ModuleData};
use crate::span::Span;
use crate::syntax::lexer::Lexed;
use crate::syntax::tree::{Child, NodeId, SyntaxTree};

/// The lexer's tokens, its diagnostics, and which of them were made inside which interpolation hole.
pub fn lexed(lexed: &Lexed) -> String {
    let mut text = String::new();
    for token in &lexed.tokens {
        line(
            &mut text,
            format_args!(
                "token {} {} {}",
                canonical(&format!("{:?}", token.kind)),
                token.span.start,
                token.span.end
            ),
        );
    }
    for diagnostic in &lexed.diagnostics {
        write_diagnostic(&mut text, diagnostic);
    }
    for (index, brace) in &lexed.holes {
        line(&mut text, format_args!("inside {index} {brace}"));
    }
    for (brace, parent) in &lexed.hole_parents {
        match parent {
            Some(parent) => line(&mut text, format_args!("hole {brace} {parent}")),
            None => line(&mut text, format_args!("hole {brace} -")),
        }
    }
    text
}

/// The tree from its root, depth first: a node, its token and node children in order, then `end`. No node
/// is named by its index, so how a tree numbers its nodes is its own affair.
pub fn parsed(tree: &SyntaxTree, diagnostics: &[Diagnostic]) -> String {
    let mut text = String::new();
    write_node(&mut text, tree, tree.root);
    for diagnostic in diagnostics {
        write_diagnostic(&mut text, diagnostic);
    }
    text
}

/// The formatter's canonical text as one quoted line, or `format refused` where it formats nothing.
pub fn formatted(text: Option<&str>) -> String {
    match text {
        Some(text) => format!("format {}\n", quoted(text)),
        None => "format refused\n".to_string(),
    }
}

/// Each program module's outline, in load order: its name and path relative to `root`, the items its own text writes,
/// its imports, the names they bind, and the diagnostics a check shows for it up to name registration and
/// import resolution, by span with repeats removed. Standard modules are the same in every program and are
/// left out, though an import may bind one.
pub fn outline(modules: &[ModuleData], root: &str) -> Result<String, CompilerError> {
    publish_default(|request| {
        let budget = request.control();
        let named: Vec<(String, &ast::Module)> = modules
            .iter()
            .map(|module| (module.name.clone(), module.ast()))
            .collect();
        let prelude = modules
            .iter()
            .position(ModuleData::is_prelude)
            .ok_or(CompilerError::Invalidated)?;
        let mut standard_modules = [None; crate::standard::MODULE_COUNT];
        for (at, source) in standard_modules.iter_mut().zip(crate::standard::MODULES) {
            *at = modules
                .iter()
                .position(|module| module.is_standard() && module.name == source.name);
        }
        let scopes: Vec<_> = modules
            .iter()
            .flat_map(|module| module.package.iter().cloned())
            .collect();
        let packages = (!scopes.is_empty()).then(|| Arc::new(Packages::of(scopes)));
        let standard = check::StandardModules {
            prelude,
            modules: standard_modules,
            packages: packages.as_ref(),
        };
        let (world, outlined) = check::outline(budget, &named, standard)?;
        let mut text = String::new();
        for (index, (module, mut outlined)) in modules.iter().zip(outlined).enumerate() {
            if module.is_standard() {
                continue;
            }
            let path = module.path.strip_prefix(root).unwrap_or(&module.path);
            line(
                &mut text,
                format_args!(
                    "module {} {}",
                    module.name,
                    quoted(path.trim_start_matches(['/', '\\']))
                ),
            );
            let ast = module.ast();
            for item in ast.written_items() {
                if (item_span(item).start as usize) < module.source.len() {
                    write_item(&mut text, item);
                }
            }
            let id = ModuleId(u32::try_from(index + world::STD_MODULES).expect("a module id"));
            write_bindings(&mut text, &world, id);
            let mut diagnostics = module.syntax_diagnostics();
            diagnostics.append(&mut outlined);
            for diagnostic in &mut diagnostics {
                diagnostic.span = ast.shown_span(diagnostic.span);
            }
            diagnostics.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
            diagnostics.dedup_by(|later, kept| {
                later.code == kept.code && later.span == kept.span && later.message == kept.message
            });
            for diagnostic in &diagnostics {
                write_diagnostic(&mut text, diagnostic);
            }
        }
        Ok(text)
    })
}

/// A program that did not load, as the outline dump writes it in place of its modules.
pub fn load_error(error: &LoadError) -> String {
    format!(
        "error {} {} {}\n",
        error.code,
        quoted(&error.path),
        quoted(&error.message)
    )
}

fn item_span(item: &ast::Item) -> Span {
    match item {
        ast::Item::Import(import) => import.span,
        ast::Item::Struct(def) => def.span,
        ast::Item::Enum(def) => def.span,
        ast::Item::Fn(def) => def.span,
        ast::Item::Const(def) => def.span,
        ast::Item::Test(def) => def.span,
        ast::Item::Effect(def) => def.span,
        ast::Item::Interface(def) => def.span,
        ast::Item::Conform(def) => def.span,
        ast::Item::Foreign(def) => def.span,
    }
}

fn write_item(text: &mut String, item: &ast::Item) {
    let visibility = |public: bool| if public { "pub" } else { "private" };
    let joined = |names: &[ast::Name]| {
        names
            .iter()
            .map(|name| name.text.as_str())
            .collect::<Vec<_>>()
            .join(".")
    };
    let (kind, name, shown, span) = match item {
        ast::Item::Import(import) => {
            let binding = import
                .binding
                .as_ref()
                .map_or("-", |binding| binding.text.as_str());
            line(
                text,
                format_args!(
                    "import {} {binding} {} {}",
                    joined(&import.path[..]),
                    import.span.start,
                    import.span.end
                ),
            );
            return;
        }
        ast::Item::Struct(def) => (
            if def.resource { "resource" } else { "struct" },
            def.name.text.clone(),
            if def.opaque {
                "opaque"
            } else {
                visibility(def.public)
            },
            def.span,
        ),
        ast::Item::Enum(def) => (
            "enum",
            def.name.text.clone(),
            if def.opaque {
                "opaque"
            } else {
                visibility(def.public)
            },
            def.span,
        ),
        ast::Item::Fn(def) => (
            if def.conformance.is_some() {
                "member"
            } else {
                "fn"
            },
            def.name.text.clone(),
            visibility(def.public),
            def.span,
        ),
        ast::Item::Const(def) => (
            "let",
            def.name.text.clone(),
            visibility(def.public),
            def.span,
        ),
        ast::Item::Test(def) => ("test", def.name.clone(), "private", def.span),
        ast::Item::Effect(def) => (
            "effect",
            joined(&def.path[..]),
            visibility(def.public),
            def.span,
        ),
        ast::Item::Interface(def) => (
            "interface",
            def.name.text.clone(),
            visibility(def.public),
            def.span,
        ),
        ast::Item::Conform(def) => ("conform", joined(&def.target[..]), "private", def.span),
        ast::Item::Foreign(def) => (
            match def.kind {
                ast::ForeignKind::Binding => "binding",
                ast::ForeignKind::Component => "component",
            },
            def.name.text.clone(),
            visibility(def.public),
            def.span,
        ),
    };
    line(
        text,
        format_args!(
            "item {kind} {} {shown} {} {}",
            quoted(&name),
            span.start,
            span.end
        ),
    );
}

/// What each import of `module` binds, by name: a module, a type or an interface of another module, or
/// nothing when the import could not be resolved.
fn write_bindings(text: &mut String, world: &World, module: ModuleId) {
    let info = world.module(module);
    let mut bound = Vec::new();
    for (alias, id) in &info.imports {
        bound.push((alias.clone(), format!("module {}", world.module(*id).name)));
    }
    for (alias, def) in &info.types {
        let (owner, name) = match def {
            TypeDef::Struct(id) => (world.struct_info(*id).module, &world.struct_info(*id).name),
            TypeDef::Enum(id) => (world.enum_info(*id).module, &world.enum_info(*id).name),
        };
        if owner != module {
            bound.push((
                alias.clone(),
                format!("type {}.{name}", world.module(owner).name),
            ));
        }
    }
    for (alias, id) in &info.interfaces {
        let interface = world.interface_info(*id);
        if interface.module != module {
            bound.push((
                alias.clone(),
                format!(
                    "interface {}.{}",
                    world.module(interface.module).name,
                    interface.name
                ),
            ));
        }
    }
    for alias in &info.marked_imports {
        bound.push((alias.clone(), "nothing".to_string()));
    }
    bound.sort();
    for (alias, target) in bound {
        line(text, format_args!("binds {alias} {target}"));
    }
}

fn write_node(text: &mut String, tree: &SyntaxTree, id: NodeId) {
    let node = tree.node(id);
    line(
        text,
        format_args!(
            "node {} {} {}",
            canonical(&format!("{:?}", node.kind)),
            node.span.start,
            node.span.end
        ),
    );
    for child in &node.children {
        match child {
            Child::Node(id) => write_node(text, tree, *id),
            Child::Token(index) => line(text, format_args!("token {index}")),
        }
    }
    text.push_str("end\n");
}

fn line(text: &mut String, arguments: std::fmt::Arguments<'_>) {
    let _ = text.write_fmt(arguments);
    text.push('\n');
}

fn write_diagnostic(text: &mut String, diagnostic: &Diagnostic) {
    let severity = match diagnostic.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    };
    line(
        text,
        format_args!(
            "diagnostic {severity} {} {} {} {}",
            diagnostic.code,
            diagnostic.span.start,
            diagnostic.span.end,
            quoted(&diagnostic.message)
        ),
    );
    for label in &diagnostic.labels {
        line(
            text,
            format_args!(
                "label {} {} {}",
                label.span.start,
                label.span.end,
                quoted(&label.message)
            ),
        );
    }
    for fixit in &diagnostic.fixits {
        let applicability = match fixit.applicability {
            Applicability::MachineApplicable => "machine",
            Applicability::MaybeIncorrect => "maybe",
        };
        line(
            text,
            format_args!("fixit {applicability} {}", quoted(&fixit.message)),
        );
        for edit in &fixit.edits {
            line(
                text,
                format_args!(
                    "edit {} {} {}",
                    edit.span.start,
                    edit.span.end,
                    quoted(&edit.replacement)
                ),
            );
        }
    }
}

/// A kind's name as a Wizzy enum variant spells it: no capital directly after another (`LParen` is `Lparen`).
fn canonical(name: &str) -> String {
    let mut previous_upper = false;
    name.chars()
        .map(|character| {
            let shown = if previous_upper {
                character.to_ascii_lowercase()
            } else {
                character
            };
            previous_upper = character.is_ascii_uppercase();
            shown
        })
        .collect()
}

/// Text between quotes, with only the quote, the backslash and control characters escaped.
fn quoted(message: &str) -> String {
    let mut text = String::from("\"");
    for character in message.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            character if (character as u32) < 0x20 || character as u32 == 0x7f => {
                let _ = write!(text, "\\u{{{:X}}}", character as u32);
            }
            character => text.push(character),
        }
    }
    text.push('"');
    text
}
