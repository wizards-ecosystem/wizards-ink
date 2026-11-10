use crate::ast::ExprKind;
use crate::check::effects::BehaviorFacet;
use crate::check::types::{FnId, ModuleId};
use crate::check::world::{STD_MODULES, builtin_behavior};
use crate::check::{CallTarget, Checked};
use crate::diagnostics::Diagnostic;
use crate::interp::ModuleUnit;
use crate::span::Span;

#[derive(Debug)]
pub struct ParkingCall {
    pub module: ModuleId,
    pub span: Span,
    pub path: Vec<String>,
}

/// `[R-DIRTY]` runs a callable with no scheduler turn, so a named function with a `suspend` fact is refused here; a closure, which has no summary of its own, is refused when it parks.
pub fn admit(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    callable: FnId,
) -> Result<(), (ModuleId, Diagnostic)> {
    let info = checked.world().fn_info(callable);
    let summary = &checked.effects().fns[callable.0 as usize];
    if summary.facets.contains(BehaviorFacet::Suspend) {
        let parking = parking_call(checked, units, callable);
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

pub fn parking_call(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    callable: FnId,
) -> Option<ParkingCall> {
    find(checked, units, callable, &mut vec![callable])
}

fn find(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    id: FnId,
    visited: &mut Vec<FnId>,
) -> Option<ParkingCall> {
    let world = checked.world();
    let info = world.fn_info(id);
    let ast = units.get(info.module.0 as usize - STD_MODULES)?.ast;
    let tables = &checked.module_tables()[info.module.0 as usize - STD_MODULES];
    let mut own = vec![info.body];
    let mut next = 0;
    while next < own.len() {
        let at = own[next];
        next += 1;
        if !matches!(ast.expr(at).kind, ExprKind::Closure { .. }) {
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
                        let summary = &checked.effects().fns[callee.0 as usize];
                        if !summary.facets.contains(BehaviorFacet::Suspend) {
                            continue;
                        }
                        let mut path = vec![world.fn_info(callee).name.clone()];
                        if !visited.contains(&callee) {
                            visited.push(callee);
                            if let Some(deeper) = find(checked, units, callee, visited) {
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
            module: info.module,
            span: expr.span,
            path,
        });
    }
    None
}
