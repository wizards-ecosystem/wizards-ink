mod determinism;
pub mod effect_check;
pub mod effects;
pub mod escape;
pub mod exhaust;
pub(crate) mod hole_fits;
pub mod infer;
pub mod inhabited;
pub mod linear;
mod naming;
pub mod traits;
mod transaction;
pub mod types;
pub mod world;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::ast;
use crate::diagnostics::{Diagnostic, Severity};
use types::{ConstId, EnumId, FnId, ModuleId, StructId, Ty};
use world::World;

/// What a launch hands `main`. The checker decides it; everyone else reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MainAbi {
    Ambient,
    RootCaps,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MainEntry {
    pub function: FnId,
    pub abi: MainAbi,
}

/// A whole checked program: the entry module plus everything it imports.
#[derive(Debug)]
pub struct Checked {
    pub(crate) world: World,
    pub(crate) module_tables: Vec<ModuleTables>,
    pub(crate) const_tys: Vec<Ty>,
    pub(crate) effects: effect_check::EffectAnalysis,
    pub(crate) entry: ModuleId,
    main: Option<MainEntry>,
    const_graph: ConstGraph,
    execution_modules: Option<Vec<ExecutionModule>>,
    execution_identity: Arc<()>,
}

#[derive(Debug)]
pub(crate) struct ExecutionModule {
    pub name: String,
    pub path: String,
    pub source: String,
    pub ast: AstIdentity,
    pub assembly: Arc<()>,
    pub is_prelude: bool,
    pub has_syntax_errors: bool,
}

pub(crate) struct AstIdentity(pub usize);

impl std::fmt::Debug for AstIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("<bound AST>")
    }
}

impl Checked {
    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn module_tables(&self) -> &[ModuleTables] {
        &self.module_tables
    }

    pub fn effects(&self) -> &effect_check::EffectAnalysis {
        &self.effects
    }

    pub fn entry(&self) -> ModuleId {
        self.entry
    }

    pub fn tables(&self, module: ModuleId) -> &ModuleTables {
        // User modules start after the 4 std entries; tables are indexed from there.
        &self.module_tables[module.0 as usize - crate::check::world::STD_MODULES]
    }

    /// The entry point, if one checked. A rejected signature has no ABI to guess.
    pub fn main_entry(&self) -> Option<MainEntry> {
        self.main
    }

    /// The entry module's `fn main`, if it has one.
    pub fn main_fn(&self) -> Option<crate::check::types::FnId> {
        self.main.map(|entry| entry.function)
    }

    pub fn has_errors(&self) -> bool {
        self.module_tables
            .iter()
            .any(|t| t.diagnostics.iter().any(|d| d.severity == Severity::Error))
    }

    pub(crate) fn bind_execution_modules(&mut self, modules: &[crate::project::ModuleData]) {
        if modules.len() != self.module_tables.len() {
            return;
        }
        self.execution_modules = Some(
            modules
                .iter()
                .map(|module| ExecutionModule {
                    name: module.name.clone(),
                    path: module.path.clone(),
                    source: module.source.clone(),
                    ast: AstIdentity(std::ptr::from_ref(&module.lowered.module) as usize),
                    assembly: Arc::clone(module.execution_identity()),
                    is_prelude: module.is_prelude(),
                    has_syntax_errors: module
                        .syntax_diagnostics()
                        .iter()
                        .any(|diagnostic| diagnostic.severity == Severity::Error),
                })
                .collect(),
        );
    }

    pub(crate) fn execution_modules(&self) -> Option<&[ExecutionModule]> {
        self.execution_modules.as_deref()
    }

    pub(crate) fn execution_identity(&self) -> &Arc<()> {
        &self.execution_identity
    }

    pub(crate) fn const_plan(
        &self,
        target: ConstId,
        mut resolved: impl FnMut(ConstId) -> bool,
    ) -> Vec<ConstId> {
        let mut seen = HashSet::from([target]);
        let mut stack = vec![(target, 0usize)];
        let mut order = Vec::new();
        while let Some((current, next)) = stack.last_mut() {
            if let Some(dependency) = self.const_graph.deps[current.0 as usize].get(*next) {
                *next += 1;
                if seen.insert(*dependency) && !resolved(*dependency) {
                    stack.push((*dependency, 0));
                }
                continue;
            }
            let (finished, _) = stack.pop().expect("a constant plan frame");
            order.push(finished);
        }
        order
    }
}

#[derive(Debug)]
struct ConstGraph {
    deps: Vec<Vec<ConstId>>,
    order: Vec<ConstId>,
}

/// Everything the interpreter needs to run one module's bodies without
/// re-resolving names or types.
#[derive(Debug, Default, PartialEq)]
pub struct ModuleTables {
    pub diagnostics: Vec<Diagnostic>,
    pub name_res: HashMap<ast::ExprId, NameRes>,
    pub(crate) storage_roots: HashMap<ast::ExprId, StorageRoot>,
    pub call_res: HashMap<ast::ExprId, CallRes>,
    pub call_type_args: HashMap<ast::ExprId, Vec<types::Ty>>,
    pub field_res: HashMap<ast::ExprId, u32>,
    pub index_kind: HashMap<ast::ExprId, IndexKind>,
    pub pat_res: HashMap<ast::PatId, PatRes>,
    pub iter_slots: HashMap<ast::ExprId, u32>,
    pub bodies: HashMap<ast::ExprId, BodyInfo>,
    pub closures: HashMap<ast::ExprId, ClosureInfo>,
    /// For `?.` field/method exprs: the member already produces an Option, so
    /// the chain result is not wrapped again (Swift's flattening rule).
    pub opt_flatten: HashMap<ast::ExprId, bool>,
    /// Expressions of type `Float`. Arithmetic opcodes are chosen by static
    /// type, so a backend that compiles rather than walks needs to know.
    pub float_exprs: HashSet<ast::ExprId>,
    /// Expressions whose type lacks `Copy`.
    pub linear_exprs: HashMap<ast::ExprId, types::Ty>,
    /// Frame slots that own linear expression results while an enclosing
    /// expression is still being evaluated.
    pub linear_temps: HashMap<ast::ExprId, u32>,
    /// Pattern positions whose type lacks `Copy`.
    pub linear_pats: HashMap<ast::PatId, types::Ty>,
    /// What each scope exit closes on its way out ([linear::Drops]).
    pub drops: linear::Drops,
    /// What a panic at each expression leaves live in its current frame.
    pub unwind_drops: linear::Drops,
    /// Caller ownership after explicit argument evaluation, before transfer.
    pub pre_call_drops: HashMap<ast::ExprId, Vec<linear::Drop>>,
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct StorageRoot {
    pub body: ast::ExprId,
    pub slot: u32,
}

/// A `???`: a place the program does not fill in yet, and the type that
/// belongs there ([docs/design/compiler-architecture.md]).
#[derive(Clone, Debug, PartialEq)]
pub struct Hole {
    pub expr: ast::ExprId,
    pub span: crate::span::Span,
    pub ty: types::Ty,
}

/// One name a body introduces: a `let`, a `var`, a parameter, or a pattern
/// binding, with the source range it can be named over.
#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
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
}

/// What an index projection names as a place, and whether it went through a map
/// entry. Read by the checker and the query API, so the two cannot disagree.
/// An index the checker never classified is not a place.
pub fn index_projection(base: &Ty, kind: Option<IndexKind>) -> Option<(Ty, bool)> {
    match (base, kind?) {
        (Ty::List(element), IndexKind::ListIndex) => Some(((**element).clone(), false)),
        (Ty::List(element), IndexKind::ListSlice) => Some((Ty::List(element.clone()), false)),
        (Ty::Map(_, value), IndexKind::MapKey) => Some(((**value).clone(), true)),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyInfo {
    pub slots: u32,
    pub slot_tys: Vec<types::Ty>,
    /// Lexical bounds, inherited by closures in this body.
    pub param_bounds: Vec<BTreeSet<traits::Trait>>,
    /// Slots shared with non-escaping closures live in reference cells.
    pub cells: HashSet<u32>,
}

#[derive(Clone, Debug, PartialEq)]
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
/// ([`crate::project::with_prelude`]).
pub fn check_program(modules: &[(String, &ast::Module)], entry: usize) -> Checked {
    let prelude = crate::project::prelude();
    let mut all = modules.to_vec();
    let prelude_index = all.len();
    all.push((crate::project::PRELUDE.to_string(), &prelude.lowered.module));
    check_all(&all, entry, prelude_index)
}

pub(crate) fn check_loaded_program(
    modules: &[(String, &ast::Module)],
    entry: usize,
    prelude_index: usize,
) -> Checked {
    check_all(modules, entry, prelude_index)
}

fn check_all(modules: &[(String, &ast::Module)], entry: usize, prelude_index: usize) -> Checked {
    let mut world = World::new();
    let mut module_diags: Vec<Vec<Diagnostic>> = vec![Vec::new(); modules.len()];
    let mut ids = Vec::new();

    for ((name, module), diags) in modules.iter().zip(&mut module_diags) {
        naming::check_module(module, diags);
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
    let mut signature_checks = Vec::with_capacity(modules.len());
    for (((_, module), id), diags) in modules.iter().zip(&ids).zip(&mut module_diags) {
        signature_checks.push(world.lower_signatures(*id, module, diags));
    }
    world.refresh_resource_shapes();
    for ((checks, module_id), diags) in signature_checks
        .into_iter()
        .zip(&ids)
        .zip(&mut module_diags)
    {
        world.validate_signature_types(*module_id, checks, diags);
    }
    world.validate_opaque_copy_contracts(&mut module_diags);
    // Whether two functions under one name can be told apart is a question
    // about their first parameters, so it is asked once those exist.
    for (id, diags) in ids.iter().zip(&mut module_diags) {
        world.check_overloads(*id, diags);
        world.check_public_signatures(*id, diags);
    }

    world.publish_prelude(ids[prelude_index]);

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
    let const_graph = check_const_cycles(&world, modules, &mut tables);
    let mut const_tys = vec![Ty::Error; world.consts.len()];
    for id in &const_graph.order {
        let i = id.0 as usize;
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
        // A module-level binding lives forever and may be read repeatedly.
        if world.is_linear(module_id, &const_tys[i], &[]) {
            let info = &world.consts[i];
            let (module_id, span, name) = (info.module, info.span, info.name.clone());
            tables[table_index(module_id)].diagnostics.push(
                Diagnostic::error(
                    "linear-constant",
                    span,
                    format!("`{name}` is a module-level binding, so its value must have `Copy`"),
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

    let entry_index = if entry < ids.len() { entry } else { 0 };
    let entry_id = ids[entry_index];
    let mut main = None;
    if entry >= ids.len() {
        tables[entry_index].diagnostics.push(Diagnostic::error(
            "invalid-entry-module",
            crate::span::Span::new(0, 0),
            format!(
                "entry module index {entry} is out of range for {} loaded module{}",
                ids.len(),
                if ids.len() == 1 { "" } else { "s" }
            ),
        ));
    } else {
        main = validate_main(&world, entry_id, &mut tables[entry_index]);
    }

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
    if report {
        determinism::check(&world, modules, &mut tables, &effects);
    }

    Checked {
        world,
        module_tables: tables,
        const_tys,
        effects,
        entry: entry_id,
        main,
        const_graph,
        execution_modules: None,
        execution_identity: Arc::new(()),
    }
}

fn validate_main(world: &World, entry: ModuleId, tables: &mut ModuleTables) -> Option<MainEntry> {
    let set = world
        .module(entry)
        .values
        .get("main")
        .map(|def| def.fns().to_vec())
        .unwrap_or_default();
    // A name carries several functions, told apart by their first argument
    // ([ADR-0037](../../../../docs/decisions/0037-surface-forks.md) §2). `main`
    // is the entry point, of which there is one, whichever ABI it takes.
    if set.len() > 1 {
        let info = world.fn_info(set[1]);
        tables.diagnostics.push(Diagnostic::error(
            "main-signature",
            info.span,
            "`main` is the entry point, so a program has exactly one",
        ));
        return None;
    }
    let id = set.first().copied()?;
    let info = world.fn_info(id);
    let result_main = matches!(
        &info.ret,
        Ty::Enum(id, args)
            if *id == world.result
                && args.len() == 2
                && args[0].is_unit()
                && traits::holds_from(
                    world,
                    entry,
                    &args[1],
                    traits::Trait::Show,
                    &[],
                )
    );
    let abi = main_abi(world, info);
    if abi.is_none() || info.generics > 0 || !(info.ret.is_unit() || result_main) {
        tables.diagnostics.push(Diagnostic::error(
            "main-signature",
            info.span,
            "`main` takes no parameters or one by-value `Caps`, and returns `()` or \
             `Result<(), E>` where `E: Show`",
        ));
        return None;
    }
    Some(MainEntry {
        function: id,
        abi: abi?,
    })
}

/// Which entry ABI a signature's parameters name, if either. Nominal identity:
/// a `Caps` that is not the compiler's own is an ordinary type.
fn main_abi(world: &World, info: &world::FnInfo) -> Option<MainAbi> {
    match info.params.as_slice() {
        [] => Some(MainAbi::Ambient),
        [root]
            if !root.inout
                && root.default.is_none()
                && matches!(&root.ty, Ty::Struct(id, args) if *id == world.caps && args.is_empty()) =>
        {
            Some(MainAbi::RootCaps)
        }
        _ => None,
    }
}

/// Top-level consts must form a DAG; returns them in dependency order
/// (dependencies before dependents) and reports any cycle.
fn check_const_cycles(
    world: &World,
    modules: &[(String, &ast::Module)],
    tables: &mut [ModuleTables],
) -> ConstGraph {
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
    let mut cycle_roots = vec![false; deps.len()];
    for start in 0..deps.len() {
        visit(&deps, &mut state, start, &mut order, &mut cycle_roots);
    }
    for (index, cyclic) in cycle_roots.into_iter().enumerate() {
        if !cyclic {
            continue;
        }
        let info = &world.consts[index];
        tables[info.module.0 as usize - crate::check::world::STD_MODULES]
            .diagnostics
            .push(Diagnostic::error(
                "const-cycle",
                info.span,
                format!("`{}` depends on itself through other constants", info.name),
            ));
    }
    ConstGraph {
        deps,
        order: order.into_iter().map(|i| ConstId(i as u32)).collect(),
    }
}

fn visit(
    deps: &[Vec<ConstId>],
    state: &mut [u8],
    node: usize,
    order: &mut Vec<usize>,
    cycle_roots: &mut [bool],
) {
    if state[node] != 0 {
        return;
    }

    state[node] = 1;
    let mut stack = vec![(node, 0usize)];
    while let Some((current, next)) = stack.last_mut() {
        if let Some(dep) = deps[*current].get(*next) {
            *next += 1;
            let dep = dep.0 as usize;
            match state[dep] {
                0 => {
                    state[dep] = 1;
                    stack.push((dep, 0));
                }
                1 => cycle_roots[dep] = true,
                2 => {}
                _ => unreachable!(),
            }
            continue;
        }

        let (finished, _) = stack.pop().expect("a constant graph frame");
        state[finished] = 2;
        order.push(finished);
    }
}

fn collect_const_deps(
    world: &World,
    module_id: ModuleId,
    ast: &ast::Module,
    expr: ast::ExprId,
    out: &mut Vec<ConstId>,
) {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &ast.expr(expr).kind {
            ast::ExprKind::Name(name) => {
                if let Some(world::ValueDef::Const(id)) = world.module(module_id).values.get(name) {
                    out.push(*id);
                }
            }
            ast::ExprKind::Unary { operand, .. } => pending.push(*operand),
            ast::ExprKind::Binary { lhs, rhs, .. } => {
                pending.push(*rhs);
                pending.push(*lhs);
            }
            ast::ExprKind::Range { start, end, .. } => {
                pending.push(*end);
                pending.push(*start);
            }
            ast::ExprKind::Tuple(elems) | ast::ExprKind::List(elems) => {
                pending.extend(elems.iter().rev().copied());
            }
            ast::ExprKind::MapLit(entries) => {
                for (key, value) in entries.iter().rev() {
                    pending.push(*value);
                    pending.push(*key);
                }
            }
            ast::ExprKind::Call { callee, args, .. } => {
                pending.extend(args.iter().rev().map(|arg| arg.value));
                pending.push(*callee);
            }
            ast::ExprKind::MethodCall { base, args, .. } => {
                pending.extend(args.iter().rev().map(|arg| arg.value));
                pending.push(*base);
            }
            ast::ExprKind::Field {
                base,
                name,
                optional: false,
            } => {
                let target = match &ast.expr(*base).kind {
                    ast::ExprKind::Name(module) => world
                        .module(module_id)
                        .imports
                        .get(module)
                        .and_then(|id| world.module(*id).values.get(&name.text)),
                    _ => None,
                };
                if let Some(world::ValueDef::Const(id)) = target {
                    out.push(*id);
                } else {
                    pending.push(*base);
                }
            }
            ast::ExprKind::Field { base, .. } => pending.push(*base),
            ast::ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    if let ast::StrPart::Hole { expr, .. } = part {
                        pending.push(*expr);
                    }
                }
            }
            _ => {}
        }
    }
}
