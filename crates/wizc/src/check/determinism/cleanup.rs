use super::driver::Traversal;
use super::*;

impl Checker<'_> {
    pub(super) fn enter_cleanup(&mut self, at: Span, work: &mut Traversal) {
        let module = work.module;
        let normal = self
            .tables(module)
            .drops
            .get(&at)
            .cloned()
            .unwrap_or_default();
        let mut seen: HashSet<_> = normal.iter().map(|drop| drop.slot).collect();
        let unwound: Vec<_> = self
            .tables(module)
            .unwind_drops
            .get(&at)
            .into_iter()
            .flatten()
            .filter(|drop| {
                seen.insert(drop.slot)
                    && work
                        .env
                        .born
                        .get(&drop.slot)
                        .is_none_or(|born| work.state.suspensions > *born)
            })
            .cloned()
            .collect();
        let drops: Vec<_> = normal.into_iter().chain(unwound).collect();
        for drop in drops.into_iter().rev() {
            work.defer(move |checker, work| {
                let type_args = work
                    .state
                    .type_args
                    .last()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let ty = if type_args.is_empty() {
                    drop.ty
                } else {
                    drop.ty.instantiate(type_args)
                };
                let stored = work.env.locals.get(&drop.slot).cloned().unwrap_or_else(|| {
                    if checker.ty_may_hold_channel(&ty) {
                        ChannelValue::unknown()
                    } else {
                        ChannelValue::default()
                    }
                });
                checker.enter_value_cleanup(Site::new(module, at), ty, stored, drop.moved, work);
            });
        }
    }

    pub(super) fn enter_value_cleanup(
        &mut self,
        site: Site,
        ty: Ty,
        stored: ChannelValue,
        moved: Vec<Vec<u32>>,
        work: &mut Traversal,
    ) {
        if !self.world.cleanup_params(&ty).is_empty()
            && let Some(facts) = work.state.facts.as_mut()
        {
            facts.unknown_cleanups.insert(site);
        }
        for leaf in self.cleanup_leaves(&ty, &moved).into_iter().rev() {
            let actual = if leaf.imprecise {
                ChannelValue::unknown()
            } else {
                stored.projected_path(&leaf.path)
            };
            let type_args = if leaf.imprecise {
                vec![Ty::Error; self.world.fn_info(leaf.close).generics as usize]
            } else {
                self.cleanup_type_args(leaf.close, &leaf.ty)
            };
            work.defer(move |checker, work| {
                checker.enter_named(leaf.close, vec![actual], Vec::new(), type_args, site, work)
            });
        }
    }
}
