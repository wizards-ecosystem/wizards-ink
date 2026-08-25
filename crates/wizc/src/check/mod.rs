pub mod effect_check;
pub mod effects;
pub mod escape;
pub mod exhaust;
pub mod infer;
pub mod inhabited;
pub mod linear;
pub mod traits;
pub mod types;
pub mod world;

use std::collections::{HashMap, HashSet};

use crate::ast;
use crate::diagnostics::{Diagnostic, Severity};
use types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use world::World;

/// A whole checked program: the entry module plus everything it imports.
#[derive(Debug)]
pub struct Checked {
    pub world: World,
    pub module_tables: Vec<ModuleTables>,
    pub const_tys: Vec<Ty>,
    pub effects: effect_check::EffectAnalysis,
    pub entry: ModuleId,
}

impl Checked {
    pub fn tables(&self, module: ModuleId) -> &ModuleTables {
        // User modules start after the 4 std entries; tables are indexed from there.
        &self.module_tables[module.0 as usize - crate::check::world::STD_MODULES]
    }

    /// The entry module's `fn main`, if it has one.
    pub fn main_fn(&self) -> Option<crate::check::types::FnId> {
        match self.world.module(self.entry).values.get("main") {
            Some(def) => def.sole_fn(),
            None => None,
        }
    }

    pub fn has_errors(&self) -> bool {
        self.module_tables
            .iter()
            .any(|t| t.diagnostics.iter().any(|d| d.severity == Severity::Error))
    }
}

/// Everything the interpreter needs to run one module's bodies without
/// re-resolving names or types.
#[derive(Debug, Default)]
pub struct ModuleTables {
    pub diagnostics: Vec<Diagnostic>,
    pub name_res: HashMap<ast::ExprId, NameRes>,
    pub call_res: HashMap<ast::ExprId, CallRes>,
    pub field_res: HashMap<ast::ExprId, u32>,
    pub index_kind: HashMap<ast::ExprId, IndexKind>,
    pub pat_res: HashMap<ast::PatId, PatRes>,
    pub bodies: HashMap<ast::ExprId, BodyInfo>,
    pub closures: HashMap<ast::ExprId, ClosureInfo>,
    /// For `?.` field/method exprs: the member already produces an Option, so
    /// the chain result is not wrapped again (Swift's flattening rule).
    pub opt_flatten: HashMap<ast::ExprId, bool>,
    /// Expressions of type `Float`. Arithmetic opcodes are chosen by static
    /// type, so a backend that compiles rather than walks needs to know.
    pub float_exprs: HashSet<ast::ExprId>,
    /// Expressions whose type is a resource, and which resource, so the
    /// linearity pass sees a move without re-running inference.
    pub resource_exprs: HashMap<ast::ExprId, Option<StructId>>,
    /// Bindings a pattern introduces that hold a resource, and which one when
    /// the binding is the resource itself rather than an `Option`/`Result`
    /// carrying it.
    pub resource_pats: HashMap<ast::PatId, Option<StructId>>,
    /// What each non-local exit closes on its way out ([linear::Drops]).
    pub drops: linear::Drops,
    /// Every binding the module introduces, with the range it is visible
    /// over — what a query needs to answer "what is in scope here".
    pub bindings: Vec<Binding>,
    /// Every `???` in the module, and the type that belongs there.
    pub holes: Vec<Hole>,
    /// The resolved type of every expression and every pattern binding, so a
    /// tool never re-derives one.
    pub expr_tys: HashMap<ast::ExprId, types::Ty>,
    pub pat_tys: HashMap<ast::PatId, types::Ty>,
}

/// A `???`: a place the program does not fill in yet, and the type that
/// belongs there ([docs/design/compiler-architecture.md]).
#[derive(Clone, Debug)]
pub struct Hole {
    pub expr: ast::ExprId,
    pub span: crate::span::Span,
    pub ty: types::Ty,
}

/// One name a body introduces: a `let`, a `var`, a parameter, or a pattern
/// binding, with the source range it can be named over.
#[derive(Clone, Debug)]
pub struct Binding {
    pub name: String,
    pub ty: types::Ty,
    /// Where the name itself is written.
    pub decl: crate::span::Span,
    /// Where it becomes nameable: after its own `let`, so a binding is not in
    /// scope inside its own initializer.
    pub visible_from: u32,
    /// The scope it belongs to: a block, a match arm, a loop body, a whole
    /// function.
    pub over: crate::span::Span,
    /// Whether it can be assigned: a `var`, or an `inout` parameter.
    pub assignable: bool,
    pub is_param: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameRes {
    Local(u32),
    Capture(u32),
    Const(ConstId),
    Fn(FnId),
    Builtin(types::BuiltinId),
    Variant(EnumId, u32),
    StructCtor(StructId),
}

#[derive(Clone, Debug)]
pub struct CallRes {
    pub target: CallTarget,
    /// One entry per callee parameter, in parameter order.
    pub args: Vec<ArgSource>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallTarget {
    Fn(FnId),
    Builtin(types::BuiltinId),
    StructCtor(StructId),
    Variant(EnumId, u32),
    /// The callee expression evaluates to a function value.
    Value,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgSource {
    Receiver,
    Given(u32),
    Default(ast::ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IndexKind {
    ListIndex,
    ListSlice,
    MapKey,
    StrSlice,
}

#[derive(Clone, Debug)]
pub enum PatRes {
    Binding(u32),
    Variant {
        enm: EnumId,
        variant: u32,
    },
    Struct {
        id: StructId,
        fields: Vec<(u32, ast::PatId)>,
    },
}

/// Frame layout for one body (function, test, or closure).
#[derive(Clone, Debug, Default)]
pub struct BodyInfo {
    pub slots: u32,
    /// Slots shared with non-escaping closures live in reference cells.
    pub cells: HashSet<u32>,
}

#[derive(Clone, Debug)]
pub struct ClosureInfo {
    pub escaping: bool,
    pub captures: Vec<CaptureSource>,
    pub capture_cells: HashSet<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureSource {
    Local(u32),
    Capture(u32),
}

/// Checks a loaded program. `modules` come in dependency-safe order with the
/// entry last is not required — imports are resolved by name.
/// Checks a program, which always includes the prelude.
///
/// The prelude goes last, so every module a caller passed keeps its id and its
/// place in the tables. A caller that runs the program has to carry the
/// prelude in its own module list too, so the bodies are there to execute
/// ([project::with_prelude]).
pub fn check_program(modules: &[(String, &ast::Module)], entry: usize) -> Checked {
    if modules
        .iter()
        .any(|(name, _)| name == crate::project::PRELUDE)
    {
        return check_all(modules, entry);
    }
    let prelude = crate::project::prelude();
    let mut all = modules.to_vec();
    all.push((crate::project::PRELUDE.to_string(), &prelude.lowered.module));
    check_all(&all, entry)
}

fn check_all(modules: &[(String, &ast::Module)], entry: usize) -> Checked {
    let mut world = World::new();
    let mut module_diags: Vec<Vec<Diagnostic>> = vec![Vec::new(); modules.len()];
    let mut ids = Vec::new();

    for ((name, module), diags) in modules.iter().zip(&mut module_diags) {
        ids.push(world.register_module(name, module, diags));
    }
    let by_name: HashMap<String, ModuleId> = modules
        .iter()
        .zip(&ids)
        .map(|((name, _), id)| (name.clone(), *id))
        .collect();
    for (((_, module), id), diags) in modules.iter().zip(&ids).zip(&mut module_diags) {
        world.resolve_imports(*id, module, &by_name, diags);
    }
    for (((_, module), id), diags) in modules.iter().zip(&ids).zip(&mut module_diags) {
        world.lower_signatures(*id, module, diags);
    }
    // Whether two functions under one name can be told apart is a question
    // about their first parameters, so it is asked once those exist.
    for (id, diags) in ids.iter().zip(&mut module_diags) {
        world.check_overloads(*id, diags);
        world.check_public_signatures(*id, diags);
    }

    if let Some(prelude) = modules
        .iter()
        .zip(&ids)
        .find(|((name, _), _)| name == crate::project::PRELUDE)
        .map(|(_, id)| *id)
    {
        world.publish_prelude(prelude);
    }

    world.resolve_resource_cleanups(&mut module_diags);
    inhabited::check(&world, &mut module_diags);

    let mut tables: Vec<ModuleTables> = module_diags
        .into_iter()
        .map(|diagnostics| ModuleTables {
            diagnostics,
            ..ModuleTables::default()
        })
        .collect();

    let module_of = |id: ModuleId| -> &ast::Module {
        modules[id.0 as usize - crate::check::world::STD_MODULES].1
    };
    let table_index = |id: ModuleId| id.0 as usize - crate::check::world::STD_MODULES;

    // Consts first, in dependency order: their types feed everything else.
    let const_order = check_const_cycles(&world, modules, &mut tables);
    let mut const_tys = vec![Ty::Error; world.consts.len()];
    for i in const_order {
        let info = &world.consts[i];
        let (module_id, value) = (info.module, info.value);
        let ast = module_of(module_id);
        let ty = infer::check_const_body(
            &world,
            module_id,
            ast,
            ConstId(i as u32),
            value,
            &const_tys,
            &mut tables[table_index(module_id)],
        );
        const_tys[i] = ty;
        // A module-level binding lives forever and is read as often as anyone
        // likes, which is the opposite of what a resource is.
        if world.holds_resource(&const_tys[i]) {
            let info = &world.consts[i];
            let (module_id, span, name) = (info.module, info.span, info.name.clone());
            tables[table_index(module_id)].diagnostics.push(
                Diagnostic::error(
                    "resource-inside",
                    span,
                    format!("`{name}` is a module-level binding, so it cannot hold a resource"),
                )
                .with_fixit(
                    "make it inside the function that consumes it",
                    Vec::new(),
                    crate::diagnostics::Applicability::MaybeIncorrect,
                ),
            );
        }
    }

    for i in 0..world.fns.len() {
        let module_id = world.fns[i].module;
        let ast = module_of(module_id);
        infer::check_fn_body(
            &world,
            module_id,
            ast,
            FnId(i as u32),
            &const_tys,
            &mut tables[table_index(module_id)],
        );
    }
    for i in 0..world.tests.len() {
        let module_id = world.tests[i].module;
        let ast = module_of(module_id);
        infer::check_test_body(
            &world,
            module_id,
            ast,
            i,
            &const_tys,
            &mut tables[table_index(module_id)],
        );
    }

    let entry_id = ids[entry];
    validate_main(&world, entry_id, &mut tables[entry]);

    // Effects read the resolution tables, so they are only meaningful once
    // names and types check out; running them over a broken program would
    // report effects nobody wrote. The gate is on *errors*: a warning must
    // never silently switch effect checking off.
    let sound = |tables: &[ModuleTables]| {
        tables
            .iter()
            .all(|t| t.diagnostics.iter().all(|d| d.severity != Severity::Error))
    };
    if sound(&tables) {
        linear::check(&world, modules, &mut tables);
    }
    // Effects are inferred whatever else went wrong. Skipping the analysis on
    // a program that does not check made `wzi effects` and `wzi capabilities`
    // report `pure` and `nothing` for a program that reads files and prints —
    // an understatement, which is the dangerous direction for a manifest, and
    // the wall a marked calculus rules out
    // ([ADR-0029](../../../../docs/decisions/0029-marked-core.md)).
    //
    // What an unresolved call costs is honest and bounded: its effects are
    // unknown, so anything past it is missing. `authority::unsoundness` says
    // so on any program whose errors are not merely about a clause.
    let report = sound(&tables);
    let effects = effect_check::check(&world, modules, &mut tables, report);

    Checked {
        world,
        module_tables: tables,
        const_tys,
        effects,
        entry: entry_id,
    }
}

fn validate_main(world: &World, entry: ModuleId, tables: &mut ModuleTables) {
    let set = world
        .module(entry)
        .values
        .get("main")
        .map(|def| def.fns().to_vec())
        .unwrap_or_default();
    // A name carries several functions, told apart by their first argument
    // ([ADR-0037](../../../../docs/decisions/0037-surface-forks.md) §2). `main`
    // takes no arguments, so there is nothing to tell two of them apart by —
    // and it is the entry point, of which there is one.
    if set.len() > 1 {
        let info = world.fn_info(set[1]);
        tables.diagnostics.push(Diagnostic::error(
            "main-signature",
            info.span,
            "`main` is the entry point, so a program has exactly one",
        ));
        return;
    }
    let Some(id) = set.first().copied() else {
        return;
    };
    let info = world.fn_info(id);
    if !info.params.is_empty() || info.generics > 0 || !info.ret.is_unit() {
        tables.diagnostics.push(Diagnostic::error(
            "main-signature",
            info.span,
            "`main` takes no parameters and returns nothing — arguments come from std.env",
        ));
    }
}

/// Top-level consts must form a DAG; returns them in dependency order
/// (dependencies before dependents) and reports any cycle.
fn check_const_cycles(
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
) -> Vec<usize> {
    let deps: Vec<Vec<ConstId>> = (0..world.consts.len())
        .map(|i| {
            let info = &world.consts[i];
            let ast = modules[info.module.0 as usize - crate::check::world::STD_MODULES].1;
            let mut out = Vec::new();
            collect_const_deps(world, info.module, ast, info.value, &mut out);
            out
        })
        .collect();

    let mut order = Vec::with_capacity(deps.len());
    let mut state = vec![0u8; deps.len()];
    for start in 0..deps.len() {
        if visit(&deps, &mut state, start, &mut order) {
            let info = &world.consts[start];
            tables[info.module.0 as usize - crate::check::world::STD_MODULES]
                .diagnostics
                .push(Diagnostic::error(
                    "const-cycle",
                    info.span,
                    format!("`{}` depends on itself through other constants", info.name),
                ));
        }
    }
    order
}

fn visit(deps: &[Vec<ConstId>], state: &mut [u8], node: usize, order: &mut Vec<usize>) -> bool {
    match state[node] {
        1 => return true,
        2 => return false,
        _ => {}
    }
    state[node] = 1;
    let mut found = false;
    for d in &deps[node] {
        found |= visit(deps, state, d.0 as usize, order);
    }
    state[node] = 2;
    order.push(node);
    found
}

fn collect_const_deps(
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    expr: ast::ExprId,
    out: &mut Vec<ConstId>,
) {
    let mut walk = |e: ast::ExprId| collect_const_deps(world, module_id, ast, e, out);
    match &ast.expr(expr).kind {
        ast::ExprKind::Name(name) => {
            if let Some(world::ValueDef::Const(id)) = world.module(module_id).values.get(name) {
                out.push(*id);
            }
        }
        ast::ExprKind::Unary { operand, .. } => walk(*operand),
        ast::ExprKind::Binary { lhs, rhs, .. } => {
            walk(*lhs);
            walk(*rhs);
        }
        ast::ExprKind::Tuple(elems) | ast::ExprKind::List(elems) => {
            for &e in elems {
                walk(e);
            }
        }
        ast::ExprKind::MapLit(entries) => {
            for (k, v) in entries {
                walk(*k);
                walk(*v);
            }
        }
        ast::ExprKind::Call { callee, args } => {
            walk(*callee);
            for arg in args {
                walk(arg.value);
            }
        }
        ast::ExprKind::MethodCall { base, args, .. } => {
            walk(*base);
            for arg in args {
                walk(arg.value);
            }
        }
        ast::ExprKind::Str(parts) => {
            for part in parts {
                if let ast::StrPart::Hole { expr, .. } = part {
                    walk(*expr);
                }
            }
        }
        _ => {}
    }
}
