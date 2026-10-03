use super::policy::Policy;
use crate::ast;
use crate::check::traits::TraitSet;
use crate::check::types::materialize::{Ordinary, ordinary};

pub(super) fn resolve_bounds_with<M: Policy>(
    meter: &M,
    module: &ast::Module,
    generics: &[ast::GenericParam],
    diagnostics: &mut M::DiagnosticStaging,
) -> Result<Vec<TraitSet>, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    let mut result = Vec::new();
    let mut capacity = 0;
    for param in generics {
        meter.work(1)?;
        meter.nodes(1)?;
        meter.prepay_retirement(1)?;
        let mut named = Vec::new();
        let mut named_capacity = 0;
        for bound in &param.bounds {
            meter.work(1)?;
            let bound = module.ty(*bound);
            let name = match &bound.kind {
                ast::TypeRefKind::Missing => continue,
                ast::TypeRefKind::Path { segments, args } if args.is_empty() => {
                    match segments.as_slice() {
                        [name] => Some(name),
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(name) = name else {
                meter.staged_diagnostic(
                    diagnostics,
                    "unknown-trait",
                    bound.span,
                    format_args!(
                        "{}",
                        "interface bounds wait for G-046's checker: until then a bound names a derived trait such as `Ord`"
                    ),
                )?;
                continue;
            };
            match meter.parse_trait(&name.text)? {
                Some(value) => {
                    meter.work(1)?;
                    meter.nodes(1)?;
                    meter.grow(&mut named, &mut named_capacity, 1)?;
                    meter.prepay_retirement(1)?;
                    named.push(value);
                }
                None => meter.staged_diagnostic(
                    diagnostics,
                    "unknown-trait",
                    name.span,
                    format_args!(
                        "no trait `{}`: v0.2 derives Show, Eq, Ord, Hash, and Data structurally",
                        name.text
                    ),
                )?,
            }
        }
        let closed = meter.close_traits(&named)?;
        meter.work(meter.add(named.len(), 1)?)?;
        drop(named);
        meter.work(1)?;
        meter.grow(&mut result, &mut capacity, 1)?;
        result.push(closed);
    }
    meter.poll()?;
    Ok(result)
}

/// The key an item is registered under.
///
/// Normally its name. An item whose name the parser could not read still has a
/// body, and that body still has mistakes in it worth reporting (ADR-0029 says
/// the tree elaborates) so it is registered too, under a key no identifier can
/// spell. Nothing resolves to it, and two of them are not duplicates of each
/// other, because the key is where the missing name would have been.
///
/// Dropping the item instead meant `fn (a: Int) { let b = zzz }` reported only
/// the missing name: the body was never checked at all, which is the common
/// case while someone is typing.
pub fn key_of(name: &ast::Name) -> String {
    ordinary(key_of_with(&Ordinary, name))
}

pub(super) fn key_of_with<M: Policy>(meter: &M, name: &ast::Name) -> Result<String, M::Error> {
    meter.work(1)?;
    meter.prepay_retirement(1)?;
    if name.text.is_empty() {
        meter.work(1)?;
        meter.missing_name_key(name.span.start)
    } else {
        let mut key = String::new();
        meter.append(&mut key, &mut 0, &name.text)?;
        Ok(key)
    }
}

#[cfg(test)]
mod tests;
