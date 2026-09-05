use super::driver::Traversal;
use super::*;

struct MapState {
    entries: std::vec::IntoIter<(ExprId, ExprId)>,
    at: Span,
    found: ChannelValue,
    values: Vec<(IndexKey, Option<Ty>, ChannelValue)>,
    type_args: Vec<Ty>,
}

impl Checker<'_> {
    pub(super) fn start_map(
        &mut self,
        entries: Vec<(ExprId, ExprId)>,
        at: Span,
        work: &mut Traversal,
    ) {
        let values = Vec::with_capacity(entries.len());
        self.next_map_entry(
            MapState {
                entries: entries.into_iter(),
                at,
                found: ChannelValue::default(),
                values,
                type_args: work.state.type_args.last().cloned().unwrap_or_default(),
            },
            work,
        );
    }

    fn next_map_entry(&mut self, mut state: MapState, work: &mut Traversal) {
        let Some((key, value)) = state.entries.next() else {
            let mut later = HashSet::new();
            let mut later_any = false;
            let mut has_later = false;
            let mut cleanups = Vec::new();
            for (index, ty, stored) in state.values.into_iter().rev() {
                let displaced = match &index {
                    IndexKey::Any => has_later,
                    known => later_any || later.contains(known),
                };
                if displaced && let Some(ty) = ty {
                    cleanups.push((ty, stored));
                }
                has_later = true;
                if matches!(index, IndexKey::Any) {
                    later_any = true;
                } else {
                    later.insert(index);
                }
            }
            work.defer(move |_, work| work.value = state.found);
            for (ty, stored) in cleanups.into_iter().rev() {
                work.defer(move |checker, work| {
                    checker.enter_value_cleanup(
                        Site::new(work.module, state.at),
                        ty,
                        stored,
                        Vec::new(),
                        work,
                    )
                });
            }
            return;
        };
        let index = self.index_key(work.module, key);
        work.defer(move |_, work| {
            state.found.merge(
                &std::mem::take(&mut work.value).prefixed(Projection::MapKey(index.clone())),
            );
            work.defer(move |checker, work| {
                let stored = std::mem::take(&mut work.value);
                if matches!(index, IndexKey::Any) {
                    state
                        .found
                        .merge(&stored.clone().prefixed(Projection::Element(index.clone())));
                } else {
                    state
                        .found
                        .replace(&[Projection::Element(index.clone())], stored.clone());
                }
                let ty = checker
                    .tables(work.module)
                    .expr_tys
                    .get(&value)
                    .cloned()
                    .map(|ty| {
                        if state.type_args.is_empty() {
                            ty
                        } else {
                            ty.instantiate(&state.type_args)
                        }
                    });
                state.values.push((index, ty, stored));
                checker.next_map_entry(state, work);
            });
            work.expr(value);
        });
        work.expr(key);
    }
}
