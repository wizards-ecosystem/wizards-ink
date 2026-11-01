use crate::ast;
use crate::check::traits::TraitSet;
use crate::check::types::materialize::{Ordinary, ordinary};

use super::policy::DeclarationPolicy;

/// The derived traits each of `generics` is bounded by; any other bound is an interface bound for signature lowering.
pub(super) fn resolve_bounds_with<M: DeclarationPolicy>(
    meter: &M,
    module: &ast::Module,
    generics: &[ast::GenericParam],
) -> Result<Vec<TraitSet>, M::Error> {
    resolve_bounds_after_with(meter, module, &[], generics)
}

/// A copy of `leading`, then the bounds of `generics`.
pub(super) fn resolve_bounds_after_with<M: DeclarationPolicy>(
    meter: &M,
    module: &ast::Module,
    leading: &[TraitSet],
    generics: &[ast::GenericParam],
) -> Result<Vec<TraitSet>, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    let mut bounds = Vec::new();
    let mut capacity = 0;
    for set in leading {
        meter.work(1)?;
        let copy = set.copy_with(meter)?;
        meter.grow(&mut bounds, &mut capacity, 1)?;
        bounds.push(copy);
    }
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
                continue;
            };
            if let Some(value) = meter.parse_trait(&name.text)? {
                meter.work(1)?;
                meter.nodes(1)?;
                meter.grow(&mut named, &mut named_capacity, 1)?;
                meter.prepay_retirement(1)?;
                named.push(value);
            }
        }
        let closed = meter.close_traits(&named)?;
        meter.work(meter.add(named.len(), 1)?)?;
        drop(named);
        meter.work(1)?;
        meter.grow(&mut bounds, &mut capacity, 1)?;
        bounds.push(closed);
    }
    meter.poll()?;
    Ok(bounds)
}

/// The key an item is registered under: its name, or for a name the parser could not read, a key no identifier can spell ([ADR-0029]).
pub fn key_of(name: &ast::Name) -> String {
    ordinary(key_of_with(&Ordinary, name))
}

pub(super) fn key_of_with<M: DeclarationPolicy>(
    meter: &M,
    name: &ast::Name,
) -> Result<String, M::Error> {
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
