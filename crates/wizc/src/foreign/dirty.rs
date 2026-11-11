use crate::ast::{self, ExprId, ExprKind};
use crate::check::effects::{BehaviorFacet, EffectAnalysis};
use crate::check::types::{FnId, ModuleId};
use crate::check::world::{STD_MODULES, World, builtin_behavior};
use crate::check::{CallTarget, Checked, ModuleTables};
use crate::diagnostics::Diagnostic;
use crate::interp::ModuleUnit;
use crate::span::Span;

#[derive(Debug)]
pub struct ParkingCall {
    pub module: ModuleId,
    pub span: Span,
    pub path: Vec<String>,
}

impl std::fmt::Debug for View<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("View").finish_non_exhaustive()
    }
}

/// What the non-suspension check reads: the world, the settled effects and each module's tables and syntax.
#[derive(Clone, Copy)]
pub struct View<'view> {
    pub world: &'view World,
    pub effects: &'view EffectAnalysis,
    pub tables: &'view [ModuleTables],
    pub module: &'view dyn Fn(ModuleId) -> Option<&'view ast::Module>,
}

/// `[R-DIRTY]` runs a callable with no scheduler turn, so a named function with a `suspend` fact is refused here; a closure, which has no summary of its own, is refused when it parks.
pub fn admit(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    callable: FnId,
) -> Result<(), (ModuleId, Diagnostic)> {
    let module = |id: ModuleId| {
        units
            .get((id.0 as usize).checked_sub(STD_MODULES)?)
            .map(|unit| unit.ast)
    };
    let view = View {
        world: checked.world(),
        effects: checked.effects(),
        tables: checked.module_tables(),
        module: &module,
    };
    admit_fn(&view, callable)
}

pub fn admit_fn(view: &View<'_>, callable: FnId) -> Result<(), (ModuleId, Diagnostic)> {
    let info = view.world.fn_info(callable);
    let summary = &view.effects.fns[callable.0 as usize];
    if summary.facets.contains(BehaviorFacet::Suspend) {
        let parking = find(view, callable, &mut vec![callable]);
        let (module, span, route) = match parking {
            Some(parking) => (parking.module, parking.span, parking.path.join("` -> `")),
            None => (info.module, info.name_span, info.name.clone()),
        };
        return Err((
            module,
            Diagnostic::error(
                "callback-suspends",
                span,
                format!(
                    "`{}` may suspend at `{route}`, and a foreign call enters Wizzy without a scheduler turn: a callback never parks",
                    info.name
                ),
            ),
        ));
    }
    if summary.unknown {
        return Err((
            info.module,
            Diagnostic::error(
                "callback-suspends",
                info.name_span,
                format!(
                    "the effects of `{}` are not fully known, so it cannot be shown never to suspend",
                    info.name
                ),
            ),
        ));
    }
    Ok(())
}

/// A closure literal handed to a foreign call, refused at the place it parks.
pub fn admit_closure(
    view: &View<'_>,
    module: ModuleId,
    body: ExprId,
) -> Result<(), (ModuleId, Diagnostic)> {
    match scan(view, module, body, &mut Vec::new()) {
        None => Ok(()),
        Some(parking) => Err((
            parking.module,
            Diagnostic::error(
                "callback-suspends",
                parking.span,
                format!(
                    "this closure may suspend at `{}`, and a foreign call enters Wizzy without a scheduler turn: a callback never parks",
                    parking.path.join("` -> `")
                ),
            ),
        )),
    }
}

pub fn parking_call(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    callable: FnId,
) -> Option<ParkingCall> {
    let module = |id: ModuleId| {
        units
            .get((id.0 as usize).checked_sub(STD_MODULES)?)
            .map(|unit| unit.ast)
    };
    let view = View {
        world: checked.world(),
        effects: checked.effects(),
        tables: checked.module_tables(),
        module: &module,
    };
    find(&view, callable, &mut vec![callable])
}

fn find(view: &View<'_>, id: FnId, visited: &mut Vec<FnId>) -> Option<ParkingCall> {
    let info = view.world.fn_info(id);
    scan(view, info.module, info.body, visited)
}

fn scan(
    view: &View<'_>,
    module: ModuleId,
    body: ExprId,
    visited: &mut Vec<FnId>,
) -> Option<ParkingCall> {
    let world = view.world;
    let ast = (view.module)(module)?;
    let tables = view
        .tables
        .get((module.0 as usize).checked_sub(STD_MODULES)?)?;
    let mut own = vec![body];
    let mut next = 0;
    while next < own.len() {
        let at = own[next];
        next += 1;
        if !matches!(ast.expr(at).kind, ExprKind::Closure { .. }) || at == body {
            own.extend(ast.expression_children(at));
        }
    }
    own.sort_unstable_by_key(|id| id.0);
    for at in own {
        let expr = ast.expr(at);
        let path = match &expr.kind {
            ExprKind::Spawn(_) => vec!["spawn".to_string()],
            ExprKind::Call { .. } | ExprKind::MethodCall { .. } => {
                let Some(call) = tables.call_resolutions.get(&at) else {
                    continue;
                };
                match call.target {
                    CallTarget::Builtin(builtin) => {
                        let sig = world.builtin(builtin);
                        if !builtin_behavior(sig.kind).suspend {
                            continue;
                        }
                        vec![sig.name.to_string()]
                    }
                    CallTarget::Fn(callee) => {
                        let summary = &view.effects.fns[callee.0 as usize];
                        if !summary.facets.contains(BehaviorFacet::Suspend) {
                            continue;
                        }
                        let mut path = vec![world.fn_info(callee).name.clone()];
                        if !visited.contains(&callee) {
                            visited.push(callee);
                            if let Some(deeper) = find(view, callee, visited) {
                                path.extend(deeper.path);
                            }
                        }
                        path
                    }
                    CallTarget::Requirement { .. } => vec!["an interface requirement".to_string()],
                    CallTarget::Value => vec!["a function value".to_string()],
                    _ => continue,
                }
            }
            _ => continue,
        };
        return Some(ParkingCall {
            module,
            span: expr.span,
            path,
        });
    }
    None
}
