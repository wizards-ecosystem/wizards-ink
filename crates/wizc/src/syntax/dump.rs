//! A canonical text form of what the syntax layer makes of a source, which the Wizzy frontend writes too.

use std::fmt::Write as _;
use std::sync::Arc;

use crate::ast;
use crate::check;
use crate::check::effects::EffectSet;
use crate::check::traits::TraitSet;
use crate::check::types::{self, TypeNames, WithParams};
use crate::check::world::{self, BoundWitness, ParamSig, TypeDef, World};
use crate::compiler_control::{CompilerError, publish_default};
use crate::diagnostics::{Applicability, Diagnostic, Severity};
use crate::package::Packages;
use crate::project::{LoadError, ModuleData};
use crate::syntax::lexer::Lexed;
use crate::syntax::tree::{Child, NodeId, SyntaxTree};
use wizir::ids::{EnumId, ModuleId, StructId};
use wizir::span::Span;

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
    let (world, outlined) = declared(modules, check::outline)?;
    let mut text = String::new();
    for (index, (module, mut outlined)) in modules.iter().zip(outlined).enumerate() {
        if module.is_standard() {
            continue;
        }
        let path = module.path.strip_prefix(root).unwrap_or(&module.path);
        let path = path.trim_start_matches(['/', '\\']);
        let path = if cfg!(windows) {
            std::borrow::Cow::Owned(path.replace('\\', "/"))
        } else {
            std::borrow::Cow::Borrowed(path)
        };
        line(
            &mut text,
            format_args!("module {} {}", module.name, quoted(&path)),
        );
        let ast = module.ast();
        for (at, item) in ast.items.iter().enumerate() {
            if !ast.is_generated_item(at) {
                write_item(&mut text, item);
            }
        }
        let id =
            ModuleId(u32::try_from(index + wizir::language::std_modules()).expect("a module id"));
        write_bindings(&mut text, &world, id);
        let mut diagnostics = module.syntax_diagnostics();
        diagnostics.append(&mut outlined);
        write_shown(&mut text, diagnostics);
    }
    Ok(text)
}

/// Each program module's resolved signatures, in declaration order: every struct with its fields,
/// enum with its variants, function, constant, interface with its requirements, and conformance,
/// each type written as diagnostics write it, then the diagnostics a check shows for the module once
/// its signatures are resolved, by span with repeats removed.
pub fn signatures(modules: &[ModuleData]) -> Result<String, CompilerError> {
    let (world, declared) = declared(modules, check::signatures)?;
    let mut text = String::new();
    for (index, (module, mut found)) in modules.iter().zip(declared).enumerate() {
        if module.is_standard() {
            continue;
        }
        line(&mut text, format_args!("module {}", module.name));
        let id =
            ModuleId(u32::try_from(index + wizir::language::std_modules()).expect("a module id"));
        write_signatures(&mut text, &world, id);
        let mut diagnostics = module.syntax_diagnostics();
        diagnostics.append(&mut found);
        write_shown(&mut text, diagnostics);
    }
    Ok(text)
}

/// Each program module's checked bodies: the type of every expression and pattern by span, each
/// written as diagnostics write it with the type parameters of the innermost function around it,
/// sorted with repeats removed, then each constant's place in the evaluation order among the
/// program's constants, the entry's ABI in the entry module, and every diagnostic the check shows
/// for the module.
pub fn bodies(modules: &[ModuleData], entry: usize) -> Result<String, CompilerError> {
    let checked = crate::project::check_modules(modules, entry)?;
    let world = checked.world();
    let program_order = checked.const_order().iter().filter(|id| {
        let module = world.const_info(**id).module.0 as usize - wizir::language::std_modules();
        !modules[module].is_standard()
    });
    let mut places = vec![None; world.consts.len()];
    for (place, id) in program_order.enumerate() {
        places[id.0 as usize] = Some(place);
    }
    let mut text = String::new();
    for (index, module) in modules.iter().enumerate() {
        if module.is_standard() {
            continue;
        }
        line(&mut text, format_args!("module {}", module.name));
        let id =
            ModuleId(u32::try_from(index + wizir::language::std_modules()).expect("a module id"));
        let ast = module.ast();
        let tables = checked.tables(id);
        let functions: Vec<&world::FnInfo> =
            world.fns.iter().filter(|info| info.module == id).collect();
        let shown = |kind: &'static str, span: Span, ty: &types::Ty| {
            let params = functions
                .iter()
                .filter(|info| info.span.start <= span.start && span.end <= info.span.end)
                .min_by_key(|info| info.span.end - info.span.start)
                .map_or(&[][..], |info| info.generic_names.as_slice());
            let names = WithParams {
                names: world,
                params,
            };
            (span.start, span.end, kind, types::display(ty, &names))
        };
        let mut typed = body_lines(world, ast, tables, &shown);
        typed.extend(mark_lines(ast, tables));
        typed.sort();
        typed.dedup();
        for (start, end, kind, ty) in typed {
            line(&mut text, format_args!("{kind} {start} {end} {ty}"));
        }
        write_checked(&mut text, &checked, &places, (id, index == entry), ast);
        let mut diagnostics = module.syntax_diagnostics();
        diagnostics.extend(tables.diagnostics.iter().cloned());
        write_shown(&mut text, diagnostics);
    }
    Ok(text)
}

/// A module's constants by their place in the evaluation order, the entry's ABI when the module
/// holds the entry, and the effects its functions and tests exercise.
fn write_checked(
    text: &mut String,
    checked: &check::Checked,
    places: &[Option<usize>],
    (id, holds_entry): (ModuleId, bool),
    ast: &ast::Module,
) {
    let world = checked.world();
    for (info, place) in world.consts.iter().zip(places) {
        if info.module == id
            && let Some(place) = place
        {
            line(text, format_args!("order {} {place}", info.name));
        }
    }
    if holds_entry && let Some(main) = checked.main_entry() {
        let abi = match main.abi {
            wizir::ids::MainAbi::Ambient => "ambient",
            wizir::ids::MainAbi::RootCaps => "caps",
        };
        line(text, format_args!("main {abi}"));
    }
    write_effects(text, world, checked.effects(), ast, id);
}

/// Each written function of a module by its name and each test by its item, with the ground set its
/// body exercises as a canonical clause, `-` for none.
fn write_effects(
    text: &mut String,
    world: &World,
    analysis: &check::effects::EffectAnalysis,
    ast: &ast::Module,
    module: ModuleId,
) {
    let shown = |ground: &EffectSet| match world.effects.clause(ground) {
        clause if clause.is_empty() => "-".to_string(),
        clause => clause,
    };
    let functions = world.fns.iter().zip(&analysis.fns).filter(|(info, _)| {
        info.module == module
            && !ast.is_generated_expr(info.body)
            && !ast.is_wrapper_expr(info.body)
    });
    let tests = world
        .tests
        .iter()
        .zip(&analysis.tests)
        .filter(|(info, _)| info.module == module);
    let mut spanned: Vec<_> = functions
        .map(|(info, found)| (info.name_span, shown(&found.ground)))
        .chain(tests.map(|(info, found)| (info.span, shown(&found.ground))))
        .map(|(span, clause)| (span.start, span.end, clause))
        .collect();
    spanned.sort();
    for (start, end, clause) in spanned {
        line(text, format_args!("effects {start} {end} {clause}"));
    }
}

/// What a name read as a value resolved to, as the body dump writes it; a local or capture by kind
/// alone, since the two compilers number frames apart.
fn name_text(world: &World, name: check::NameRes) -> String {
    match name {
        check::NameRes::Local(_) => "local".to_string(),
        check::NameRes::Capture(_) => "capture".to_string(),
        check::NameRes::Const(id) => format!("const {}", world.const_info(id).name),
        check::NameRes::Fn(id) => format!("fn {}", world.fn_info(id).name),
        check::NameRes::Builtin(id) => format!("builtin {}", world.builtin(id).written.name),
        check::NameRes::Variant(id, variant) => variant_text(world, id, variant),
        check::NameRes::StructCtor(id) => format!("new {}", world.struct_info(id).name),
    }
}

fn variant_text(world: &World, id: wizir::ids::EnumId, variant: u32) -> String {
    let info = world.enum_info(id);
    format!(
        "variant {}.{}",
        info.name, info.variants[variant as usize].0
    )
}

/// What a pattern resolved to, as the body dump writes it: a binding by the name it binds, `_`
/// for a wildcard, nothing for a refused tuple; a variant or struct by name.
fn matched_text(world: &World, kind: &ast::PatKind, found: &check::PatRes) -> String {
    match found {
        check::PatRes::Binding(_) => match kind {
            ast::PatKind::Path { segments, .. } if segments.len() == 1 => {
                format!("bind {}", segments[0].text)
            }
            ast::PatKind::Wildcard(_) => "bind _".to_string(),
            _ => "bind".to_string(),
        },
        check::PatRes::Variant {
            enumeration,
            variant,
            ..
        } => variant_text(world, *enumeration, *variant),
        check::PatRes::Struct { id, .. } => format!("struct {}", world.struct_info(*id).name),
    }
}

/// A body dump line: its span, its kind and what it says.
type BodyLine = (u32, u32, &'static str, String);

/// Every typed node of a module's bodies by span: its type, what a name or call resolved to, each
/// closure and pattern, each field read's index, each index's kind and each `for` loop's held
/// iterable, read from the innermost frame around it.
fn body_lines(
    world: &World,
    ast: &ast::Module,
    tables: &check::ModuleTables,
    shown: &dyn Fn(&'static str, Span, &types::Ty) -> BodyLine,
) -> Vec<BodyLine> {
    let spanned = |kind: &'static str, expr: &wizir::ids::ExprId, text: String| {
        let span = ast.expr(*expr).span;
        (span.start, span.end, kind, text)
    };
    let typed = tables
        .expr_tys
        .iter()
        .filter(|(expr, _)| !ast.is_generated_expr(**expr))
        .map(|(expr, ty)| shown("expr", ast.expr(*expr).span, ty))
        .chain(
            tables
                .pat_tys
                .iter()
                .filter(|(pat, _)| !ast.is_generated_pat(**pat))
                .map(|(pat, ty)| shown("pat", ast.pat(*pat).span, ty)),
        )
        .chain(
            tables
                .name_resolutions
                .iter()
                .filter(|(expr, _)| !ast.is_generated_expr(**expr))
                .map(|(expr, name)| spanned("name", expr, name_text(world, *name))),
        )
        .chain(
            tables
                .call_resolutions
                .iter()
                .filter(|(expr, _)| !ast.is_generated_expr(**expr))
                .map(|(expr, call)| spanned("call", expr, call_text(world, call))),
        )
        .chain(
            tables
                .closures
                .iter()
                .filter(|(expr, _)| !ast.is_generated_expr(**expr))
                .map(|(expr, closure)| spanned("closure", expr, closure_text(closure))),
        )
        .chain(
            tables
                .pattern_resolutions
                .iter()
                .filter(|(pat, _)| !ast.is_generated_pat(**pat))
                .map(|(pat, found)| {
                    let span = ast.pat(*pat).span;
                    let text = matched_text(world, &ast.pat(*pat).kind, found);
                    (span.start, span.end, "match", text)
                }),
        );
    let fields = tables
        .field_resolutions
        .iter()
        .filter(|(expr, _)| !ast.is_generated_expr(**expr))
        .map(|(expr, field)| spanned("field", expr, field.to_string()));
    let indexes = tables
        .index_kind
        .iter()
        .filter(|(expr, _)| !ast.is_generated_expr(**expr))
        .map(|(expr, kind)| spanned("index", expr, index_text(*kind).to_string()));
    let iterations = tables
        .iter_slots
        .iter()
        .filter(|(expr, _)| !ast.is_generated_expr(**expr))
        .filter_map(|(expr, slot)| {
            let span = ast.expr(*expr).span;
            let frame = tables
                .bodies
                .iter()
                .map(|(body, info)| (ast.expr(*body).span, info))
                .filter(|(at, _)| at.start <= span.start && span.end <= at.end)
                .min_by_key(|(at, _)| at.end - at.start)?;
            let held = frame.1.slot_tys.get(*slot as usize)?;
            Some(shown("iterate", span, held))
        });
    typed
        .chain(fields)
        .chain(indexes)
        .chain(iterations)
        .collect()
}

/// The nodes of a module's bodies a fact marks, by span: each linear expression and pattern, each
/// float operation, each `?.` that flattens and each hole that owes a value.
fn mark_lines(ast: &ast::Module, tables: &check::ModuleTables) -> Vec<BodyLine> {
    let marked = |kind: &'static str, span: Span| (span.start, span.end, kind, String::new());
    let shown = |expr: &wizir::ids::ExprId| !ast.is_generated_expr(*expr);
    let linear = tables.linear_exprs.keys().copied().filter(shown);
    let patterns = tables
        .linear_pats
        .keys()
        .filter(|pat| !ast.is_generated_pat(**pat));
    let floats = tables.float_exprs.iter().copied().filter(shown);
    let flattens = tables
        .opt_flatten
        .iter()
        .filter(|(expr, flattens)| **flattens && shown(expr))
        .map(|(expr, _)| *expr);
    let owed = tables.hole_owed.iter().copied().filter(shown);
    linear
        .map(|expr| marked("linear", ast.expr(expr).span))
        .chain(patterns.map(|pat| marked("linear", ast.pat(*pat).span)))
        .chain(floats.map(|expr| marked("float", ast.expr(expr).span)))
        .chain(flattens.map(|expr| marked("flatten", ast.expr(expr).span)))
        .chain(owed.map(|expr| marked("owed", ast.expr(expr).span)))
        .collect()
}

fn index_text(kind: check::IndexKind) -> &'static str {
    match kind {
        check::IndexKind::ListIndex => "list",
        check::IndexKind::ListSlice => "slice",
        check::IndexKind::MapKey => "map",
        check::IndexKind::Slot => "slot",
        check::IndexKind::Node => "node",
        check::IndexKind::Link => "link",
    }
}

/// Whether a closure escapes, how many captures it holds and which it shares on in cells, as the
/// body dump writes it; its own slots are numbered apart in the two compilers.
fn closure_text(closure: &check::ClosureInfo) -> String {
    let mut shared: Vec<u32> = closure.capture_cells.iter().copied().collect();
    shared.sort_unstable();
    let shared: Vec<String> = shared.iter().map(ToString::to_string).collect();
    let kind = if closure.escaping { "escaping" } else { "lent" };
    format!(
        "{kind} captures={} cells={}",
        closure.captures.len(),
        shared.join(",")
    )
}

/// What a call reaches and where each parameter's value comes from, as the body dump writes it.
fn call_text(world: &World, call: &check::CallRes) -> String {
    let mut text = match call.target {
        check::CallTarget::Fn(id) => format!("fn {}", world.fn_info(id).name),
        check::CallTarget::Builtin(id) => format!("builtin {}", world.builtin(id).written.name),
        check::CallTarget::StructCtor(id) => format!("new {}", world.struct_info(id).name),
        check::CallTarget::StructUpdate(id) => format!("update {}", world.struct_info(id).name),
        check::CallTarget::Variant(id, variant) => variant_text(world, id, variant),
        check::CallTarget::Value => "value".to_string(),
        check::CallTarget::Requirement {
            interface,
            requirement,
            ..
        } => {
            let info = world.interface_info(interface);
            format!(
                "requirement {}.{}",
                info.name, info.requirements[requirement as usize].name
            )
        }
    };
    for source in &call.args {
        match source {
            check::ArgSource::Receiver => text.push_str(" r"),
            check::ArgSource::Given(at) => {
                let _ = write!(text, " g{at}");
            }
            check::ArgSource::Default(_) => text.push_str(" d"),
        }
    }
    text
}

/// A declaration phase of stage 0's checker run over `modules`, with the prelude and the standard
/// modules where the loader placed them.
fn declared<T>(
    modules: &[ModuleData],
    phase: impl FnOnce(
        &dyn crate::compiler_control::budget::Budget,
        &[(String, &ast::Module)],
        check::StandardModules<'_>,
    ) -> Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    publish_default(|request| {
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
            session: false,
        };
        phase(request.control(), &named, standard)
    })
}

/// The diagnostics a check shows for a module, sorted by span, with a diagnostic equal to the one before it removed.
fn write_shown(text: &mut String, mut diagnostics: Vec<Diagnostic>) {
    diagnostics.sort_by_key(|diagnostic| (diagnostic.span.start, diagnostic.span.end));
    diagnostics.dedup_by(|later, kept| {
        later.code == kept.code && later.span == kept.span && later.message == kept.message
    });
    for diagnostic in &diagnostics {
        write_diagnostic(text, diagnostic);
    }
}

fn write_signatures(text: &mut String, world: &World, module: ModuleId) {
    write_structs(text, world, module);
    write_enums(text, world, module);
    write_fns(text, world, module);
    write_consts(text, world, module);
    write_interfaces(text, world, module);
    write_conformances(text, world, module);
}

fn visibility(public: bool) -> &'static str {
    if public { "pub" } else { "private" }
}

fn write_structs(text: &mut String, world: &World, module: ModuleId) {
    for (index, info) in world
        .structs
        .iter()
        .enumerate()
        .filter(|(_, info)| info.module == module)
    {
        let names = WithParams {
            names: world,
            params: &info.generic_names,
        };
        let kind = if info.resource { "resource" } else { "struct" };
        let hidden = if info.opaque { " opaque" } else { "" };
        line(
            text,
            format_args!(
                "{kind} {}{} {}{hidden}",
                info.name,
                generics(world, &info.generic_names, &info.bounds, &[]),
                visibility(info.public)
            ),
        );
        for (name, ty) in &info.fields {
            line(
                text,
                format_args!("  field {name} {}", types::display(ty, &names)),
            );
        }
        let id = StructId(u32::try_from(index).expect("a struct id"));
        write_holds(
            text,
            world,
            |args| types::Ty::Struct(id, args),
            &info.generic_names,
            info.close,
        );
    }
}

/// What a definition can hold, how it is released, and the span of its `close`: the parameters a
/// resource reaches through are found with every argument a parameter, and whether it always
/// reaches one and its release with every argument an `Int`.
fn write_holds(
    text: &mut String,
    world: &World,
    instance: impl Fn(Vec<types::Ty>) -> types::Ty,
    generic_names: &[String],
    close: Option<wizir::ids::Close>,
) {
    let count = u32::try_from(generic_names.len()).expect("a parameter count");
    let ground = instance(vec![types::Ty::Int; generic_names.len()]);
    let mut parts = Vec::new();
    if world.holds_resource_with_bounds(&ground, &[]) {
        parts.push("resource".to_string());
    }
    for param in world.cleanup_params(&instance((0..count).map(types::Ty::Param).collect())) {
        parts.push(
            generic_names
                .get(param as usize)
                .cloned()
                .unwrap_or_else(|| param.to_string()),
        );
    }
    if !parts.is_empty() {
        line(text, format_args!("  holds {}", parts.join(", ")));
    }
    match world.cleanup_hold(&ground) {
        world::CleanupHold::None => {}
        world::CleanupHold::Tested => line(text, format_args!("  release tested")),
        world::CleanupHold::Lexical => line(text, format_args!("  release lexical")),
    }
    match close {
        Some(wizir::ids::Close::Fn(id)) => {
            let span = world.fns[id.0 as usize].span;
            line(text, format_args!("  close {} {}", span.start, span.end));
        }
        Some(wizir::ids::Close::Builtin(_)) => line(text, format_args!("  close built-in")),
        None => {}
    }
}

fn write_enums(text: &mut String, world: &World, module: ModuleId) {
    for (index, info) in world
        .enums
        .iter()
        .enumerate()
        .filter(|(_, info)| info.module == module)
    {
        let names = WithParams {
            names: world,
            params: &info.generic_names,
        };
        let hidden = if info.opaque { " opaque" } else { "" };
        line(
            text,
            format_args!(
                "enum {}{} {}{hidden}",
                info.name,
                generics(world, &info.generic_names, &info.bounds, &[]),
                visibility(info.public)
            ),
        );
        for (index, (name, payload)) in info.variants.iter().enumerate() {
            let labels = info.labels.get(index).map_or(&[][..], Vec::as_slice);
            let parts: Vec<String> = payload
                .iter()
                .enumerate()
                .map(|(at, ty)| match labels.get(at) {
                    Some(label) => format!("{label}: {}", types::display(ty, &names)),
                    None => types::display(ty, &names),
                })
                .collect();
            if parts.is_empty() {
                line(text, format_args!("  variant {name}"));
            } else {
                line(text, format_args!("  variant {name}({})", parts.join(", ")));
            }
        }
        let id = EnumId(u32::try_from(index).expect("an enum id"));
        write_holds(
            text,
            world,
            |args| types::Ty::Enum(id, args),
            &info.generic_names,
            None,
        );
    }
}

fn write_fns(text: &mut String, world: &World, module: ModuleId) {
    for info in world.fns.iter().filter(|info| info.module == module) {
        let names = WithParams {
            names: world,
            params: &info.generic_names,
        };
        let kind = if info.conformance.is_some() {
            "member"
        } else {
            "fn"
        };
        line(
            text,
            format_args!(
                "{kind} {}{}({}) -> {}{} {}",
                info.name,
                generics(world, &info.generic_names, &info.bounds, &info.witnesses),
                params(&info.params, &names),
                types::display(&info.return_type, &names),
                uses(world, &info.declared_effects),
                visibility(info.public)
            ),
        );
    }
}

fn write_consts(text: &mut String, world: &World, module: ModuleId) {
    for info in world.consts.iter().filter(|info| info.module == module) {
        let ty = info
            .annotation
            .as_ref()
            .map_or_else(|| "-".to_string(), |ty| types::display(ty, world));
        line(
            text,
            format_args!("let {} {ty} {}", info.name, visibility(info.public)),
        );
    }
}

fn write_interfaces(text: &mut String, world: &World, module: ModuleId) {
    for info in world.interfaces.iter().filter(|info| info.module == module) {
        // A requirement reads `Self` as the parameter after the interface's own.
        let receiver: Vec<String> = info
            .generic_names
            .iter()
            .cloned()
            .chain(std::iter::once("Self".to_string()))
            .collect();
        let names = WithParams {
            names: world,
            params: &receiver,
        };
        line(
            text,
            format_args!(
                "interface {}{} {}",
                info.name,
                generics(world, &info.generic_names, &info.bounds, &[]),
                visibility(info.public)
            ),
        );
        for requirement in &info.requirements {
            line(
                text,
                format_args!(
                    "  requires {}({}) -> {}{}",
                    requirement.name,
                    params(&requirement.params, &names),
                    types::display(&requirement.return_type, &names),
                    uses(world, &requirement.declared_effects)
                ),
            );
        }
    }
}

fn write_conformances(text: &mut String, world: &World, module: ModuleId) {
    for info in world
        .conformances
        .iter()
        .filter(|info| info.module == module)
    {
        let names = WithParams {
            names: world,
            params: &info.generic_names,
        };
        let interface = info
            .interface
            .map_or("-", |id| world.interface_info(id).name.as_str());
        let target = info
            .conforming_type()
            .map_or_else(|| "-".to_string(), |ty| types::display(&ty, &names));
        let args: Vec<String> = info
            .args
            .iter()
            .map(|ty| types::display(ty, &names))
            .collect();
        let args = if args.is_empty() {
            String::new()
        } else {
            format!("<{}>", args.join(", "))
        };
        line(
            text,
            format_args!(
                "conform{} {target} to {interface}{args} {} {}",
                generics(world, &info.generic_names, &info.bounds, &info.witnesses),
                info.span.start,
                info.span.end
            ),
        );
    }
}

fn generics(
    world: &World,
    names: &[String],
    bounds: &[TraitSet],
    witnesses: &[BoundWitness],
) -> String {
    if names.is_empty() {
        return String::new();
    }
    let shown = WithParams {
        names: world,
        params: names,
    };
    let parts: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let mut bound: Vec<String> = bounds
                .get(index)
                .map(|set| set.iter().map(|value| format!("{value:?}")).collect())
                .unwrap_or_default();
            for witness in witnesses
                .iter()
                .filter(|witness| witness.param as usize == index)
            {
                let interface = &world.interface_info(witness.interface).name;
                if witness.args.is_empty() {
                    bound.push(interface.clone());
                } else {
                    let args: Vec<String> = witness
                        .args
                        .iter()
                        .map(|ty| types::display(ty, &shown))
                        .collect();
                    bound.push(format!("{interface}<{}>", args.join(", ")));
                }
            }
            if bound.is_empty() {
                name.clone()
            } else {
                format!("{name}: {}", bound.join(" + "))
            }
        })
        .collect();
    format!("<{}>", parts.join(", "))
}

fn params(params: &[ParamSig], names: &dyn TypeNames) -> String {
    let parts: Vec<String> = params
        .iter()
        .map(|param| {
            let mode = if param.inout {
                "inout "
            } else if param.read {
                "read "
            } else {
                ""
            };
            let label = param.label.as_deref().unwrap_or("_");
            let default = if param.default.is_some() {
                " = default"
            } else {
                ""
            };
            format!(
                "{label}: {mode}{}{default}",
                types::display(&param.ty, names)
            )
        })
        .collect();
    parts.join(", ")
}

fn uses(world: &World, effects: &EffectSet) -> String {
    let paths: Vec<&str> = effects.iter().map(|id| world.effect_path(id)).collect();
    if paths.is_empty() {
        String::new()
    } else {
        format!(" uses {}", paths.join(", "))
    }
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
